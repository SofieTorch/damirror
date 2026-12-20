//! Incremental Tree-sitter parsing session, zero-copy rope feeding, changed-range
//! highlight splicing, iterative `SyntaxTree` conversion, and fold extraction.

use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BinaryHeap};
use std::ops::Range;
use std::sync::Arc;

use damirror_language::{
    FoldRange, HighlightTag, ParseOutput, SyntaxTree, SyntaxTreeBuilder, Token,
};
use damirror_state::{Assoc, ChangeSet, MapMode, Text};
use gpui::SharedString;
use tree_sitter::{
    InputEdit, Node, Parser, Point, Query, QueryCursor, StreamingIterator, TextProvider, Tree,
};

use crate::config::{CaptureMapper, TreeSitterConfig};

/// Document byte threshold above which `TreeSitterProvider` switches to on-demand
/// viewport highlighting so multi-hundred-megabyte files stay responsive on every edit.
pub(crate) const LARGE_DOC_VIEWPORT_THRESHOLD_BYTES: usize = 256 * 1024;
const VIEWPORT_LOOKBACK_BYTES: usize = 4 * 1024;
const MAX_VIEWPORT_PARSE_BYTES: usize = 64 * 1024;

/// Stateful, reusable Tree-sitter parsing session.
///
/// Can be used either synchronously through [`crate::tree_sitter_language`] or on a
/// background thread alongside [`damirror_language::async_language`] and
/// [`damirror_language::set_syntax_spec`].
pub struct TreeSitterSession {
    config: Arc<TreeSitterConfig>,
    parser: Parser,
    inline_parsers: Vec<Parser>,
    cursor: QueryCursor,
    tree: Option<Tree>,
    last_doc_version: u64,
    last_tokens: Vec<Token>,
    last_syntax_tree: Option<SyntaxTree>,
    parse_count: usize,
    incremental_count: usize,
}

impl TreeSitterSession {
    /// Creates a new session bound to `config`.
    pub fn new(config: Arc<TreeSitterConfig>) -> Self {
        let mut parser = Parser::new();
        parser
            .set_language(&config.language)
            .expect("TreeSitterConfig language ABI is compatible with tree-sitter runtime");

        let mut inline_parsers = Vec::with_capacity(config.inline_injections.len());
        for inj in &config.inline_injections {
            let mut p = Parser::new();
            p.set_language(&inj.language)
                .expect("Inline injection language ABI is compatible with tree-sitter runtime");
            inline_parsers.push(p);
        }

        Self {
            config,
            parser,
            inline_parsers,
            cursor: QueryCursor::new(),
            tree: None,
            last_doc_version: 0,
            last_tokens: Vec::new(),
            last_syntax_tree: None,
            parse_count: 0,
            incremental_count: 0,
        }
    }

    /// Performs a full parse of `doc`, storing the resulting Tree-sitter [`Tree`] for
    /// subsequent incremental updates.
    pub fn parse(&mut self, doc: &Text) -> ParseOutput {
        self.tree = parse_text(&mut self.parser, doc, None);
        self.parse_count += 1;
        let out = self.extract_full_output(doc);
        self.last_doc_version = doc.version_id();
        self.last_tokens = out.tokens.clone();
        self.last_syntax_tree = Some(out.tree.clone());
        out
    }

    /// Incrementally updates the stored Tree-sitter [`Tree`] using `changes`, reparses
    /// only affected subtrees, and re-runs highlight queries only over the changed ranges.
    ///
    /// Falls back cleanly to a full parse if no previous tree exists yet or if `old_doc`
    /// came from a different state branch (`last_doc_version != old_doc.version_id()`).
    pub fn parse_incremental(
        &mut self,
        old_doc: &Text,
        new_doc: &Text,
        changes: &ChangeSet,
    ) -> ParseOutput {
        if self.last_doc_version != old_doc.version_id() {
            return self.parse(new_doc);
        }
        let Some(mut old_tree) = self.tree.take() else {
            return self.parse(new_doc);
        };

        for edit in changeset_to_input_edits(old_doc, new_doc, changes) {
            old_tree.edit(&edit);
        }

        let new_tree = parse_text(&mut self.parser, new_doc, Some(&old_tree));
        self.parse_count += 1;

        let Some(new_tree) = new_tree else {
            self.tree = None;
            self.last_tokens.clear();
            self.last_syntax_tree = None;
            return ParseOutput::default();
        };

        self.incremental_count += 1;

        // Collect changed byte ranges from Tree-sitter plus the direct edit spans, expanded
        // to enclosing top-level AST nodes so multi-node highlight patterns stay exact.
        let dirty_windows = compute_dirty_windows(&old_tree, &new_tree, changes, new_doc);
        let doc_len = new_doc.len_bytes();
        let dirty_bytes: usize = dirty_windows.iter().map(|r| r.end - r.start).sum();

        let tokens = if self.last_tokens.is_empty()
            || dirty_windows.is_empty()
            || dirty_bytes * 2 >= doc_len.max(1)
        {
            self.extract_tokens_in_range(&new_tree, new_doc, None)
        } else {
            self.splice_incremental_tokens(&new_tree, new_doc, changes, &dirty_windows)
        };

        let syntax_tree = build_syntax_tree(new_tree.root_node(), doc_len);
        self.tree = Some(new_tree);
        self.last_doc_version = new_doc.version_id();
        self.last_tokens = tokens.clone();
        self.last_syntax_tree = Some(syntax_tree.clone());

        ParseOutput {
            tokens,
            tree: syntax_tree,
        }
    }

