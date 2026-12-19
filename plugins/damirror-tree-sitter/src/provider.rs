//! `damirror-language` plugin adapters (`TreeSitterProvider`, `TreeSitterFoldService`,
//! `TreeSitterIndentService`, and [`tree_sitter_language`]).

use std::sync::{Arc, Mutex};

use damirror_language::{
    FoldRange, FoldService, IndentContext, IndentService, ParseOutput, SyntaxProvider, SyntaxTree,
    Token, fold_service, indent_service, language,
};
use damirror_state::{ChangeSet, Extension, IntoExtension, Text};

use crate::config::TreeSitterConfig;
use crate::session::TreeSitterSession;

#[derive(Default)]
struct CachedFolds {
    version_id: u64,
    ranges: Arc<[FoldRange]>,
}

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
}

/// Syntax-tree-driven [`FoldService`] backed by Tree-sitter AST nodes and/or `folds.scm`.
///
/// Extracts fold ranges lazily from the shared [`TreeSitterSession`]'s already-parsed
/// Tree-sitter tree and caches them by `doc.version_id()` for `O(log F)` lookups, adding
/// zero work to keystrokes when folds are not queried.
pub struct TreeSitterFoldService {
    session: Arc<Mutex<TreeSitterSession>>,
    cache: Mutex<CachedFolds>,
}

impl TreeSitterFoldService {
    pub fn new(config: Arc<TreeSitterConfig>) -> Self {
        Self {
            session: Arc::new(Mutex::new(TreeSitterSession::new(config))),
            cache: Mutex::new(CachedFolds::default()),
        }
    }

    fn from_shared_session(session: Arc<Mutex<TreeSitterSession>>) -> Self {
        Self {
            session,
            cache: Mutex::new(CachedFolds::default()),
        }
    }

    fn folds_for_doc(&self, doc: &Text) -> Arc<[FoldRange]> {
        let vid = doc.version_id();
        if let Ok(cache) = self.cache.lock()
            && cache.version_id == vid
        {
            return Arc::clone(&cache.ranges);
        }

        let ranges: Arc<[FoldRange]> = if let Ok(mut session) = self.session.lock() {
            if session.last_doc_version() != vid {
                let _ = session.parse(doc);
            }
            session.extract_folds(doc).into()
        } else {
            Arc::from([])
        };

        if let Ok(mut cache) = self.cache.lock() {
            cache.version_id = vid;
            cache.ranges = Arc::clone(&ranges);
        }
        ranges
    }
}

impl FoldService for TreeSitterFoldService {
    fn foldable_range(&self, doc: &Text, line: usize) -> Option<FoldRange> {
        let ranges = self.folds_for_doc(doc);
        let idx = ranges.binary_search_by_key(&line, |r| r.start_line).ok()?;
        Some(ranges[idx])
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
        let line_text = ctx.line_text();
        let trimmed = line_text.trim_start();
        let is_dedent = self.starts_with_dedent(trimmed);

        // Fast path: `ctx.doc` matches `ctx.state.doc()` (e.g. `get_indentation`, re-indent).
        if ctx.doc.version_id() == ctx.state.doc().version_id()
            && let Some(tree) = ctx.syntax_tree()
            && !tree.is_empty()
        {
            let mut depth = self.count_indent_ancestors(tree, ctx.line_start);
            if is_dedent && depth > 0 {
                depth -= 1;
            }
            return Some(depth * tab);
        }

        // Post-Enter path inside `auto_indent`: compute from previous line's indent +
        // trailing indent triggers (handles `{`, `(`, `[`, and Python `:`) and dedents.
        let prev = ctx.prev_line_text()?;
        let base_spaces: usize = prev
            .bytes()
            .take_while(|&b| b == b' ' || b == b'\t')
            .map(|b| if b == b'\t' { tab } else { 1 })
            .sum();

        let prev_trimmed = prev.trim_end();
        let opens = prev_trimmed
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
