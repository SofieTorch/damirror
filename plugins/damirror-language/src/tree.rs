//! Parser-agnostic structured syntax tree (`SyntaxTree`, `SyntaxNode`, `NodeId`,
//! `SyntaxTreeBuilder`, `SyntaxTreeField`, [`syntax_tree`]).
//!
//! External parsers (`tree-sitter`, `typst-syntax`, `syn`, etc.) can construct a
//! [`SyntaxTree`] directly via [`SyntaxTreeBuilder`] by overriding
//! [`crate::SyntaxProvider::parse_tree`] or [`crate::SyntaxProvider::parse_incremental`].
//! Tokenizers that only implement `tokenize` automatically receive a linear-time
//! delimiter-nested tree (`BraceBlock`, `ParenGroup`, `BracketGroup`, `CodeFence`)
//! via [`SyntaxTree::from_tokens_and_delimiters`].

use std::ops::Range;
use std::sync::Arc;

use damirror_state::{Assoc, ChangeDesc, EditorState, StateField, Text, Transaction};
use gpui::SharedString;

use crate::highlight::{HighlightTag, SyntaxSnapshotField, Token};

/// Arena index identifying a [`SyntaxNode`] inside a [`SyntaxTree`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeId(pub usize);

/// A single immutable node inside a [`SyntaxTree`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxNode {
    pub id: NodeId,
    /// Grammar rule or node kind (e.g. `"Document"`, `"BraceBlock"`, `"ParenGroup"`,
    /// `"CodeFence"`, `"Comment"`, `"String"`, or a `tree-sitter` node kind).
    pub kind: SharedString,
    /// UTF-8 byte span in the source document.
    pub range: Range<usize>,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    /// Optional semantic [`HighlightTag`] attached to this node.
    pub highlight: Option<HighlightTag>,
}

impl SyntaxNode {
    /// Returns `true` if `pos` falls inside `self.range` (inclusive of start, exclusive of end,
    /// or equal to start for empty nodes).
    #[inline]
    pub fn contains(&self, pos: usize) -> bool {
        if self.range.is_empty() {
            pos == self.range.start
        } else {
            pos >= self.range.start && pos < self.range.end
        }
    }

    /// Returns `true` if `pos` falls within `self.range.start..=self.range.end`.
    #[inline]
    pub fn contains_inclusive(&self, pos: usize) -> bool {
        pos >= self.range.start && pos <= self.range.end
    }
}

/// Immutable, arena-backed syntax tree attached to [`EditorState`] via [`SyntaxTreeField`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyntaxTree {
    nodes: Vec<SyntaxNode>,
}

impl SyntaxTree {
    /// Returns the root node (`NodeId(0)`), if non-empty.
    #[inline]
    pub fn root(&self) -> Option<&SyntaxNode> {
        self.nodes.first()
    }

    /// Returns the node at `id`, if valid.
    #[inline]
    pub fn get(&self, id: NodeId) -> Option<&SyntaxNode> {
        self.nodes.get(id.0)
    }

    /// Total number of nodes in the tree.
    #[inline]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Returns `true` if the tree contains no nodes.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Iterates over the direct child nodes of `id`.
    pub fn children(&self, id: NodeId) -> impl Iterator<Item = &SyntaxNode> {
        self.nodes
            .get(id.0)
            .map(|n| n.children.as_slice())
            .unwrap_or(&[])
            .iter()
            .filter_map(|&cid| self.nodes.get(cid.0))
    }

    /// Returns the deepest (innermost) [`SyntaxNode`] containing byte offset `pos`.
    ///
    /// Uses binary search over sorted child spans for `O(depth * log(children))` lookups.
    pub fn node_at(&self, pos: usize) -> Option<&SyntaxNode> {
        let mut cur = self.root()?;
        if !cur.contains_inclusive(pos) {
            return None;
        }
        loop {
            if cur.children.is_empty() {
                return Some(cur);
            }
            // Find the count of children whose `range.start <= pos`.
            // Children are ordered by `range.start` (non-overlapping siblings).
            let upper = cur.children.partition_point(|&cid| {
                self.nodes.get(cid.0).is_some_and(|c| c.range.start <= pos)
            });

            // Prefer strict interior match first; fall back to inclusive boundary match.
            let mut strict_match: Option<&SyntaxNode> = None;
            let mut inclusive_match: Option<&SyntaxNode> = None;

            // Check the candidate(s) immediately preceding `upper` (walking back only while
            // zero-width or equal-start nodes could share `pos`).
            let mut i = upper;
            while i > 0 {
                i -= 1;
                let Some(child) = self.nodes.get(cur.children[i].0) else {
                    continue;
                };
                if child.contains(pos) {
                    strict_match = Some(child);
                } else if child.contains_inclusive(pos) {
                    inclusive_match = Some(child);
                } else if child.range.end < pos {
                    break;
                }
            }

            match strict_match.or(inclusive_match) {
                Some(child) => cur = child,
                None => return Some(cur),
            }
        }
    }

