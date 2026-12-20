//! Pluggable code folding ([`FoldService`], [`FoldServiceFacet`], [`FoldField`],
//! [`fold_gutter`], [`fold_keymap`], and [`code_folding`]).

use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

const MAX_FOLD_SCAN_LINES: usize = 5_000;
const MAX_FOLD_LINE_BYTES: usize = 4_096;
const MAX_FOLD_PREVIEW_BYTES: usize = 200;
const MAX_FOLD_INDENT_BYTES: usize = 64;
const MAX_FULL_FENCE_CACHE_LINES: usize = 20_000;
const MAX_FOLD_ALL_LINES: usize = 25_000;
const MAX_FOLD_ALL_SPANS: usize = 10_000;

struct FenceCache {
    version_id: u64,
    fence_lines: Arc<[usize]>,
}

static FENCE_CACHE: Mutex<Option<FenceCache>> = Mutex::new(None);

/// Reads at most `max_bytes` from `line_idx` (snapped to a char boundary) so multi-MB
/// minified lines never allocate megabytes during fold gutter scanning or fold previewing.
fn line_prefix_slice(doc: &Text, line_idx: usize, max_bytes: usize) -> Cow<'_, str> {
    let info = doc.line_info(line_idx);
    let end = if info.to - info.from <= max_bytes {
        info.to
    } else {
        doc.floor_char_boundary(info.from.saturating_add(max_bytes).min(info.to))
    };
    doc.slice_str(info.from..end)
}

#[inline]
fn rope_line_chunks_is_fence<'a>(chunks: impl Iterator<Item = &'a str>) -> bool {
    let mut non_ws = chunks
        .flat_map(str::bytes)
        .take(128)
        .skip_while(|&b| b == b' ' || b == b'\t');
    non_ws.next() == Some(b'`') && non_ws.next() == Some(b'`') && non_ws.next() == Some(b'`')
}

fn fence_lines_for_doc(doc: &Text) -> Arc<[usize]> {
    let vid = doc.version_id();
    if let Ok(guard) = FENCE_CACHE.lock()
        && let Some(cache) = guard.as_ref()
        && cache.version_id == vid
    {
        return Arc::clone(&cache.fence_lines);
    }

    let mut lines = Vec::new();
    for (l, line) in doc.rope().lines().enumerate() {
        if rope_line_chunks_is_fence(line.chunks()) {
            lines.push(l);
        }
    }
    let arc: Arc<[usize]> = lines.into();
    if let Ok(mut guard) = FENCE_CACHE.lock() {
        *guard = Some(FenceCache {
            version_id: vid,
            fence_lines: Arc::clone(&arc),
        });
    }
    arc
}

/// Finds a fenced code block starting at `line` in `O(1)` amortized for docs `<= 20k` lines
/// and strictly bounded `O(MAX_FOLD_SCAN_LINES)` streaming over rope lines for huge files
/// (never scans all 2,000,000 lines on every keystroke).
fn fenced_fold_at(doc: &Text, line: usize, trimmed: &str) -> Option<FoldRange> {
    let line_count = doc.len_lines();
    if line_count <= MAX_FULL_FENCE_CACHE_LINES {
        let fences = fence_lines_for_doc(doc);
        if let Ok(idx) = fences.binary_search(&line)
            && idx.is_multiple_of(2)
            && let Some(&end) = fences.get(idx + 1)
        {
            return Some(FoldRange {
                start_line: line,
                end_line: end,
            });
        }
        return None;
    }

    // Large-doc bounded fence parity check: count preceding fences in a bounded window
    // (or recognize an explicit info string like ```` ```rust ```` as an opener).
    let has_info_string = trimmed.len() > 3 && !trimmed[3..].trim().is_empty();
    let is_opener = if has_info_string {
        true
    } else {
        let scan_start = line.saturating_sub(MAX_FOLD_SCAN_LINES);
        let mut prior = 0usize;
        for rope_line in doc
            .rope()
            .lines_at(scan_start)
            .take(line.saturating_sub(scan_start))
        {
            if rope_line_chunks_is_fence(rope_line.chunks()) {
                prior += 1;
            }
        }
        prior.is_multiple_of(2)
    };
    if !is_opener {
        return None;
    }
    for (offset, rope_line) in doc
        .rope()
        .lines_at(line + 1)
        .take(MAX_FOLD_SCAN_LINES)
        .enumerate()
    {
        if rope_line_chunks_is_fence(rope_line.chunks()) {
            return Some(FoldRange {
                start_line: line,
                end_line: line + 1 + offset,
            });
        }
    }
    None
}