    /// Highlights only the bounded visible `viewport` slice for huge documents exceeding
    /// `LARGE_DOC_VIEWPORT_THRESHOLD_BYTES` (keeps 2M-line files `< 1ms` per frame).
    pub(crate) fn tokenize_viewport(&mut self, doc: &Text, viewport: Range<usize>) -> Vec<Token> {
        let len = doc.len_bytes();
        let vp_start = doc.floor_char_boundary(viewport.start.min(len));
        let vp_end = doc.floor_char_boundary(
            viewport
                .end
                .min(len)
                .min(vp_start.saturating_add(MAX_VIEWPORT_PARSE_BYTES)),
        );
        if vp_start >= vp_end {
            return Vec::new();
        }
        let min_ctx = doc.floor_char_boundary(vp_start.saturating_sub(VIEWPORT_LOOKBACK_BYTES));
        let line_ctx_start = doc.line_info_at(min_ctx).from;
        let ctx_start = if vp_start.saturating_sub(line_ctx_start) > VIEWPORT_LOOKBACK_BYTES * 2 {
            min_ctx
        } else {
            line_ctx_start
        };
        let raw_ctx_end = doc.line_info_at(vp_end).to_with_newline.min(len);
        let ctx_end = doc.floor_char_boundary(
            raw_ctx_end.min(ctx_start.saturating_add(MAX_VIEWPORT_PARSE_BYTES)),
        );
        if ctx_start >= ctx_end {
            return Vec::new();
        }

        let slice = doc.slice_str(ctx_start..ctx_end);
        let slice_doc = Text::from(slice.as_ref());
        let Some(slice_tree) = parse_text(&mut self.parser, &slice_doc, None) else {
            return Vec::new();
        };
        let mut tokens = self.extract_tokens_in_range(&slice_tree, &slice_doc, None);
        for tok in &mut tokens {
            tok.range.start += ctx_start;
            tok.range.end += ctx_start;
        }
        tokens.retain(|t| t.range.end >= vp_start && t.range.start <= vp_end);
        tokens
    }

    /// Queries the foldable range starting on a single 0-based `line` in `O(depth)` time
    /// without walking the entire AST.
    pub(crate) fn foldable_range_at_line(&mut self, doc: &Text, line: usize) -> Option<FoldRange> {
        let tree = self.tree.as_ref()?;
        extract_fold_at_line(tree, &self.config, &mut self.cursor, doc, line)
    }

    /// Returns the cached [`SyntaxTree`] if `doc` matches the most recently parsed snapshot.
    pub(crate) fn cached_syntax_tree(&self, doc: &Text) -> Option<SyntaxTree> {
        if self.last_doc_version == doc.version_id() {
            self.last_syntax_tree.clone()
        } else {
            None
        }
    }

    /// Returns the version id of the most recently parsed document.
    pub(crate) fn last_doc_version(&self) -> u64 {
        self.last_doc_version
    }

    /// Returns the most recently parsed raw Tree-sitter [`Tree`], if any.
    pub fn tree(&self) -> Option<&Tree> {
        self.tree.as_ref()
    }

    /// Total number of parses performed by this session.
    pub fn parse_count(&self) -> usize {
        self.parse_count
    }

    /// Number of parses that reused a previous Tree-sitter tree incrementally.
    pub fn incremental_count(&self) -> usize {
        self.incremental_count
    }

    /// Extracts all foldable multi-line ranges from the latest Tree-sitter [`Tree`].
    pub fn extract_folds(&mut self, doc: &Text) -> Vec<FoldRange> {
        let Some(tree) = self.tree.as_ref() else {
            return Vec::new();
        };
        extract_folds_from_tree(tree, &self.config, &mut self.cursor, doc)
    }

