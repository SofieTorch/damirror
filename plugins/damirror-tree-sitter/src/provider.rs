//! `damirror-language` plugin adapters (`TreeSitterProvider`, `TreeSitterFoldService`,
//! `TreeSitterIndentService`, and [`tree_sitter_language`]).

use std::ops::Range;
use std::sync::{Arc, Mutex};

use damirror_language::{
    FoldRange, FoldService, IndentContext, IndentService, ParseOutput, SyntaxProvider, SyntaxTree,
    Token, fold_service, indent_service, language,
};
use damirror_state::{ChangeSet, Extension, IntoExtension, Text};

use crate::config::TreeSitterConfig;
use crate::session::{LARGE_DOC_VIEWPORT_THRESHOLD_BYTES, TreeSitterSession};

const MAX_INDENT_SCAN_BYTES: usize = 1_024;

/// Incremental [`SyntaxProvider`] backed by a [`TreeSitterSession`].
pub struct TreeSitterProvider {
    session: Arc<Mutex<TreeSitterSession>>,
}

impl TreeSitterProvider {
    /// Creates a new incremental Tree-sitter syntax provider.
    pub fn new(config: Arc<TreeSitterConfig>) -> Self {
        Self {
            session: Arc::new(Mutex::new(TreeSitterSession::new(config))),
        }
    }

    fn from_shared_session(session: Arc<Mutex<TreeSitterSession>>) -> Self {
        Self { session }
    }

    /// Total parses run by the underlying Tree-sitter session.
    pub fn parse_count(&self) -> usize {
        self.session.lock().map(|s| s.parse_count()).unwrap_or(0)
    }

    /// Number of incremental parses that reused a previous Tree-sitter tree.
    pub fn incremental_count(&self) -> usize {
        self.session
            .lock()
            .map(|s| s.incremental_count())
            .unwrap_or(0)
    }
}

impl SyntaxProvider for TreeSitterProvider {
    fn tokenize(&self, doc: &Text) -> Vec<Token> {
        let Ok(mut session) = self.session.lock() else {
            return Vec::new();
        };
        session.parse(doc).tokens
    }

    fn parse_tree(&self, doc: &Text, _tokens: &[Token]) -> SyntaxTree {
        let Ok(mut session) = self.session.lock() else {
            return SyntaxTree::default();
        };
        if let Some(tree) = session.cached_syntax_tree(doc) {
            return tree;
        }
        session.parse(doc).tree
    }

    fn parse_incremental(
        &self,
        old_doc: &Text,
        new_doc: &Text,
        changes: &ChangeSet,
        _old_tokens: &[Token],
        _old_tree: &SyntaxTree,
    ) -> ParseOutput {
        let Ok(mut session) = self.session.lock() else {
            return ParseOutput::default();
        };
        session.parse_incremental(old_doc, new_doc, changes)
    }

    fn large_doc_viewport_threshold(&self) -> Option<usize> {
        Some(LARGE_DOC_VIEWPORT_THRESHOLD_BYTES)
    }

    fn tokenize_viewport(&self, doc: &Text, viewport: Range<usize>) -> Option<Vec<Token>> {
        let Ok(mut session) = self.session.lock() else {
            return None;
        };
        Some(session.tokenize_viewport(doc, viewport))
    }
}

/// Syntax-tree-driven [`FoldService`] backed by Tree-sitter AST nodes and/or `folds.scm`.
///
/// Queries each requested line directly from the shared [`TreeSitterSession`]'s parsed
/// Tree-sitter tree in `O(depth)` time via `TreeCursor::goto_first_child_for_byte`,
/// avoiding full-AST walks on every keystroke.
pub struct TreeSitterFoldService {
    session: Arc<Mutex<TreeSitterSession>>,
}

impl TreeSitterFoldService {
    pub fn new(config: Arc<TreeSitterConfig>) -> Self {
        Self {
            session: Arc::new(Mutex::new(TreeSitterSession::new(config))),
        }
    }

    fn from_shared_session(session: Arc<Mutex<TreeSitterSession>>) -> Self {
        Self { session }
    }
}

impl FoldService for TreeSitterFoldService {
    fn foldable_range(&self, doc: &Text, line: usize) -> Option<FoldRange> {
        let Ok(mut session) = self.session.lock() else {
            return None;
        };
        let vid = doc.version_id();
        if session.last_doc_version() != vid {
            // Never trigger a synchronous full-file Tree-sitter parse from the gutter on
            // multi-hundred-megabyte documents exceeding the viewport threshold.
            if doc.len_bytes() > LARGE_DOC_VIEWPORT_THRESHOLD_BYTES {
                return None;
            }
            let _ = session.parse(doc);
        }
        session.foldable_range_at_line(doc, line)
    }
}

/// Syntax-tree-driven [`IndentService`] consulting the active Tree-sitter [`SyntaxTree`].
pub struct TreeSitterIndentService {
    config: Arc<TreeSitterConfig>,
}