use damirror_state::{
    Assoc, AtomicRanges, EditorSelection, EditorState, Extension, Facet, IntoExtension, LineInfo,
    MapMode, RangeEntry, RangeSet, SelectionRange, StateField, StateFieldExt, Text, Transaction,
    TransactionSpec, facet_of, transaction_extender,
};
use damirror_view::{
    Decoration, DecorationsFacet, EditorTheme, EditorView, Gutter, GutterMarker, KeyBinding,
    ThemeFacet, Widget, gutter, keymap,
};
use gpui::{
    AnyElement, App, Context, CursorStyle, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, SharedString, Styled, Window, div, px, rgba,
};

// ---------------------------------------------------------------------------
// FoldService & FoldServiceFacet
// ---------------------------------------------------------------------------

/// A collapsible multi-line range (`start_line < end_line`, both 0-based inclusive).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FoldRange {
    pub start_line: usize,
    pub end_line: usize,
}

/// Pluggable strategy determining whether a logical line starts a foldable region.
pub trait FoldService: Send + Sync + 'static {
    fn foldable_range(&self, doc: &Text, line: usize) -> Option<FoldRange>;
}

/// Facet collecting active [`FoldService`] providers in precedence order.
pub struct FoldServiceFacet;

impl Facet for FoldServiceFacet {
    type Input = Arc<dyn FoldService>;
    type Output = Vec<Arc<dyn FoldService>>;

    fn combine(inputs: &[&Arc<dyn FoldService>]) -> Vec<Arc<dyn FoldService>> {
        inputs.iter().map(|s| Arc::clone(s)).collect()
    }
}

/// Registers a custom [`FoldService`] provider.
pub fn fold_service(service: impl FoldService) -> Extension {
    facet_of::<FoldServiceFacet>(Arc::new(service))
}

/// Queries all registered [`FoldService`] providers on `state` for `line`.
pub fn foldable_range(state: &EditorState, line: usize) -> Option<FoldRange> {
    let services = state.facet::<FoldServiceFacet>();
    foldable_range_with_services(&services, state.doc(), line)
}

fn foldable_range_with_services(
    services: &[Arc<dyn FoldService>],
    doc: &Text,
    line: usize,
) -> Option<FoldRange> {
    let line_count = doc.len_lines();
    if line >= line_count {
        return None;
    }
    for svc in services {
        if let Some(range) = svc.foldable_range(doc, line)
            && range.start_line == line
            && range.end_line > range.start_line
            && range.end_line < line_count
        {
            return Some(range);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Built-in DefaultFoldService (fenced blocks, `{}`/`()`/`[]` blocks, indent)
// ---------------------------------------------------------------------------

/// Built-in multi-language [`FoldService`] supporting:
/// - Fenced code blocks (```` ```lang ... ``` ````)
/// - Multi-line `{ ... }`, `( ... )`, and `[ ... ]` delimiter blocks (Rust, Typst, JSON, JS, CSS)
/// - Indentation-based blocks as a fallback
pub struct DefaultFoldService;

impl FoldService for DefaultFoldService {
    fn foldable_range(&self, doc: &Text, line: usize) -> Option<FoldRange> {
        let line_count = doc.len_lines();
        if line + 1 >= line_count {
            return None;
        }

        let text = line_prefix_slice(doc, line, MAX_FOLD_LINE_BYTES);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }

        // 1. Fenced code block (```` ```lang ```` ... ```` ``` ````).
        if trimmed.starts_with("```") {
            return fenced_fold_at(doc, line, trimmed);
        }

        // 2. Multi-line `{ ... }`, `( ... )`, `[ ... ]` blocks (zero-alloc sequential rope scan).
        if let Some((open_ch, close_ch, initial_depth)) = unclosed_opener_on_line(&text) {
            let mut depth = initial_depth;
            for (offset, rope_line) in doc
                .rope()
                .lines_at(line + 1)
                .take(MAX_FOLD_SCAN_LINES)
                .enumerate()
            {
                let (next_depth, hit_zero) =
                    update_delimiter_depth_chunks(rope_line.chunks(), open_ch, close_ch, depth);
                if hit_zero {
                    return Some(FoldRange {
                        start_line: line,
                        end_line: line + 1 + offset,
                    });
                }
                depth = next_depth;
            }
            // Don't double-scan another `MAX_FOLD_SCAN_LINES` lines via indentation fallback
            // when a delimiter block failed to close within the scan budget.
            return None;
        }

        // 3. Indentation-based fallback (skip pure comment or closing-delimiter lines).
        if trimmed.starts_with("//") || matches!(trimmed.as_bytes()[0], b'}' | b')' | b']') {
            return None;
        }
        let base_indent = leading_indent(&text);
        let mut last_body_line = None;
        let mut saw_deeper = false;
        for (offset, rope_line) in doc
            .rope()
            .lines_at(line + 1)
            .take(MAX_FOLD_SCAN_LINES)
            .enumerate()
        {
            let Some(ind) = rope_line_indent_non_blank(rope_line.chunks()) else {
                continue;
            };
            if ind > base_indent {
                saw_deeper = true;
                last_body_line = Some(line + 1 + offset);
            } else {
                break;
            }
        }
        if saw_deeper && let Some(end) = last_body_line {
            return Some(FoldRange {
                start_line: line,
                end_line: end,
            });
        }

        None
    }
}

/// Registers [`DefaultFoldService`] into [`FoldServiceFacet`].
pub fn default_fold_service() -> Extension {
    fold_service(DefaultFoldService)
}

fn leading_indent(line: &str) -> usize {
    line.bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .map(|b| if b == b'\t' { 4 } else { 1 })
        .sum()
}

fn unclosed_opener_on_line(line: &str) -> Option<(u8, u8, usize)> {
    // Single-pass scan tracking `{`, `(`, `[` net depths simultaneously (3× faster than 3 scans).
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut in_string = false;
    let mut brace = 0usize;
    let mut paren = 0usize;
    let mut bracket = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => break,
            b'"' => in_string = true,
            b'{' => brace += 1,
            b'}' => brace = brace.saturating_sub(1),
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }

    if brace > 0 {
        Some((b'{', b'}', brace))
    } else if paren > 0 {
        Some((b'(', b')', paren))
    } else if bracket > 0 {
        Some((b'[', b']', bracket))
    } else {
        None
    }
}

/// Returns `Some(leading_indent_cols)` for a non-blank rope line, or `None` if the line
/// consists solely of whitespace / line-break bytes (stopping at the first non-whitespace
/// byte without allocating).
fn rope_line_indent_non_blank<'a>(chunks: impl Iterator<Item = &'a str>) -> Option<usize> {
    let mut cols = 0usize;
    let mut seen = 0usize;
    for chunk in chunks {
        for &b in chunk.as_bytes() {
            if seen >= MAX_FOLD_LINE_BYTES {
                return None;
            }
            seen += 1;
            match b {
                b' ' => cols += 1,
                b'\t' => cols += 4,
                b'\n' | b'\r' => return None,
                b if b.is_ascii_whitespace() => {}
                _ => return Some(cols),
            }
        }
    }
    None
}