    fn extract_full_output(&mut self, doc: &Text) -> ParseOutput {
        let Some(tree) = self.tree.take() else {
            return ParseOutput::default();
        };
        let tokens = self.extract_tokens_in_range(&tree, doc, None);
        let syntax_tree = build_syntax_tree(tree.root_node(), doc.len_bytes());
        self.tree = Some(tree);
        ParseOutput {
            tokens,
            tree: syntax_tree,
        }
    }

    fn extract_tokens_in_range(
        &mut self,
        tree: &Tree,
        doc: &Text,
        byte_range: Option<Range<usize>>,
    ) -> Vec<Token> {
        let mut raw_captures: Vec<RawCapture> = Vec::new();
        let mut order = 0usize;

        collect_query_captures(
            &mut self.cursor,
            &self.config.highlights_query,
            tree.root_node(),
            doc,
            &self.config.capture_mapper,
            0,
            byte_range.clone(),
            &mut order,
            &mut raw_captures,
        );

        // Inline injections (e.g. Markdown inline bold/italic/code/links) scoped to `byte_range`
        // so incremental edits only re-parse inline hosts overlapping the dirty window.
        for (idx, inj) in self.config.inline_injections.iter().enumerate() {
            let ranges =
                collect_node_ranges(tree.root_node(), &inj.host_node_kinds, byte_range.as_ref());
            if ranges.is_empty() {
                continue;
            }
            let inline_parser = &mut self.inline_parsers[idx];
            if inline_parser.set_included_ranges(&ranges).is_ok()
                && let Some(inline_tree) = parse_text(inline_parser, doc, None)
            {
                collect_query_captures(
                    &mut self.cursor,
                    &inj.highlights_query,
                    inline_tree.root_node(),
                    doc,
                    &self.config.capture_mapper,
                    1 + idx as u8,
                    byte_range.clone(),
                    &mut order,
                    &mut raw_captures,
                );
            }
        }

        let mut tokens = flatten_captures(raw_captures, doc);
        if let Some(window) = byte_range {
            tokens.retain_mut(|tok| {
                tok.range.start = tok.range.start.max(window.start);
                tok.range.end = tok.range.end.min(window.end);
                tok.range.start < tok.range.end
            });
        }
        tokens
    }

    fn splice_incremental_tokens(
        &mut self,
        new_tree: &Tree,
        new_doc: &Text,
        changes: &ChangeSet,
        dirty_windows: &[Range<usize>],
    ) -> Vec<Token> {
        let table = changes.desc().build_map_table();
        let mut map_cursor = 0usize;

        // 1. Remap untouched tokens outside all dirty windows in O(T + C).
        let doc_len = new_doc.len_bytes();
        let mut preserved: Vec<Token> = Vec::with_capacity(self.last_tokens.len());
        let mut win_idx = 0usize;
        for tok in &self.last_tokens {
            let start = table
                .map_pos_monotonic(
                    &mut map_cursor,
                    tok.range.start,
                    Assoc::After,
                    MapMode::Simple,
                )
                .unwrap_or(0)
                .min(doc_len);
            let end = table
                .map_pos_from(map_cursor, tok.range.end, Assoc::Before, MapMode::Simple)
                .unwrap_or(start)
                .min(doc_len);
            if start >= end {
                continue;
            }
            while win_idx < dirty_windows.len() && dirty_windows[win_idx].end <= start {
                win_idx += 1;
            }
            if win_idx < dirty_windows.len() && dirty_windows[win_idx].start < end {
                // Token overlaps a dirty window -> drop (will be replaced by fresh query).
                continue;
            }
            preserved.push(Token::new(start..end, tok.tag.clone()));
        }

        // 2. Query only the dirty windows and merge in sorted order (moving out of `preserved`).
        let mut fresh_groups: Vec<Vec<Token>> = Vec::with_capacity(dirty_windows.len());
        for win in dirty_windows {
            fresh_groups.push(self.extract_tokens_in_range(new_tree, new_doc, Some(win.clone())));
        }

        let mut merged: Vec<Token> = Vec::with_capacity(preserved.len() + 64);
        let mut p_iter = preserved.into_iter().peekable();

        let push_coalesced = |out: &mut Vec<Token>, tok: Token| {
            if let Some(prev) = out.last_mut()
                && prev.range.end == tok.range.start
                && prev.tag == tok.tag
            {
                prev.range.end = tok.range.end;
            } else {
                out.push(tok);
            }
        };

        for (win, fresh) in dirty_windows.iter().zip(fresh_groups) {
            while let Some(tok) = p_iter.peek() {
                if tok.range.end <= win.start {
                    push_coalesced(&mut merged, p_iter.next().unwrap());
                } else {
                    break;
                }
            }
            for tok in fresh {
                push_coalesced(&mut merged, tok);
            }
        }
        for tok in p_iter {
            push_coalesced(&mut merged, tok);
        }

        merged
    }
}

