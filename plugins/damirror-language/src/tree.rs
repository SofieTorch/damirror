//! Parser-agnostic structured syntax tree (`SyntaxTree`, `SyntaxNode`, `NodeId`,
//! `SyntaxTreeBuilder`, `SyntaxTreeField`, [`syntax_tree`]) — mirroring CodeMirror 6's
//! Lezer `Tree` / `syntaxTree(state)` layer.
//!
//! External parsers (`tree-sitter`, `typst-syntax`, `syn`, etc.) can construct a
//! [`SyntaxTree`] directly via [`SyntaxTreeBuilder`] by overriding
//! [`SyntaxProvider::parse_tree`].
//! Tokenizers that only implement `tokenize` automatically receive a structured
//! delimiter-nested tree (`BraceBlock`, `ParenGroup`, `BracketGroup`, `CodeFence`)
//! via [`SyntaxTree::from_tokens_and_delimiters`].

use std::ops::Range;
use std::sync::Arc;

use damirror_state::{EditorState, StateField, Text, Transaction};
use gpui::SharedString;

use crate::highlight::{HighlightTag, SyntaxField, SyntaxProvider, Token};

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
    pub fn node_at(&self, pos: usize) -> Option<&SyntaxNode> {
        let mut cur = self.root()?;
        if !cur.contains_inclusive(pos) {
            return None;
        }
        loop {
            // Prefer strict interior match first; fall back to inclusive boundary match.
            let next_child = cur
                .children
                .iter()
                .filter_map(|&cid| self.nodes.get(cid.0))
                .find(|c| c.contains(pos))
                .or_else(|| {
                    cur.children
                        .iter()
                        .filter_map(|&cid| self.nodes.get(cid.0))
                        .find(|c| c.contains_inclusive(pos))
                });
            match next_child {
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
                    .filter(|_| n.range.start < n.range.end)
                    .map(|tag| Token::new(n.range.clone(), tag))
            })
            .collect();
        tokens.sort_by_key(|t| (t.range.start, t.range.end));
        tokens
    }

    /// Builds a structured delimiter-nested syntax tree from a document and flat [`Token`]
    /// stream, grouping `{ ... }` (`"BraceBlock"`), `( ... )` (`"ParenGroup"`),
    /// `[ ... ]` (`"BracketGroup"`), and fenced ```` ``` ... ``` ```` (`"CodeFence"`)
    /// scopes while ignoring delimiters inside `String` or `Comment` tokens.
    pub fn from_tokens_and_delimiters(doc: &Text, tokens: &[Token]) -> Self {
        let src = doc.to_string();
        let doc_len = src.len();
        let mut builder = SyntaxTreeBuilder::new("Document", 0..doc_len);

        // Build sorted non-overlapping string/comment exclusion spans so delimiters inside
        // strings or comments never distort tree nesting.
        let skip_spans: Vec<Range<usize>> = tokens
            .iter()
            .filter(|t| matches!(t.tag, HighlightTag::String | HighlightTag::Comment))
            .map(|t| t.range.clone())
            .collect();

        let in_skip_span = |byte_pos: usize| -> bool {
            skip_spans
                .iter()
                .any(|r| byte_pos >= r.start && byte_pos < r.end)
        };

        // Track open structural scopes: (expected_closer_byte, is_fence).
        let mut open_stack: Vec<(u8, bool)> = Vec::new();
        let mut tok_idx = 0usize;
        let bytes = src.as_bytes();
        let mut i = 0usize;

        while i < doc_len {
            // Flush any leaf tokens that end at or before `i`.
            while tok_idx < tokens.len() && tokens[tok_idx].range.start < i {
                let tok = &tokens[tok_idx];
                builder.leaf(tag_kind(tok.tag), tok.range.clone(), Some(tok.tag));
                tok_idx += 1;
            }

            // Detect fenced code blocks at start of line (` ``` `).
            let at_line_start = i == 0 || bytes[i - 1] == b'\n';
            if at_line_start {
                let mut ws = i;
                while ws < doc_len && (bytes[ws] == b' ' || bytes[ws] == b'\t') {
                    ws += 1;
                }
                if src[ws..].starts_with("```") && !in_skip_span(ws) {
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

            if !in_skip_span(i) {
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
            }

            i += src[i..].chars().next().map_or(1, char::len_utf8);
        }

        while tok_idx < tokens.len() {
            let tok = &tokens[tok_idx];
            builder.leaf(tag_kind(tok.tag), tok.range.clone(), Some(tok.tag));
            tok_idx += 1;
        }

        builder.finish(doc_len)
    }
}

fn tag_kind(tag: HighlightTag) -> &'static str {
    match tag {
        HighlightTag::Keyword => "Keyword",
        HighlightTag::ControlKeyword => "ControlKeyword",
        HighlightTag::TypeName => "TypeName",
        HighlightTag::FunctionName => "FunctionName",
        HighlightTag::VariableName => "VariableName",
        HighlightTag::PropertyName => "PropertyName",
        HighlightTag::String => "String",
        HighlightTag::Number => "Number",
        HighlightTag::Comment => "Comment",
        HighlightTag::Operator => "Operator",
        HighlightTag::Punctuation => "Punctuation",
        HighlightTag::Heading => "Heading",
        HighlightTag::Emphasis => "Emphasis",
        HighlightTag::Strong => "Strong",
        HighlightTag::Link => "Link",
        HighlightTag::Monospace => "Monospace",
        HighlightTag::Meta => "Meta",
        HighlightTag::Invalid => "Invalid",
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

/// [`StateField`] storing the active [`SyntaxTree`] in [`EditorState`] (updated automatically
/// alongside [`SyntaxField`] whenever the document or language compartment changes).
pub struct SyntaxTreeField {
    pub(crate) provider: Arc<dyn SyntaxProvider>,
}

impl StateField for SyntaxTreeField {
    type Value = Arc<SyntaxTree>;

    fn create(&self, state: &EditorState) -> Arc<SyntaxTree> {
        let tokens = state
            .try_field::<SyntaxField>()
            .map(|t| t.as_slice())
            .unwrap_or(&[]);
        Arc::new(self.provider.parse_tree(state.doc(), tokens))
    }

    fn update(&self, value: Arc<SyntaxTree>, tr: &Transaction) -> Arc<SyntaxTree> {
        if tr.doc_changed() || tr.reconfigured() {
            let tokens = tr
                .new_field::<SyntaxField>()
                .map(|t| t.as_slice())
                .unwrap_or(&[]);
            Arc::new(self.provider.parse_tree(tr.new_doc(), tokens))
        } else {
            value
        }
    }
}

/// Returns the active [`SyntaxTree`] stored in `state`, if a language extension is installed
/// (CodeMirror 6 `syntaxTree(state)` counterpart).
pub fn syntax_tree(state: &EditorState) -> Option<&SyntaxTree> {
    state.try_field::<SyntaxTreeField>().map(|arc| arc.as_ref())
}