/// Zero-allocation streaming delimiter tracker over rope line chunks (capped to
/// `MAX_FOLD_LINE_BYTES`).
fn update_delimiter_depth_chunks<'a>(
    chunks: impl Iterator<Item = &'a str>,
    open: u8,
    close: u8,
    mut depth: usize,
) -> (usize, bool) {
    let mut in_string = false;
    let mut escaped = false;
    let mut prev_slash = false;
    let mut hit_zero = false;
    let mut seen = 0usize;

    'outer: for chunk in chunks {
        for &b in chunk.as_bytes() {
            if seen >= MAX_FOLD_LINE_BYTES {
                break 'outer;
            }
            seen += 1;
            if b == b'\n' || b == b'\r' {
                break 'outer;
            }
            if in_string {
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    in_string = false;
                }
                continue;
            }
            if prev_slash {
                if b == b'/' {
                    break 'outer;
                }
                prev_slash = false;
            }
            if b == b'/' {
                prev_slash = true;
            } else if b == b'"' {
                in_string = true;
                escaped = false;
            } else if b == open {
                depth += 1;
            } else if b == close && depth > 0 {
                depth -= 1;
                if depth == 0 {
                    hit_zero = true;
                }
            }
        }
    }
    (depth, hit_zero)
}

// ---------------------------------------------------------------------------
// Fold Effects & FoldField
// ---------------------------------------------------------------------------

/// State effect folding the collapsible block starting at 0-based `line`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FoldAtLine(pub usize);

/// State effect unfolding any folded block covering 0-based `line`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnfoldAtLine(pub usize);

/// State effect toggling the fold state of 0-based `line`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToggleFoldAtLine(pub usize);

/// State effect folding all top-level collapsible regions in the document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FoldAll;

/// State effect expanding every folded region in the document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnfoldAll;

/// A single active folded region stored inside [`FoldState`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoldSpan {
    pub from: usize,
    pub to: usize,
    pub start_line: usize,
    pub end_line: usize,
    pub hidden_lines: usize,
    pub indent: SharedString,
    pub preview: SharedString,
    pub closing: SharedString,
}

#[derive(Default)]
struct FoldStateInner {
    spans: Vec<FoldSpan>,
    decorations: RangeSet<Decoration>,
    atomic_ranges: RangeSet<()>,
}