/// Computes merged dirty byte windows in `new_doc` from `old_tree.changed_ranges(&new_tree)`
/// and `changes`, expanding each window to its enclosing top-level AST child so multi-node
/// query patterns always see full context.
fn compute_dirty_windows(
    old_tree: &Tree,
    new_tree: &Tree,
    changes: &ChangeSet,
    new_doc: &Text,
) -> Vec<Range<usize>> {
    let doc_len = new_doc.len_bytes();
    if doc_len == 0 {
        return Vec::new();
    }

    let mut raw: Vec<Range<usize>> = Vec::new();
    for r in old_tree.changed_ranges(new_tree) {
        let s = r.start_byte.min(doc_len);
        let e = r.end_byte.min(doc_len);
        raw.push(s..e.max(s));
    }
    changes.iter_changes(|_, _, from_b, to_b, _| {
        let s = from_b.min(doc_len);
        let e = to_b.min(doc_len);
        raw.push(s..e.max(s));
    });

    if raw.is_empty() {
        return Vec::new();
    }

    let root = new_tree.root_node();
    let mut expanded: Vec<Range<usize>> = Vec::with_capacity(raw.len());
    for r in raw {
        // Expand to enclosing top-level child of `root` (e.g. a function, struct, or class).
        // If `root` has a single huge child (like a giant JSON root object), fall back to
        // line boundaries so we don't re-query the entire file.
        let mut start = r.start;
        let mut end = r.end;

        if let Some(mut node) = root.descendant_for_byte_range(start, end) {
            while let Some(parent) = node.parent() {
                if parent.id() == root.id() {
                    break;
                }
                node = parent;
            }
            let nr = node.byte_range();
            if nr.end.saturating_sub(nr.start) * 2 < doc_len {
                start = start.min(nr.start);
                end = end.max(nr.end);
            }
        }

        // Always snap to full line boundaries so line comments and single-line tokens stay intact.
        let start_line = new_doc.line_info_at(start.min(doc_len));
        let end_line = new_doc.line_info_at(end.min(doc_len));
        let snapped_start = start_line.from;
        let snapped_end = end_line.to_with_newline.min(doc_len);
        if snapped_start < snapped_end {
            expanded.push(snapped_start..snapped_end);
        }
    }

    expanded.sort_by_key(|r| (r.start, r.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(expanded.len());
    for r in expanded {
        if let Some(last) = merged.last_mut()
            && r.start <= last.end
        {
            last.end = last.end.max(r.end);
        } else {
            merged.push(r);
        }
    }
    merged
}

// ---------------------------------------------------------------------------
// Zero-copy `Text` (ropey) adapters for Tree-sitter Parser & QueryCursor
// ---------------------------------------------------------------------------

fn parse_text(parser: &mut Parser, doc: &Text, old_tree: Option<&Tree>) -> Option<Tree> {
    let rope = doc.rope();
    let total_bytes = rope.len_bytes();
    parser.parse_with_options(
        &mut |byte_offset: usize, _pos: Point| -> &[u8] {
            if byte_offset >= total_bytes {
                return &[];
            }
            let (chunk, chunk_byte_idx, _, _) = rope.chunk_at_byte(byte_offset);
            &chunk.as_bytes()[byte_offset - chunk_byte_idx..]
        },
        old_tree,
        None,
    )
}

struct RopeTextProvider<'a> {
    doc: &'a Text,
}

struct RopeByteChunks<'a> {
    chunks: ropey::iter::Chunks<'a>,
}

impl<'a> Iterator for RopeByteChunks<'a> {
    type Item = &'a [u8];

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.chunks.next().map(str::as_bytes)
    }
}

impl<'a> TextProvider<&'a [u8]> for RopeTextProvider<'a> {
    type I = RopeByteChunks<'a>;

    fn text(&mut self, node: Node) -> Self::I {
        let len = self.doc.len_bytes();
        let start = self.doc.floor_char_boundary(node.start_byte().min(len));
        let end = self.doc.floor_char_boundary(node.end_byte().min(len));
        let slice = if start < end {
            self.doc.rope().byte_slice(start..end)
        } else {
            self.doc.rope().byte_slice(0..0)
        };
        RopeByteChunks {
            chunks: slice.chunks(),
        }
    }
}

