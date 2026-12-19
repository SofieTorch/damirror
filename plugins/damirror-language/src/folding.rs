//! Pluggable code folding ([`FoldService`], [`FoldServiceFacet`], [`FoldField`],
//! [`fold_gutter`], [`fold_keymap`], and [`code_folding`]).

use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

const MAX_FOLD_SCAN_LINES: usize = 5_000;

struct FenceCache {
    version_id: u64,
    fence_lines: Arc<[usize]>,
}

static FENCE_CACHE: Mutex<Option<FenceCache>> = Mutex::new(None);

fn fence_lines_for_doc(doc: &Text) -> Arc<[usize]> {
    let vid = doc.version_id();
    if let Ok(guard) = FENCE_CACHE.lock()
        && let Some(cache) = guard.as_ref()
        && cache.version_id == vid
    {
        return Arc::clone(&cache.fence_lines);
    }

    let src = doc.to_string();
    let mut lines = Vec::new();
    for (l, line) in src.lines().enumerate() {
        if line.trim_start().starts_with("```") {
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

use damirror_state::{
    Assoc, AtomicRanges, EditorSelection, EditorState, Extension, Facet, IntoExtension, LineInfo,
    RangeEntry, RangeSet, SelectionRange, StateField, StateFieldExt, Text, Transaction,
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

        let text = doc.line_text(line);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }

        // 1. Fenced code block (```` ```lang ```` ... ```` ``` ````) via O(log F) cached fence index.
        if trimmed.starts_with("```") {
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

        // 2. Multi-line `{ ... }`, `( ... )`, `[ ... ]` blocks.
        if let Some((open_ch, close_ch, initial_depth)) = unclosed_opener_on_line(&text) {
            let mut depth = initial_depth;
            let limit = (line + 1 + MAX_FOLD_SCAN_LINES).min(line_count);
            for end in (line + 1)..limit {
                let cur = doc.line_text(end);
                let (next_depth, hit_zero) =
                    update_delimiter_depth_tracking(&cur, open_ch, close_ch, depth);
                if hit_zero {
                    return Some(FoldRange {
                        start_line: line,
                        end_line: end,
                    });
                }
                depth = next_depth;
            }
        }

        // 3. Indentation-based fallback (skip pure comment or closing-delimiter lines).
        if trimmed.starts_with("//") || matches!(trimmed.as_bytes()[0], b'}' | b')' | b']') {
            return None;
        }
        let base_indent = leading_indent(&text);
        let mut last_body_line = None;
        let mut saw_deeper = false;
        let limit = (line + 1 + MAX_FOLD_SCAN_LINES).min(line_count);
        for l in (line + 1)..limit {
            let cur = doc.line_text(l);
            if cur.trim().is_empty() {
                continue;
            }
            let ind = leading_indent(&cur);
            if ind > base_indent {
                saw_deeper = true;
                last_body_line = Some(l);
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
    // Check `{`, `(`, `[` in priority order.
    for &(open, close) in &[(b'{', b'}'), (b'(', b')'), (b'[', b']')] {
        let depth = update_delimiter_depth(line, open, close, 0);
        if depth > 0 {
            return Some((open, close, depth));
        }
    }
    None
}

fn update_delimiter_depth(line: &str, open: u8, close: u8, depth: usize) -> usize {
    update_delimiter_depth_tracking(line, open, close, depth).0
}

/// Scans `line` updating delimiter `depth`. Returns `(final_depth, hit_zero)` where
/// `hit_zero` is `true` if a previously non-zero `depth` reached `0` at any point on
/// `line` (so `} else {` closes the `if` block instead of merging `if` and `else`).
fn update_delimiter_depth_tracking(
    line: &str,
    open: u8,
    close: u8,
    mut depth: usize,
) -> (usize, bool) {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut in_string = false;
    let mut hit_zero = false;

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
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            break;
        }
        if b == b'"' {
            in_string = true;
        } else if b == open {
            depth += 1;
        } else if b == close && depth > 0 {
            depth -= 1;
            if depth == 0 {
                hit_zero = true;
            }
        }
        i += 1;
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

/// Persistent collection of active non-overlapping [`FoldSpan`]s in [`EditorState`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoldState {
    spans: Vec<FoldSpan>,
}

impl FoldState {
    /// Returns all currently folded spans in ascending document order.
    pub fn spans(&self) -> &[FoldSpan] {
        &self.spans
    }

    /// Returns the active [`FoldSpan`] starting at `line`, if any.
    pub fn fold_starting_at(&self, line: usize) -> Option<&FoldSpan> {
        self.spans.iter().find(|s| s.start_line == line)
    }

    /// Returns the active [`FoldSpan`] covering `line` (`start_line <= line <= end_line`), if any.
    pub fn fold_covering(&self, line: usize) -> Option<&FoldSpan> {
        self.spans
            .iter()
            .find(|s| s.start_line <= line && line <= s.end_line)
    }

    /// Returns `true` if `line` is currently the header of a folded block.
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
        let doc = tr.new_doc();
        let mut spans = value.spans;

        // 1. Remap existing folds across document edits; unfold any region mutated inside.
        if tr.doc_changed() && !spans.is_empty() {
            let desc = tr.changes().desc();
            let mut next = Vec::with_capacity(spans.len());
            for span in spans {
                let mut mutated_inside = false;
                desc.iter_changed_ranges(|from_a, to_a, _, _| {
                    if from_a < span.to && to_a > span.from {
                        mutated_inside = true;
                    }
                });
                if mutated_inside {
                    continue;
                }
                let new_from = desc.map_pos(span.from, Assoc::After);
                let new_to = desc.map_pos(span.to, Assoc::Before);
                if new_from < new_to && new_to <= doc.len_bytes() {
                    let start_line = doc.line_of_byte(new_from);
                    let end_line = doc.line_of_byte(new_to.saturating_sub(1).max(new_from));
                    let start_info = doc.line_info(start_line);
                    // If a line-join shifted `new_from` off the start of `start_line`, unfold
                    // instead of hiding the joined preceding line.
                    if new_from != start_info.from {
                        continue;
                    }
                    if start_line < end_line {
                        let mut rebuilt = build_fold_span(doc, start_line, end_line);
                        // Preserve exact mapped `new_to` so typing immediately at `span.to`
                        // never expands the fold to swallow newly typed characters.
                        rebuilt.to = new_to.min(rebuilt.to);
                        if rebuilt.from < rebuilt.to {
                            next.push(rebuilt);
                        }
                    }
                }
            }
            spans = next;
        }

        // 2. Apply fold/unfold effects.
        let services = tr.facet::<FoldServiceFacet>();
        for eff in tr.effects() {
            if eff.is::<UnfoldAll>() {
                spans.clear();
            } else if eff.is::<FoldAll>() {
                spans.clear();
                let mut line = 0usize;
                let total = doc.len_lines();
                while line < total {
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
            } else if let Some(&ToggleFoldAtLine(line)) = eff.downcast_ref::<ToggleFoldAtLine>() {
                if spans
                    .iter()
                    .any(|s| s.start_line <= line && line <= s.end_line)
                {
                    spans.retain(|s| !(s.start_line <= line && line <= s.end_line));
                } else {
                    insert_fold(&mut spans, &services, doc, line);
                }
            }
        }

        FoldState { spans }
    }
}

fn insert_fold(
    spans: &mut Vec<FoldSpan>,
    services: &[Arc<dyn FoldService>],
    doc: &Text,
    line: usize,
) {
    if spans
        .iter()
        .any(|s| s.start_line <= line && line <= s.end_line)
    {
        return;
    }
    let Some(range) = foldable_range_with_services(services, doc, line) else {
        return;
    };
    let span = build_fold_span(doc, range.start_line, range.end_line);
    // Remove any nested folds strictly enclosed by this new outer fold.
    spans.retain(|s| s.end_line < span.start_line || s.start_line > span.end_line);
    spans.push(span);
    spans.sort_by_key(|s| s.start_line);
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

    let start_text = doc.line_text(start_line);
    let trimmed_start = start_text.trim_start();
    let indent_len = start_text.len() - trimmed_start.len();
    let indent = SharedString::from(start_text[..indent_len].to_owned());
    let preview = SharedString::from(trimmed_start.trim_end().to_owned());

    let end_trimmed = doc.line_text(end_line).trim().to_owned();
    let closing = if matches!(
        end_trimmed.as_str(),
        "}" | ");" | ")" | "];" | "]" | "```" | "},"
    ) {
        SharedString::from(end_trimmed)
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

struct FoldGutter;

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
        if foldable_range(state, line_info.index).is_some() {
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
    gutter(FoldGutter)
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

    // First try folding at `cursor_line`; otherwise walk upward to find the innermost enclosing block.
    let target = if foldable_range(&state, cursor_line).is_some() {
        Some(cursor_line)
    } else {
        (0..cursor_line).rev().find(|&l| {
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
        .provide::<DecorationsFacet>(|fold_state| {
            let entries: Vec<_> = fold_state
                .spans()
                .iter()
                .map(|span| {
                    let widget: Arc<dyn Widget> =
                        Arc::new(FoldPlaceholderWidget { span: span.clone() });
                    RangeEntry::new(span.from, span.to, Decoration::replace_block(Some(widget)))
                })
                .collect();
            RangeSet::of(entries)
        })
        .provide::<AtomicRanges>(|fold_state| {
            let entries: Vec<_> = fold_state
                .spans()
                .iter()
                .map(|span| RangeEntry::new(span.from, span.to, ()))
                .collect();
            RangeSet::of(entries)
        })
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
            let mut line = 0usize;
            let total = doc.len_lines();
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