    /// Returns the ancestor chain from the deepest node at `pos` up to the root.
    pub fn ancestors(&self, pos: usize) -> Vec<&SyntaxNode> {
        let mut out = Vec::new();
        let mut cur = self.node_at(pos);
        while let Some(node) = cur {
            out.push(node);
            cur = node.parent.and_then(|pid| self.get(pid));
        }
        out
    }

    /// Returns the innermost node at `pos` whose `kind` matches `kind`.
    pub fn enclosing_of_kind(&self, pos: usize, kind: &str) -> Option<&SyntaxNode> {
        self.ancestors(pos)
            .into_iter()
            .find(|node| node.kind.as_ref() == kind)
    }

    /// Extracts all semantic [`Token`] spans from nodes that carry a [`HighlightTag`].
    pub fn collect_tokens(&self) -> Vec<Token> {
        let mut tokens: Vec<Token> = self
            .nodes
            .iter()
            .filter_map(|n| {
                n.highlight
                    .as_ref()
                    .filter(|_| n.range.start < n.range.end)
                    .map(|tag| Token::new(n.range.clone(), tag.clone()))
            })
            .collect();
        tokens.sort_by_key(|t| (t.range.start, t.range.end));
        tokens
    }

    /// Remaps all node byte ranges through `desc` so an async/background syntax tree
    /// stays aligned with user edits until the next background parse completes.
    pub fn map_changes(&self, desc: &ChangeDesc, new_doc: &Text) -> Self {
        let doc_len = new_doc.len_bytes();
        let nodes = self
            .nodes
            .iter()
            .map(|n| {
                let mut cloned = n.clone();
                if n.parent.is_none() {
                    cloned.range = 0..doc_len;
                } else {
                    let start =
                        new_doc.floor_char_boundary(desc.map_pos(n.range.start, Assoc::After));
                    let end = new_doc.floor_char_boundary(desc.map_pos(n.range.end, Assoc::Before));
                    cloned.range = start..end.max(start);
                }
                cloned
            })
            .collect();
        Self { nodes }
    }