// ---------------------------------------------------------------------------
// Exact ChangeSet -> Vec<tree_sitter::InputEdit> conversion
// ---------------------------------------------------------------------------

/// Converts a `damirror-state` [`ChangeSet`] into sequential Tree-sitter [`InputEdit`]s
/// suitable for `tree.edit(&edit)` in `O(K log N)` with zero heap copies of deleted text.
pub fn changeset_to_input_edits(
    old_doc: &Text,
    new_doc: &Text,
    changes: &ChangeSet,
) -> Vec<InputEdit> {
    let mut edits = Vec::new();
    changes.iter_changes(|from_a, to_a, from_b, to_b, _inserted| {
        let deleted_len = to_a.saturating_sub(from_a);
        let start_byte = from_b;
        let old_end_byte = from_b + deleted_len;
        let new_end_byte = to_b;

        let start_position = byte_to_point(new_doc, start_byte);
        let new_end_position = byte_to_point(new_doc, new_end_byte);
        let old_end_position = if deleted_len == 0 {
            start_position
        } else {
            let old_start = byte_to_point(old_doc, from_a);
            let old_end = byte_to_point(old_doc, to_a);
            let row_delta = old_end.row.saturating_sub(old_start.row);
            if row_delta == 0 {
                Point::new(
                    start_position.row,
                    start_position.column + old_end.column.saturating_sub(old_start.column),
                )
            } else {
                Point::new(start_position.row + row_delta, old_end.column)
            }
        };

        edits.push(InputEdit {
            start_byte,
            old_end_byte,
            new_end_byte,
            start_position,
            old_end_position,
            new_end_position,
        });
    });
    edits
}

#[inline]
fn byte_to_point(doc: &Text, byte: usize) -> Point {
    let clamped = byte.min(doc.len_bytes());
    let info = doc.line_info_at(clamped);
    Point::new(info.index, clamped - info.from)
}

// ---------------------------------------------------------------------------
// Query capture collection & O(C log C) non-overlapping sweep-line flattener
// ---------------------------------------------------------------------------

struct RawCapture {
    start: usize,
    end: usize,
    layer: u8,
    order: usize,
    /// `None` represents an explicit `@none` clearing capture.
    tag: Option<HighlightTag>,
}

/// Tag specificity for breaking ties when two patterns in `highlights.scm` capture the
/// exact same byte range (e.g. `@string.special.key` vs `@string` in JSON, or
/// `@function`/`@constant` vs `@variable` in Python).
fn tag_specificity(tag: &Option<HighlightTag>) -> u8 {
    match tag {
        // Explicit `@none` clearing capture always takes effect over generic container styles.
        None => 3,
        Some(HighlightTag::VariableName) => 0,
        Some(HighlightTag::String | HighlightTag::Punctuation) => 1,
        Some(_) => 2,
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_query_captures(
    cursor: &mut QueryCursor,
    query: &Query,
    root: Node<'_>,
    doc: &Text,
    mapper: &CaptureMapper,
    layer: u8,
    byte_range: Option<Range<usize>>,
    order: &mut usize,
    out: &mut Vec<RawCapture>,
) {
    match byte_range {
        Some(r) => {
            cursor.set_byte_range(r);
        }
        None => {
            cursor.set_byte_range(0..usize::MAX);
        }
    }

    let capture_names = query.capture_names();
    let provider = RopeTextProvider { doc };
    let mut captures = cursor.captures(query, root, provider);

    while let Some((m, capture_idx)) = captures.next() {
        let cap = m.captures[*capture_idx];
        let range = cap.node.byte_range();
        if range.start >= range.end {
            continue;
        }
        let name = capture_names[cap.index as usize];
        if name.starts_with('_') {
            continue;
        }
        let tag = if name == "none" {
            None
        } else {
            let Some(mapped) = mapper(name) else {
                continue;
            };
            Some(mapped)
        };
        let ord = *order;
        *order += 1;
        out.push(RawCapture {
            start: range.start,
            end: range.end,
            layer,
            order: ord,
            tag,
        });
    }
}

#[derive(Clone, Eq, PartialEq)]
struct ActiveSpan {
    layer: u8,
    neg_len: Reverse<usize>,
    specificity: u8,
    neg_order: Reverse<usize>,
    end: usize,
    tag: Option<HighlightTag>,
}

impl Ord for ActiveSpan {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.layer, self.neg_len, self.specificity, self.neg_order).cmp(&(
            other.layer,
            other.neg_len,
            other.specificity,
            other.neg_order,
        ))
    }
}