impl FoldStateInner {
    fn from_spans(spans: Vec<FoldSpan>) -> Self {
        let decorations = RangeSet::of(spans.iter().map(|span| {
            let widget: Arc<dyn Widget> = Arc::new(FoldPlaceholderWidget { span: span.clone() });
            RangeEntry::new(span.from, span.to, Decoration::replace_block(Some(widget)))
        }));
        let atomic_ranges = RangeSet::of(
            spans
                .iter()
                .map(|span| RangeEntry::new(span.from, span.to, ())),
        );
        Self {
            spans,
            decorations,
            atomic_ranges,
        }
    }
}

/// Persistent collection of active non-overlapping [`FoldSpan`]s in [`EditorState`].
#[derive(Clone, Default)]
pub struct FoldState {
    inner: Arc<FoldStateInner>,
}

impl std::fmt::Debug for FoldState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FoldState")
            .field("spans", &self.inner.spans)
            .finish()
    }
}

impl PartialEq for FoldState {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner) || self.inner.spans == other.inner.spans
    }
}

impl Eq for FoldState {}

impl FoldState {
    /// Returns all currently folded spans in ascending document order.
    #[inline]
    pub fn spans(&self) -> &[FoldSpan] {
        &self.inner.spans
    }

    /// Returns the active [`FoldSpan`] starting at `line` in `O(log F)`.
    pub fn fold_starting_at(&self, line: usize) -> Option<&FoldSpan> {
        let spans = &self.inner.spans;
        spans
            .binary_search_by_key(&line, |s| s.start_line)
            .ok()
            .map(|idx| &spans[idx])
    }

    /// Returns the active [`FoldSpan`] covering `line` (`start_line <= line <= end_line`) in `O(log F)`.
    pub fn fold_covering(&self, line: usize) -> Option<&FoldSpan> {
        let spans = &self.inner.spans;
        let idx = spans.partition_point(|s| s.end_line < line);
        spans
            .get(idx)
            .filter(|s| s.start_line <= line && line <= s.end_line)
    }

    /// Returns `true` if `line` is currently the header of a folded block.
    #[inline]
    pub fn is_folded_at(&self, line: usize) -> bool {
        self.fold_starting_at(line).is_some()
    }
}

/// [`StateField`] storing active code folds and providing block-replacement decorations
/// + [`AtomicRanges`] automatically.
pub struct FoldField;

impl StateField for FoldField {
    type Value = FoldState;

    fn create(&self, _state: &EditorState) -> FoldState {
        FoldState::default()
    }

    fn update(&self, value: FoldState, tr: &Transaction) -> FoldState {
        self.update_ref(&value, tr).unwrap_or(value)
    }