    /// Builds a structured delimiter-nested syntax tree in linear `O(N + T)` time from a
    /// document and flat [`Token`] stream, grouping `{ ... }` (`"BraceBlock"`),
    /// `( ... )` (`"ParenGroup"`), `[ ... ]` (`"BracketGroup"`), and fenced
    /// ```` ``` ... ``` ```` (`"CodeFence"`) scopes while skipping delimiters inside
    /// `String` or `Comment` tokens via a single monotonic cursor.
    pub fn from_tokens_and_delimiters(doc: &Text, tokens: &[Token]) -> Self {
        let src = doc.to_string();
        let doc_len = src.len();
        let mut builder = SyntaxTreeBuilder::new("Document", 0..doc_len);

        // Ensure tokens are ordered by start offset so the single-pass cursor stays linear.
        let owned_sorted: Vec<Token>;
        let is_sorted = tokens
            .windows(2)
            .all(|w| w[0].range.start <= w[1].range.start);
        let ordered: &[Token] = if is_sorted {
            tokens
        } else {
            let mut copy = tokens.to_vec();
            copy.sort_by_key(|t| (t.range.start, t.range.end));
            owned_sorted = copy;
            &owned_sorted
        };

        // Build strictly disjoint, sorted string/comment exclusion spans in O(T).
        let mut skip_spans: Vec<Range<usize>> = Vec::new();
        for tok in ordered {
            let is_skip = matches!(tok.tag, HighlightTag::String | HighlightTag::Comment)
                || matches!(
                    &tok.tag,
                    HighlightTag::Custom(name)
                        if name.as_ref() == "string"
                            || name.starts_with("string.")
                            || name.as_ref() == "comment"
                            || name.starts_with("comment.")
                );
            if !is_skip || tok.range.start >= tok.range.end {
                continue;
            }
            let clamped = tok.range.start.min(doc_len)..tok.range.end.min(doc_len);
            if clamped.start >= clamped.end {
                continue;
            }
            if let Some(last) = skip_spans.last_mut()
                && clamped.start <= last.end
            {
                last.end = last.end.max(clamped.end);
            } else {
                skip_spans.push(clamped);
            }
        }

        // Track open structural scopes: (expected_closer_byte, is_fence).
        let mut open_stack: Vec<(u8, bool)> = Vec::new();
        let mut tok_idx = 0usize;
        let mut skip_idx = 0usize;
        let bytes = src.as_bytes();
        let mut i = 0usize;

        while i < doc_len {
            // Advance monotonic skip cursor past any finished string/comment spans.
            while skip_idx < skip_spans.len() && skip_spans[skip_idx].end <= i {
                skip_idx += 1;
            }

            // Flush any leaf tokens starting strictly before `i`.
            while tok_idx < ordered.len() && ordered[tok_idx].range.start < i {
                let tok = &ordered[tok_idx];
                builder.leaf(tag_kind(&tok.tag), tok.range.clone(), Some(tok.tag.clone()));
                tok_idx += 1;
            }

            // Jump straight over string/comment spans in O(1) — zero per-char scanning!
            if skip_idx < skip_spans.len() && i >= skip_spans[skip_idx].start {
                i = skip_spans[skip_idx].end;
                continue;
            }

            // Detect fenced code blocks at start of line (` ``` `).
            let at_line_start = i == 0 || bytes[i - 1] == b'\n';
            if at_line_start {
                let mut ws = i;
                while ws < doc_len && (bytes[ws] == b' ' || bytes[ws] == b'\t') {
                    ws += 1;
                }
                while skip_idx < skip_spans.len() && skip_spans[skip_idx].end <= ws {
                    skip_idx += 1;
                }
                let ws_in_skip = skip_idx < skip_spans.len() && ws >= skip_spans[skip_idx].start;
                if !ws_in_skip && src[ws..].starts_with("```") {
                    let line_end = src[ws..].find('\n').map(|o| ws + o).unwrap_or(doc_len);
                    if open_stack.last().is_some_and(|&(_, is_fence)| is_fence) {
                        open_stack.pop();
                        builder.exit(line_end);
                    } else {
                        open_stack.push((b'`', true));
                        builder.enter("CodeFence", ws, None);
                    }
                    i = (line_end + 1).min(doc_len);
                    continue;
                }
            }

            // Inside a fenced code block, ignore language delimiters (`{`, `}`, `(`, `)`, `[`, `]`)
            // so stray braces inside code fences cannot pop outer structural scopes.
            if open_stack.last().is_some_and(|&(_, is_fence)| is_fence) {
                i += src[i..].chars().next().map_or(1, char::len_utf8);
                continue;
            }

            match bytes[i] {
                b'{' => {
                    open_stack.push((b'}', false));
                    builder.enter("BraceBlock", i, None);
                    i += 1;
                    continue;
                }
                b'(' => {
                    open_stack.push((b')', false));
                    builder.enter("ParenGroup", i, None);
                    i += 1;
                    continue;
                }
                b'[' => {
                    open_stack.push((b']', false));
                    builder.enter("BracketGroup", i, None);
                    i += 1;
                    continue;
                }
                b'}' | b')' | b']' => {
                    let ch = bytes[i];
                    if let Some(pos) = open_stack
                        .iter()
                        .rposition(|&(expected, is_fence)| !is_fence && expected == ch)
                    {
                        while open_stack.len() > pos {
                            open_stack.pop();
                            builder.exit(i + 1);
                        }
                    }
                    i += 1;
                    continue;
                }
                _ => {}
            }

            i += src[i..].chars().next().map_or(1, char::len_utf8);
        }

        while tok_idx < ordered.len() {
            let tok = &ordered[tok_idx];
            builder.leaf(tag_kind(&tok.tag), tok.range.clone(), Some(tok.tag.clone()));
            tok_idx += 1;
        }

        builder.finish(doc_len)
    }
}

fn tag_kind(tag: &HighlightTag) -> SharedString {
    match tag {
        HighlightTag::Keyword => SharedString::new_static("Keyword"),
        HighlightTag::ControlKeyword => SharedString::new_static("ControlKeyword"),
        HighlightTag::TypeName => SharedString::new_static("TypeName"),
        HighlightTag::FunctionName => SharedString::new_static("FunctionName"),
        HighlightTag::VariableName => SharedString::new_static("VariableName"),
        HighlightTag::PropertyName => SharedString::new_static("PropertyName"),
        HighlightTag::String => SharedString::new_static("String"),
        HighlightTag::Number => SharedString::new_static("Number"),
        HighlightTag::Comment => SharedString::new_static("Comment"),
        HighlightTag::Operator => SharedString::new_static("Operator"),
        HighlightTag::Punctuation => SharedString::new_static("Punctuation"),
        HighlightTag::Heading => SharedString::new_static("Heading"),
        HighlightTag::Emphasis => SharedString::new_static("Emphasis"),
        HighlightTag::Strong => SharedString::new_static("Strong"),
        HighlightTag::Link => SharedString::new_static("Link"),
        HighlightTag::Monospace => SharedString::new_static("Monospace"),
        HighlightTag::Meta => SharedString::new_static("Meta"),
        HighlightTag::Invalid => SharedString::new_static("Invalid"),
        HighlightTag::Custom(name) => name.clone(),
    }
}