impl PartialOrd for ActiveSpan {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Resolves overlapping captures into strictly disjoint, sorted, coalesced [`Token`]s.
///
/// Precedence at any byte offset:
/// 1. Higher injection layer (e.g. inline Markdown over block Markdown).
/// 2. Narrower span (inner tokens such as escapes or identifiers win over outer containers).
/// 3. Higher semantic specificity (e.g. `@string.special.key` over `@string`, `@function` over `@variable`).
/// 4. Earlier pattern in `highlights.scm` (standard `tree-sitter-highlight` rule order).
fn flatten_captures(mut captures: Vec<RawCapture>, doc: &Text) -> Vec<Token> {
    if captures.is_empty() {
        return Vec::new();
    }

    let doc_len = doc.len_bytes();
    captures.retain_mut(|c| {
        c.start = doc.floor_char_boundary(c.start.min(doc_len));
        c.end = doc.floor_char_boundary(c.end.min(doc_len));
        c.start < c.end
    });
    if captures.is_empty() {
        return Vec::new();
    }

    captures.sort_by_key(|c| (c.start, c.order));

    let mut coords = Vec::with_capacity(captures.len() * 2);
    for c in &captures {
        coords.push(c.start);
        coords.push(c.end);
    }
    coords.sort_unstable();
    coords.dedup();

    let mut heap: BinaryHeap<ActiveSpan> = BinaryHeap::new();
    let mut cap_idx = 0usize;
    let mut tokens: Vec<Token> = Vec::with_capacity(captures.len());

    for win in coords.windows(2) {
        let seg_start = win[0];
        let seg_end = win[1];
        if seg_start >= seg_end {
            continue;
        }

        while cap_idx < captures.len() && captures[cap_idx].start <= seg_start {
            let c = &captures[cap_idx];
            if c.end > seg_start {
                heap.push(ActiveSpan {
                    layer: c.layer,
                    neg_len: Reverse(c.end - c.start),
                    specificity: tag_specificity(&c.tag),
                    neg_order: Reverse(c.order),
                    end: c.end,
                    tag: c.tag.clone(),
                });
            }
            cap_idx += 1;
        }

        while let Some(top) = heap.peek() {
            if top.end <= seg_start {
                heap.pop();
            } else {
                break;
            }
        }

        if let Some(top) = heap.peek()
            && let Some(tag) = &top.tag
        {
            if let Some(prev) = tokens.last_mut()
                && prev.range.end == seg_start
                && prev.tag == *tag
            {
                prev.range.end = seg_end;
            } else {
                tokens.push(Token::new(seg_start..seg_end, tag.clone()));
            }
        }
    }

    tokens
}

// ---------------------------------------------------------------------------
// Iterative TreeCursor -> `damirror_language::SyntaxTree` conversion
// ---------------------------------------------------------------------------

/// Iteratively converts a Tree-sitter CST into a `damirror-language` [`SyntaxTree`]
/// containing all named AST nodes (plus `ERROR` nodes) with zero recursion.
fn build_syntax_tree(root: Node<'_>, doc_len: usize) -> SyntaxTree {
    let mut builder = SyntaxTreeBuilder::new(SharedString::new_static(root.kind()), 0..doc_len);
    let mut cursor = root.walk();

    if !cursor.goto_first_child() {
        return builder.finish(doc_len);
    }

    // Track whether each depth level pushed a node onto `SyntaxTreeBuilder`.
    let mut entered_stack: Vec<(bool, usize)> = Vec::with_capacity(32);

    loop {
        let node = cursor.node();
        let include = node.is_named() || node.is_error();
        let end = node.end_byte().min(doc_len);
        let start = node.start_byte().min(end);

        if cursor.goto_first_child() {
            if include {
                builder.enter(SharedString::new_static(node.kind()), start, None);
            }
            entered_stack.push((include, end));
            continue;
        }

        if include {
            builder.leaf(SharedString::new_static(node.kind()), start..end, None);
        }

        // Advance to next sibling or unwind up the tree.
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return builder.finish(doc_len);
            }
            if let Some((was_entered, close_end)) = entered_stack.pop()
                && was_entered
            {
                builder.exit(close_end);
            }
        }
    }
}

/// Collects non-overlapping `tree_sitter::Range`s for every node matching `kinds`,
/// pruning subtrees outside `byte_range` when provided.
fn collect_node_ranges(
    root: Node<'_>,
    kinds: &std::collections::HashSet<String>,
    byte_range: Option<&Range<usize>>,
) -> Vec<tree_sitter::Range> {
    let mut out = Vec::new();
    let mut cursor = root.walk();

    loop {
        let node = cursor.node();
        let outside =
            byte_range.is_some_and(|w| node.end_byte() <= w.start || node.start_byte() >= w.end);

        if !outside && kinds.contains(node.kind()) {
            let r = node.range();
            if r.start_byte < r.end_byte {
                out.push(r);
            }
            // Don't descend inside a matched injection host node.
        } else if !outside && cursor.goto_first_child() {
            continue;
        }

        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return out;
            }
        }
    }
}