    fn update_ref(&self, value: &FoldState, tr: &Transaction) -> Option<FoldState> {
        let has_fold_effect = tr.effects().iter().any(|eff| {
            eff.is::<UnfoldAll>()
                || eff.is::<FoldAll>()
                || eff.is::<FoldAtLine>()
                || eff.is::<UnfoldAtLine>()
                || eff.is::<ToggleFoldAtLine>()
        });

        // Zero-work fast path: no fold effects and either no doc edits or no active folds.
        if !has_fold_effect && (!tr.doc_changed() || value.inner.spans.is_empty()) {
            return None;
        }

        let doc = tr.new_doc();
        let mut spans = value.inner.spans.clone();

        // 1. Remap existing folds across document edits in `O(F + C)`; unfold any region mutated inside.
        if tr.doc_changed() && !spans.is_empty() {
            let desc = tr.changes().desc();
            let mut changed_ranges: Vec<(usize, usize)> = Vec::new();
            desc.iter_changed_ranges(|from_a, to_a, _, _| {
                changed_ranges.push((from_a, to_a));
            });
            let table = desc.build_map_table();
            let mut map_cursor = 0usize;
            let mut chg_idx = 0usize;
            let doc_len = doc.len_bytes();

            let mut next = Vec::with_capacity(spans.len());
            for mut span in spans {
                while chg_idx < changed_ranges.len() && changed_ranges[chg_idx].1 <= span.from {
                    chg_idx += 1;
                }
                let mutated_inside = chg_idx < changed_ranges.len()
                    && changed_ranges[chg_idx].0 < span.to
                    && changed_ranges[chg_idx].1 > span.from;
                if mutated_inside {
                    continue;
                }
                let new_from = table
                    .map_pos_monotonic(&mut map_cursor, span.from, Assoc::After, MapMode::Simple)
                    .unwrap_or(0);
                let new_to = table
                    .map_pos_from(map_cursor, span.to, Assoc::Before, MapMode::Simple)
                    .unwrap_or(new_from);
                if new_from < new_to && new_to <= doc_len {
                    let start_line = doc.line_of_byte(new_from);
                    let end_line = doc.line_of_byte(new_to.saturating_sub(1).max(new_from));
                    let start_info = doc.line_info(start_line);
                    // If a line-join shifted `new_from` off the start of `start_line`, unfold
                    // instead of hiding the joined preceding line.
                    if new_from != start_info.from {
                        continue;
                    }
                    if start_line < end_line {
                        let end_info = doc.line_info(end_line);
                        let line_to = if end_info.to > end_info.from {
                            end_info.to
                        } else {
                            end_info.to_with_newline.max(end_info.from)
                        };
                        let clamped_to = new_to.min(line_to);
                        if new_from < clamped_to {
                            // Untouched interior: reuse existing `indent`/`preview`/`closing`
                            // `SharedString`s without re-reading text from the rope!
                            span.from = new_from;
                            span.to = clamped_to;
                            span.start_line = start_line;
                            span.end_line = end_line;
                            span.hidden_lines = end_line - start_line;
                            next.push(span);
                        }
                    }
                }
            }
            spans = next;
        }

        // 2. Apply fold/unfold effects.
        if has_fold_effect {
            let services = tr.facet::<FoldServiceFacet>();
            for eff in tr.effects() {
                if eff.is::<UnfoldAll>() {
                    spans.clear();
                } else if eff.is::<FoldAll>() {
                    spans.clear();
                    let mut line = 0usize;
                    let total = doc.len_lines().min(MAX_FOLD_ALL_LINES);
                    while line < total && spans.len() < MAX_FOLD_ALL_SPANS {
                        if let Some(range) = foldable_range_with_services(&services, doc, line) {
                            spans.push(build_fold_span(doc, range.start_line, range.end_line));
                            line = range.end_line + 1;
                        } else {
                            line += 1;
                        }
                    }
                } else if let Some(&FoldAtLine(line)) = eff.downcast_ref::<FoldAtLine>() {
                    insert_fold(&mut spans, &services, doc, line);
                } else if let Some(&UnfoldAtLine(line)) = eff.downcast_ref::<UnfoldAtLine>() {
                    spans.retain(|s| !(s.start_line <= line && line <= s.end_line));
                } else if let Some(&ToggleFoldAtLine(line)) = eff.downcast_ref::<ToggleFoldAtLine>()
                {
                    let idx = spans.partition_point(|s| s.end_line < line);
                    if spans
                        .get(idx)
                        .is_some_and(|s| s.start_line <= line && line <= s.end_line)
                    {
                        spans.remove(idx);
                    } else {
                        insert_fold(&mut spans, &services, doc, line);
                    }
                }
            }
        }

        Some(FoldState {
            inner: Arc::new(FoldStateInner::from_spans(spans)),
        })
    }
}

fn insert_fold(
    spans: &mut Vec<FoldSpan>,
    services: &[Arc<dyn FoldService>],
    doc: &Text,
    line: usize,
) {
    let idx = spans.partition_point(|s| s.end_line < line);
    if spans
        .get(idx)
        .is_some_and(|s| s.start_line <= line && line <= s.end_line)
    {
        return;
    }
    let Some(range) = foldable_range_with_services(services, doc, line) else {
        return;
    };
    let span = build_fold_span(doc, range.start_line, range.end_line);
    // Remove any nested folds strictly enclosed by this new outer fold.
    spans.retain(|s| s.end_line < span.start_line || s.start_line > span.end_line);
    let ins_at = spans.partition_point(|s| s.start_line < span.start_line);
    spans.insert(ins_at, span);
}

fn build_fold_span(doc: &Text, start_line: usize, end_line: usize) -> FoldSpan {
    let start_info = doc.line_info(start_line);
    let end_info = doc.line_info(end_line);
    let from = start_info.from;
    let to = if end_info.to > end_info.from {
        end_info.to
    } else {
        end_info.to_with_newline.max(end_info.from)
    };

    let start_text = line_prefix_slice(
        doc,
        start_line,
        MAX_FOLD_INDENT_BYTES + MAX_FOLD_PREVIEW_BYTES + 16,
    );
    let trimmed_start = start_text.trim_start();
    let indent_len = (start_text.len() - trimmed_start.len()).min(MAX_FOLD_INDENT_BYTES);
    let indent_end = start_text.floor_char_boundary(indent_len);
    let indent = SharedString::from(start_text[..indent_end].to_owned());

    let raw_preview = trimmed_start.trim_end();
    let preview = if raw_preview.len() > MAX_FOLD_PREVIEW_BYTES {
        let cut = raw_preview.floor_char_boundary(MAX_FOLD_PREVIEW_BYTES);
        SharedString::from(format!("{}…", &raw_preview[..cut]))
    } else {
        SharedString::from(raw_preview.to_owned())
    };

    let end_slice = line_prefix_slice(doc, end_line, 64);
    let end_trimmed = end_slice.trim();
    let closing = if matches!(end_trimmed, "}" | ");" | ")" | "];" | "]" | "```" | "},") {
        SharedString::from(end_trimmed.to_owned())
    } else {
        SharedString::from("")
    };

    FoldSpan {
        from,
        to,
        start_line,
        end_line,
        hidden_lines: end_line - start_line,
        indent,
        preview,
        closing,
    }
}