impl TreeSitterIndentService {
    pub fn new(config: Arc<TreeSitterConfig>) -> Self {
        Self { config }
    }

    fn starts_with_dedent(&self, trimmed: &str) -> bool {
        self.config.dedent_prefixes.iter().any(|prefix| {
            if let Some(rest) = trimmed.strip_prefix(prefix.as_str()) {
                // For keyword dedent prefixes (like Python `else`, `elif`, `except`),
                // require a word boundary so identifiers like `elsewhere` don't dedent.
                let is_word = prefix.chars().all(|c| c.is_alphanumeric() || c == '_');
                if is_word {
                    rest.is_empty()
                        || !rest
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_alphanumeric() || c == '_')
                } else {
                    true
                }
            } else {
                false
            }
        })
    }

    fn count_indent_ancestors(&self, tree: &SyntaxTree, probe: usize) -> usize {
        let mut depth = 0usize;
        for node in tree.ancestors(probe) {
            if self.config.indent_node_kinds.contains(node.kind.as_ref())
                && node.range.start < probe
                && node.range.end >= probe
            {
                depth += 1;
            }
        }
        depth
    }
}

impl IndentService for TreeSitterIndentService {
    fn line_indent(&self, ctx: &IndentContext<'_>) -> Option<usize> {
        let tab = ctx.tab_size;
        let line_info = ctx.doc.line_info(ctx.line_index);
        let line_probe_end = ctx.doc.floor_char_boundary(
            line_info
                .from
                .saturating_add(MAX_INDENT_SCAN_BYTES)
                .min(line_info.to),
        );
        let line_prefix = ctx.doc.slice_str(line_info.from..line_probe_end);
        let trimmed = line_prefix.trim_start();
        let is_dedent = self.starts_with_dedent(trimmed);

        // Fast path: `ctx.doc` matches `ctx.state.doc()` and is below the huge-doc threshold
        // (avoids triggering full-file lazy tree materialization on 200 MB files).
        if ctx.doc.len_bytes() <= LARGE_DOC_VIEWPORT_THRESHOLD_BYTES
            && ctx.doc.version_id() == ctx.state.doc().version_id()
            && let Some(tree) = ctx.syntax_tree()
            && !tree.is_empty()
        {
            let mut depth = self.count_indent_ancestors(tree, ctx.line_start);
            if is_dedent && depth > 0 {
                depth -= 1;
            }
            return Some(depth * tab);
        }

        // Post-Enter / large-doc path: bounded O(1) prefix & suffix inspection on preceding line.
        let prev_idx = ctx.line_index.checked_sub(1)?;
        let prev_info = ctx.doc.line_info(prev_idx);
        let prev_lead_end = ctx.doc.floor_char_boundary(
            prev_info
                .from
                .saturating_add(MAX_INDENT_SCAN_BYTES)
                .min(prev_info.to),
        );
        let prev_lead = ctx.doc.slice_str(prev_info.from..prev_lead_end);
        let base_spaces: usize = prev_lead
            .bytes()
            .take_while(|&b| b == b' ' || b == b'\t')
            .map(|b| if b == b'\t' { tab } else { 1 })
            .sum();

        let prev_tail_start = ctx.doc.floor_char_boundary(
            prev_info
                .to
                .saturating_sub(MAX_INDENT_SCAN_BYTES)
                .max(prev_info.from),
        );
        let prev_tail = ctx.doc.slice_str(prev_tail_start..prev_info.to);
        let opens = prev_tail
            .trim_end()
            .chars()
            .next_back()
            .is_some_and(|ch| self.config.indent_triggers.contains(&ch));

        let mut indent = if opens {
            base_spaces + tab
        } else {
            base_spaces
        };
        if is_dedent {
            indent = indent.saturating_sub(tab);
        }
        Some(indent)
    }
}

/// Builds a full `damirror` [`Extension`] powered by Tree-sitter:
/// - Incremental syntax highlighting & real [`SyntaxTree`] (`SyntaxField`, `SyntaxTreeField`)
/// - Syntax-aware code folding (`FoldServiceFacet`, if configured)
/// - Syntax-aware indentation (`IndentServiceFacet`, if configured)
pub fn tree_sitter_language(config: TreeSitterConfig) -> Extension {
    let config = Arc::new(config);
    let shared_session = Arc::new(Mutex::new(TreeSitterSession::new(Arc::clone(&config))));

    let mut exts: Vec<Extension> = Vec::with_capacity(3);

    exts.push(language(TreeSitterProvider::from_shared_session(
        Arc::clone(&shared_session),
    )));

    if config.has_folding() {
        exts.push(fold_service(TreeSitterFoldService::from_shared_session(
            shared_session,
        )));
    }

    if config.has_indentation() {
        exts.push(indent_service(TreeSitterIndentService::new(config)));
    }

    exts.into_extension()
}