/// Resolves the outermost foldable range starting on `line` in `O(depth)` time via
/// `TreeCursor::goto_first_child_for_byte` and line-scoped `folds.scm` queries.
pub(crate) fn extract_fold_at_line(
    tree: &Tree,
    config: &TreeSitterConfig,
    cursor: &mut QueryCursor,
    doc: &Text,
    line: usize,
) -> Option<FoldRange> {
    let line_count = doc.len_lines();
    if !config.has_folding() || line + 1 >= line_count {
        return None;
    }
    let line_info = doc.line_info(line);
    let doc_len = doc.len_bytes();
    let mut best_end: Option<usize> = None;

    let mut consider = |byte_range: Range<usize>| {
        if byte_range.start >= byte_range.end {
            return;
        }
        let start_line = doc.line_of_byte(byte_range.start.min(doc_len));
        if start_line != line {
            return;
        }
        let end_probe = byte_range.end.saturating_sub(1).min(doc_len);
        let mut end_line = doc.line_of_byte(end_probe);
        while end_line > start_line && is_line_blank(doc, end_line) {
            end_line -= 1;
        }
        if end_line > start_line && end_line < line_count {
            best_end = Some(best_end.map_or(end_line, |cur| cur.max(end_line)));
        }
    };

    // 1. Line-scoped `@fold` query captures.
    if let Some(folds_query) = config.folds_query.as_ref() {
        cursor.set_byte_range(line_info.from..line_info.to_with_newline.max(line_info.from + 1));
        let names = folds_query.capture_names();
        let provider = RopeTextProvider { doc };
        let mut caps = cursor.captures(folds_query, tree.root_node(), provider);
        while let Some((m, cap_idx)) = caps.next() {
            let cap = m.captures[*cap_idx];
            if names[cap.index as usize] == "fold" {
                consider(cap.node.byte_range());
            }
        }
    }

    // 2. Range-pruned TreeCursor descent touching ONLY nodes intersecting `[line_info.from, line_info.to]`.
    if !config.fold_node_kinds.is_empty() {
        let mut stack: Vec<Node<'_>> = vec![tree.root_node()];
        while let Some(node) = stack.pop() {
            let r = node.byte_range();
            if r.end <= line_info.from || r.start > line_info.to {
                continue;
            }
            if r.start >= line_info.from
                && r.start <= line_info.to
                && r.end > line_info.to
                && node.is_named()
                && config.fold_node_kinds.contains(node.kind())
            {
                consider(r);
            }
            let mut walk = node.walk();
            if walk.goto_first_child_for_byte(line_info.from).is_some() {
                loop {
                    let child = walk.node();
                    if child.start_byte() > line_info.to {
                        break;
                    }
                    if child.end_byte() > line_info.from {
                        stack.push(child);
                    }
                    if !walk.goto_next_sibling() {
                        break;
                    }
                }
            }
        }
    }

    best_end.map(|end_line| FoldRange {
        start_line: line,
        end_line,
    })
}

fn is_line_blank(doc: &Text, line_idx: usize) -> bool {
    let info = doc.line_info(line_idx);
    if info.from >= info.to {
        return true;
    }
    let end = doc.floor_char_boundary(info.from.saturating_add(512).min(info.to));
    if !doc.slice_str(info.from..end).trim().is_empty() {
        return false;
    }
    end >= info.to
}

// ---------------------------------------------------------------------------
// Fold extraction (`folds.scm` + configured `fold_node_kinds`)
// ---------------------------------------------------------------------------