// ---------------------------------------------------------------------------
// FoldPlaceholderWidget
// ---------------------------------------------------------------------------

struct FoldPlaceholderWidget {
    span: FoldSpan,
}

impl Widget for FoldPlaceholderWidget {
    fn eq_key(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.span.from.hash(&mut h);
        self.span.to.hash(&mut h);
        self.span.start_line.hash(&mut h);
        self.span.hidden_lines.hash(&mut h);
        h.finish()
    }

    fn to_element(
        &self,
        state: &EditorState,
        view: &Entity<EditorView>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> AnyElement {
        let theme = state.facet::<ThemeFacet>();
        let is_dark = theme.background.l < 0.5;
        let (pill_bg, pill_border, pill_fg, preview_fg) = if is_dark {
            (
                rgba(0x313244ff),
                rgba(0x585b70ff),
                rgba(0x89b4faff),
                theme.foreground,
            )
        } else {
            (
                rgba(0xeaf2fbff),
                rgba(0xb6d0f2ff),
                rgba(0x0969daff),
                theme.foreground,
            )
        };

        let start_line = self.span.start_line;
        let hidden = self.span.hidden_lines;
        let badge_label = if hidden == 1 {
            "⋯ 1 line".to_owned()
        } else {
            format!("⋯ {hidden} lines")
        };

        let view_for_click = view.clone();

        let mut row = div()
            .flex()
            .flex_row()
            .items_center()
            .w_full()
            .h(theme.line_height)
            .font_family(theme.font_family.clone())
            .text_size(theme.font_size)
            .text_color(preview_fg)
            .whitespace_nowrap()
            .overflow_hidden();

        if !self.span.indent.is_empty() {
            row = row.child(self.span.indent.clone());
        }

        row = row.child(self.span.preview.clone()).child(
            div()
                .mx(px(6.0))
                .px(px(6.0))
                .py(px(1.0))
                .rounded(px(4.0))
                .bg(pill_bg)
                .border_1()
                .border_color(pill_border)
                .text_color(pill_fg)
                .text_size(theme.font_size * 0.82)
                .font_weight(FontWeight::SEMIBOLD)
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(MouseButton::Left, move |_event, _window, cx| {
                    view_for_click.update(cx, |v, cx| {
                        let _ =
                            v.dispatch(TransactionSpec::new().effect(UnfoldAtLine(start_line)), cx);
                    });
                })
                .child(badge_label),
        );

        if !self.span.closing.is_empty() {
            row = row.child(self.span.closing.clone());
        }

        row.into_any_element()
    }
}

// ---------------------------------------------------------------------------
// FoldGutter (`fold_gutter()`)
// ---------------------------------------------------------------------------

const MAX_FOLD_GUTTER_CACHE_ENTRIES: usize = 512;

#[derive(Default)]
struct FoldMarkerCache {
    version_id: u64,
    services_sig: u64,
    foldable_by_line: HashMap<usize, bool>,
}

fn services_signature(services: &[Arc<dyn FoldService>]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    services.len().hash(&mut h);
    for svc in services {
        (Arc::as_ptr(svc) as *const () as usize).hash(&mut h);
    }
    h.finish()
}

struct FoldGutter {
    cache: Mutex<FoldMarkerCache>,
}

impl FoldGutter {
    fn new() -> Self {
        Self {
            cache: Mutex::new(FoldMarkerCache::default()),
        }
    }

    fn is_foldable_cached(&self, state: &EditorState, line: usize) -> bool {
        let doc = state.doc();
        let vid = doc.version_id();
        let services = state.facet::<FoldServiceFacet>();
        let sig = services_signature(&services);

        if let Ok(guard) = self.cache.lock()
            && guard.version_id == vid
            && guard.services_sig == sig
            && let Some(&cached) = guard.foldable_by_line.get(&line)
        {
            return cached;
        }

        let result = foldable_range_with_services(&services, doc, line).is_some();

        if let Ok(mut guard) = self.cache.lock() {
            if guard.version_id != vid || guard.services_sig != sig {
                guard.version_id = vid;
                guard.services_sig = sig;
                guard.foldable_by_line.clear();
            } else if guard.foldable_by_line.len() >= MAX_FOLD_GUTTER_CACHE_ENTRIES {
                guard.foldable_by_line.clear();
            }
            guard.foldable_by_line.insert(line, result);
        }

        result
    }
}

impl Gutter for FoldGutter {
    fn width(&self, _state: &EditorState, _theme: &EditorTheme) -> gpui::Pixels {
        px(18.0)
    }