/// Stack-based builder for constructing an immutable [`SyntaxTree`] from any parser
/// (e.g. a `tree-sitter` `TreeCursor` traversal or recursive-descent parser).
pub struct SyntaxTreeBuilder {
    nodes: Vec<SyntaxNode>,
    stack: Vec<NodeId>,
}

impl SyntaxTreeBuilder {
    /// Starts a new syntax tree with root node `root_kind` spanning `root_range`.
    pub fn new(root_kind: impl Into<SharedString>, root_range: Range<usize>) -> Self {
        let root = SyntaxNode {
            id: NodeId(0),
            kind: root_kind.into(),
            range: root_range,
            parent: None,
            children: Vec::new(),
            highlight: None,
        };
        Self {
            nodes: vec![root],
            stack: vec![NodeId(0)],
        }
    }

    /// Opens a composite child node starting at `start` and pushes it onto the active stack.
    pub fn enter(
        &mut self,
        kind: impl Into<SharedString>,
        start: usize,
        highlight: Option<HighlightTag>,
    ) -> NodeId {
        let parent = self.stack.last().copied();
        let id = NodeId(self.nodes.len());
        self.nodes.push(SyntaxNode {
            id,
            kind: kind.into(),
            range: start..start,
            parent,
            children: Vec::new(),
            highlight,
        });
        if let Some(pid) = parent {
            self.nodes[pid.0].children.push(id);
        }
        self.stack.push(id);
        id
    }

    /// Closes the current open composite node at byte offset `end` (never pops the root).
    pub fn exit(&mut self, end: usize) {
        if self.stack.len() > 1
            && let Some(id) = self.stack.pop()
        {
            let node = &mut self.nodes[id.0];
            node.range.end = end.max(node.range.start);
        }
    }

    /// Appends a leaf node under the currently active composite node.
    pub fn leaf(
        &mut self,
        kind: impl Into<SharedString>,
        range: Range<usize>,
        highlight: Option<HighlightTag>,
    ) -> NodeId {
        let parent = self.stack.last().copied();
        let id = NodeId(self.nodes.len());
        self.nodes.push(SyntaxNode {
            id,
            kind: kind.into(),
            range,
            parent,
            children: Vec::new(),
            highlight,
        });
        if let Some(pid) = parent {
            self.nodes[pid.0].children.push(id);
        }
        id
    }

    /// Closes any unclosed scopes at `doc_len` and returns the finalized [`SyntaxTree`].
    pub fn finish(mut self, doc_len: usize) -> SyntaxTree {
        while self.stack.len() > 1 {
            self.exit(doc_len);
        }
        if let Some(root) = self.nodes.first_mut() {
            root.range.end = doc_len.max(root.range.start);
        }
        SyntaxTree { nodes: self.nodes }
    }
}

/// [`StateField`] exposing the active [`SyntaxTree`] in [`EditorState`] (projected in
/// `O(1)` from the single parse pass so incremental and async/pushed trees never reparse).
pub struct SyntaxTreeField;

impl StateField for SyntaxTreeField {
    type Value = Arc<SyntaxTree>;

    fn create(&self, state: &EditorState) -> Arc<SyntaxTree> {
        state
            .try_field::<SyntaxSnapshotField>()
            .map(|snap| Arc::clone(&snap.tree))
            .unwrap_or_default()
    }

    fn update(&self, _value: Arc<SyntaxTree>, tr: &Transaction) -> Arc<SyntaxTree> {
        tr.new_field::<SyntaxSnapshotField>()
            .map(|snap| Arc::clone(&snap.tree))
            .unwrap_or_default()
    }
}

/// Returns the active [`SyntaxTree`] stored in `state`, if a language extension is installed.
pub fn syntax_tree(state: &EditorState) -> Option<&SyntaxTree> {
    state.try_field::<SyntaxTreeField>().map(|arc| arc.as_ref())
}