pub(crate) fn extract_folds_from_tree(
    tree: &Tree,
    config: &TreeSitterConfig,
    cursor: &mut QueryCursor,
    doc: &Text,
) -> Vec<FoldRange> {
    if !config.has_folding() {
        return Vec::new();
    }

    let line_count = doc.len_lines();
    // Map `start_line -> largest end_line` for clean outer-node folding on each line.
    let mut by_start: BTreeMap<usize, usize> = BTreeMap::new();

    let mut record_range = |byte_range: Range<usize>| {
        if byte_range.start >= byte_range.end || line_count < 2 {
            return;
        }
        let start_line = doc.line_of_byte(byte_range.start.min(doc.len_bytes()));
        // Subtract 1 byte from `end` when a node's range includes a trailing newline
        // (common in Python blocks and Markdown sections) so the fold ends on its last content line.
        let end_probe = byte_range.end.saturating_sub(1).min(doc.len_bytes());
        let mut end_line = doc.line_of_byte(end_probe);
        while end_line > start_line && doc.line_text(end_line).trim().is_empty() {
            end_line -= 1;
        }
        if end_line > start_line && end_line < line_count {
            by_start
                .entry(start_line)
                .and_modify(|cur| *cur = (*cur).max(end_line))
                .or_insert(end_line);
        }
    };

    // 1. Optional `@fold` captures from `folds.scm`.
    if let Some(folds_query) = config.folds_query.as_ref() {
        cursor.set_byte_range(0..usize::MAX);
        let names = folds_query.capture_names();
        let provider = RopeTextProvider { doc };
        let mut caps = cursor.captures(folds_query, tree.root_node(), provider);
        while let Some((m, cap_idx)) = caps.next() {
            let cap = m.captures[*cap_idx];
            if names[cap.index as usize] == "fold" {
                record_range(cap.node.byte_range());
            }
        }
    }

    // 2. Configured foldable AST node kinds (iterative walk).
    if !config.fold_node_kinds.is_empty() {
        let mut walk = tree.root_node().walk();
        loop {
            let node = walk.node();
            if node.is_named() && config.fold_node_kinds.contains(node.kind()) {
                record_range(node.byte_range());
            }
            if walk.goto_first_child() {
                continue;
            }
            loop {
                if walk.goto_next_sibling() {
                    break;
                }
                if !walk.goto_parent() {
                    return by_start
                        .into_iter()
                        .map(|(start_line, end_line)| FoldRange {
                            start_line,
                            end_line,
                        })
                        .collect();
                }
            }
        }
    }

    by_start
        .into_iter()
        .map(|(start_line, end_line)| FoldRange {
            start_line,
            end_line,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use damirror_state::ChangeSpec;

    #[test]
    fn changeset_to_input_edits_handles_multiline_multicursor_and_utf8() {
        let old = Text::from("ab\ncd\n🦀ef");
        let changes = ChangeSet::from_specs(
            old.len_bytes(),
            [
                ChangeSpec::replace(0..2, "1\n23"),
                ChangeSpec::replace(6..10, "漢"), // replaces 4-byte 🦀 with 3-byte 漢
            ],
        )
        .unwrap();
        let new = changes.apply(&old).unwrap();
        assert_eq!(new.to_string(), "1\n23\ncd\n漢ef");

        let edits = changeset_to_input_edits(&old, &new, &changes);
        assert_eq!(edits.len(), 2);

        // Edit 1: "ab" (0..2) -> "1\n23" (0..4)
        assert_eq!(edits[0].start_byte, 0);
        assert_eq!(edits[0].old_end_byte, 2);
        assert_eq!(edits[0].new_end_byte, 4);
        assert_eq!(edits[0].start_position, Point::new(0, 0));
        assert_eq!(edits[0].old_end_position, Point::new(0, 2));
        assert_eq!(edits[0].new_end_position, Point::new(1, 2));

        // Edit 2: "🦀" (shifted to byte 8..12) -> "漢" (8..11) on row 3, col 0
        assert_eq!(edits[1].start_byte, 8);
        assert_eq!(edits[1].old_end_byte, 12);
        assert_eq!(edits[1].new_end_byte, 11);
        assert_eq!(edits[1].start_position, Point::new(3, 0));
        assert_eq!(edits[1].old_end_position, Point::new(3, 4));
        assert_eq!(edits[1].new_end_position, Point::new(3, 3));
    }

    #[test]
    fn flatten_captures_resolves_nesting_precedence_and_none_clearing() {
        let doc = Text::from("0123456789");
        let raw = vec![
            // Outer string 0..10
            RawCapture {
                start: 0,
                end: 10,
                layer: 0,
                order: 0,
                tag: Some(HighlightTag::String),
            },
            // Inner escape 3..5 overrides outer string
            RawCapture {
                start: 3,
                end: 5,
                layer: 0,
                order: 1,
                tag: Some(HighlightTag::Operator),
            },
            // Explicit @none clearing 7..9 removes highlight
            RawCapture {
                start: 7,
                end: 9,
                layer: 0,
                order: 2,
                tag: None,
            },
        ];

        let flat = flatten_captures(raw, &doc);
        assert_eq!(
            flat,
            vec![
                Token::new(0..3, HighlightTag::String),
                Token::new(3..5, HighlightTag::Operator),
                Token::new(5..7, HighlightTag::String),
                Token::new(9..10, HighlightTag::String),
            ]
        );
    }
}