    fn align_right(&self) -> bool {
        false
    }

    fn marker(
        &self,
        state: &EditorState,
        line_info: LineInfo,
        is_active_line: bool,
        theme: &EditorTheme,
    ) -> Option<GutterMarker> {
        let fold_state = state.try_field::<FoldField>();
        if fold_state.is_some_and(|fs| fs.is_folded_at(line_info.index)) {
            return Some(
                GutterMarker::text("▸")
                    .with_color(theme.caret)
                    .with_font_weight(FontWeight::BOLD),
            );
        }
        if self.is_foldable_cached(state, line_info.index) {
            return Some(GutterMarker::text("▾").with_color(if is_active_line {
                theme.gutter_active_foreground
            } else {
                theme.gutter_foreground
            }));
        }
        None
    }

    fn on_click(
        &self,
        line_info: LineInfo,
        view: &mut EditorView,
        _window: &mut Window,
        cx: &mut Context<EditorView>,
    ) -> bool {
        let state = view.state().clone();
        let is_folded = state
            .try_field::<FoldField>()
            .is_some_and(|fs| fs.is_folded_at(line_info.index));
        let foldable = foldable_range(&state, line_info.index);

        if !is_folded && foldable.is_none() {
            return false;
        }

        let mut spec = TransactionSpec::new().effect(ToggleFoldAtLine(line_info.index));
        if !is_folded && let Some(range) = foldable {
            let cursor_line = state.doc().line_of_byte(state.selection().main().head);
            if cursor_line > range.start_line && cursor_line <= range.end_line {
                spec = spec.selection(EditorSelection::cursor(line_info.from));
            }
        }
        let _ = view.dispatch(spec, cx);
        true
    }
}

/// Clickable gutter column displaying `▾` on foldable lines and `▸` on folded blocks.
pub fn fold_gutter() -> Extension {
    gutter(FoldGutter::new())
}

// ---------------------------------------------------------------------------
// Fold Commands & Keymap
// ---------------------------------------------------------------------------

/// Folds the block starting on (or innermost enclosing) the main cursor line.
pub fn fold_code(
    view: &mut EditorView,
    _window: &mut Window,
    cx: &mut Context<EditorView>,
) -> bool {
    let state = view.state().clone();
    let doc = state.doc();
    let cursor_line = doc.line_of_byte(state.selection().main().head);

    // First try folding at `cursor_line`; otherwise walk upward (bounded to
    // `MAX_FOLD_SCAN_LINES`) to find the innermost enclosing block.
    let target = if foldable_range(&state, cursor_line).is_some() {
        Some(cursor_line)
    } else {
        let scan_start = cursor_line.saturating_sub(MAX_FOLD_SCAN_LINES);
        (scan_start..cursor_line).rev().find(|&l| {
            foldable_range(&state, l)
                .is_some_and(|r| r.start_line <= cursor_line && cursor_line <= r.end_line)
        })
    };

    let Some(start_line) = target else {
        return false;
    };
    let start_pos = doc.line_info(start_line).from;
    let mut spec = TransactionSpec::new().effect(FoldAtLine(start_line));
    if cursor_line != start_line {
        spec = spec.selection(EditorSelection::cursor(start_pos));
    }
    let _ = view.dispatch(spec, cx);
    true
}

/// Unfolds any folded block covering the main cursor line.
pub fn unfold_code(
    view: &mut EditorView,
    _window: &mut Window,
    cx: &mut Context<EditorView>,
) -> bool {
    let state = view.state().clone();
    let cursor_line = state.doc().line_of_byte(state.selection().main().head);
    let has_fold = state
        .try_field::<FoldField>()
        .is_some_and(|fs| fs.fold_covering(cursor_line).is_some());
    if !has_fold {
        return false;
    }
    let _ = view.dispatch(TransactionSpec::new().effect(UnfoldAtLine(cursor_line)), cx);
    true
}

/// Folds every top-level foldable block in the document.
pub fn fold_all(view: &mut EditorView, _window: &mut Window, cx: &mut Context<EditorView>) -> bool {
    let _ = view.dispatch(TransactionSpec::new().effect(FoldAll), cx);
    true
}

/// Expands every folded block in the document.
pub fn unfold_all(
    view: &mut EditorView,
    _window: &mut Window,
    cx: &mut Context<EditorView>,
) -> bool {
    let _ = view.dispatch(TransactionSpec::new().effect(UnfoldAll), cx);
    true
}

/// Standard code-folding keyboard shortcuts:
/// - `Mod-Shift-[`: Fold block at cursor
/// - `Mod-Shift-]`: Unfold block at cursor
/// - `Alt-Mod-[`: Fold all top-level blocks
/// - `Alt-Mod-]`: Unfold all blocks
pub fn fold_keymap() -> Extension {
    keymap([
        KeyBinding::new("Mod-Shift-[", fold_code),
        KeyBinding::new("Mod-Shift-]", unfold_code),
        KeyBinding::new("Alt-Mod-[", fold_all),
        KeyBinding::new("Alt-Mod-]", unfold_all),
    ])
}

/// Registers [`FoldField`] along with its dynamic [`DecorationsFacet`] and [`AtomicRanges`]
/// providers and cursor-safety extender, without adding the default fold service, gutter, or keymap.
pub fn fold_field() -> Extension {
    let field_ext = StateFieldExt::new(FoldField)
        .provide::<DecorationsFacet>(|fold_state| fold_state.inner.decorations.clone())
        .provide::<AtomicRanges>(|fold_state| fold_state.inner.atomic_ranges.clone())
        .into_extension();

    // Ensure `FoldAll`, `FoldAtLine`, and `ToggleFoldAtLine` never trap cursors inside newly
    // folded interiors.
    let cursor_guard = transaction_extender(|tr| {
        let mut has_fold_all = false;
        let mut fold_lines: Vec<usize> = Vec::new();
        for eff in tr.effects() {
            if eff.is::<FoldAll>() {
                has_fold_all = true;
            } else if let Some(&FoldAtLine(line)) = eff.downcast_ref::<FoldAtLine>() {
                fold_lines.push(line);
            } else if let Some(&ToggleFoldAtLine(line)) = eff.downcast_ref::<ToggleFoldAtLine>() {
                let already_folded = tr
                    .start_state()
                    .try_field::<FoldField>()
                    .is_some_and(|fs| fs.fold_covering(line).is_some());
                if !already_folded {
                    fold_lines.push(line);
                }
            }
        }
        if !has_fold_all && fold_lines.is_empty() {
            return None;
        }

        let doc = tr.new_doc();
        let services = tr.facet::<FoldServiceFacet>();
        let mut pending_spans: Vec<(usize, usize)> = Vec::new();
        if has_fold_all {
            let total = doc.len_lines().min(MAX_FOLD_ALL_LINES);
            if total <= 2_000 {
                let mut line = 0usize;
                while line < total {
                    if let Some(range) = foldable_range_with_services(&services, doc, line) {
                        let from = doc.line_info(range.start_line).from;
                        let to = doc.line_info(range.end_line).to;
                        pending_spans.push((from, to));
                        line = range.end_line + 1;
                    } else {
                        line += 1;
                    }
                }
            } else {
                // On huge documents, avoid a duplicate whole-document scan: check only enclosing
                // folds covering active cursor lines (within `MAX_FOLD_ALL_LINES`).
                for r in tr.new_selection().ranges() {
                    for pos in [r.anchor, r.head] {
                        let cl = doc.line_of_byte(pos);
                        if cl >= total {
                            continue;
                        }
                        let lo = cl.saturating_sub(MAX_FOLD_SCAN_LINES);
                        for l in lo..=cl {
                            if let Some(range) = foldable_range_with_services(&services, doc, l)
                                && range.start_line <= cl
                                && cl <= range.end_line
                            {
                                let from = doc.line_info(range.start_line).from;
                                let to = doc.line_info(range.end_line).to;
                                pending_spans.push((from, to));
                                break;
                            }
                        }
                    }
                }
            }
        } else {
            for line in fold_lines {
                if let Some(range) = foldable_range_with_services(&services, doc, line) {
                    let from = doc.line_info(range.start_line).from;
                    let to = doc.line_info(range.end_line).to;
                    pending_spans.push((from, to));
                }
            }
        }
        if pending_spans.is_empty() {
            return None;
        }

        let sel = tr.new_selection();
        let mut changed = false;
        let mut adjusted = Vec::with_capacity(sel.ranges().len());
        for r in sel.ranges() {
            let mut anchor = r.anchor;
            let mut head = r.head;
            for &(from, to) in &pending_spans {
                if anchor > from && anchor < to {
                    anchor = from;
                    changed = true;
                }
                if head > from && head < to {
                    head = from;
                    changed = true;
                }
            }
            adjusted.push(SelectionRange::range(anchor, head));
        }

        changed.then(|| {
            TransactionSpec::new().selection(EditorSelection::create(adjusted, sel.main_index()))
        })
    });

    (field_ext, cursor_guard).into_extension()
}

/// Complete batteries-included code-folding bundle: [`fold_field`], [`default_fold_service`],
/// clickable [`fold_gutter`], and [`fold_keymap`].
pub fn code_folding() -> Extension {
    (
        fold_field(),
        default_fold_service(),
        fold_gutter(),
        fold_keymap(),
    )
        .into_extension()
}
