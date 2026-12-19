//! Grammar-agnostic Tree-sitter configuration and capture-name mapping.

use std::collections::HashSet;
use std::sync::Arc;

use damirror_language::HighlightTag;
use tree_sitter::{Language, Query, QueryError};

/// Callback mapping a Tree-sitter query capture name (without leading `@`) to a
/// [`HighlightTag`]. Return `None` to suppress highlighting for that capture.
pub type CaptureMapper = Arc<dyn Fn(&str) -> Option<HighlightTag> + Send + Sync + 'static>;

/// Secondary Tree-sitter grammar injected into matching host AST node kinds
/// (for example, `tree-sitter-md`'s inline grammar inside `"inline"` nodes).
pub struct InlineInjection {
    pub(crate) host_node_kinds: HashSet<String>,
    pub(crate) language: Language,
    pub(crate) highlights_query: Query,
}

/// Complete Tree-sitter language configuration passed to [`crate::tree_sitter_language`]
/// or [`crate::TreeSitterSession`].
///
/// Works with any [`tree_sitter::Language`] and standard `highlights.scm` query, with
/// optional syntax-driven folding, indentation, inline language injections, and custom
/// capture-name mapping.
pub struct TreeSitterConfig {
    pub(crate) language: Language,
    pub(crate) highlights_query: Query,
    pub(crate) folds_query: Option<Query>,
    pub(crate) fold_node_kinds: HashSet<String>,
    pub(crate) indent_node_kinds: HashSet<String>,
    pub(crate) dedent_prefixes: Vec<String>,
    pub(crate) indent_triggers: Vec<char>,
    pub(crate) inline_injections: Vec<InlineInjection>,
    pub(crate) capture_mapper: CaptureMapper,
}

impl TreeSitterConfig {
    /// Creates a new configuration for `language` and its `highlights.scm` query source.
    pub fn new(language: Language, highlights_query: impl AsRef<str>) -> Result<Self, QueryError> {
        let query = Query::new(&language, highlights_query.as_ref())?;
        Ok(Self {
            language,
            highlights_query: query,
            folds_query: None,
            fold_node_kinds: HashSet::new(),
            indent_node_kinds: HashSet::new(),
            dedent_prefixes: vec!["}".into(), ")".into(), "]".into()],
            indent_triggers: vec!['{', '(', '['],
            inline_injections: Vec::new(),
            capture_mapper: Arc::new(map_capture_name),
        })
    }

    /// Attaches a Tree-sitter `folds.scm` query whose `@fold` captures mark foldable ranges.
    pub fn with_folds_query(mut self, folds_query: impl AsRef<str>) -> Result<Self, QueryError> {
        self.folds_query = Some(Query::new(&self.language, folds_query.as_ref())?);
        Ok(self)
    }

    /// Declares named AST node kinds (e.g. `"function_item"`, `"block"`, `"object"`) that
    /// should be foldable whenever they span multiple lines.
    pub fn with_fold_node_kinds(
        mut self,
        kinds: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.fold_node_kinds
            .extend(kinds.into_iter().map(Into::into));
        self
    }

    /// Declares named AST node kinds (e.g. `"block"`, `"arguments"`, `"object"`) whose
    /// interior lines should increase indentation by one tab stop.
    pub fn with_indent_node_kinds(
        mut self,
        kinds: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.indent_node_kinds
            .extend(kinds.into_iter().map(Into::into));
        self
    }

    /// Sets line-start prefixes that dedent by one tab stop (defaults to `["}", ")", "]"]`).
    pub fn with_dedent_prefixes(
        mut self,
        prefixes: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.dedent_prefixes = prefixes.into_iter().map(Into::into).collect();
        self
    }

    /// Sets trailing line characters that open a new indent level on `Enter` even before the
    /// child block exists in the AST (defaults to `['{', '(', '[']`; Python adds `':'`).
    pub fn with_indent_triggers(mut self, triggers: impl IntoIterator<Item = char>) -> Self {
        self.indent_triggers = triggers.into_iter().collect();
        self
    }

    /// Registers an inline grammar parsed over all occurrences of `host_node_kind`
    /// (for example, `tree-sitter-md`'s `INLINE_LANGUAGE` inside `"inline"` nodes).
    pub fn with_inline_injection(
        mut self,
        host_node_kind: impl Into<String>,
        inline_language: Language,
        inline_highlights_query: impl AsRef<str>,
    ) -> Result<Self, QueryError> {
        let query = Query::new(&inline_language, inline_highlights_query.as_ref())?;
        let mut host_node_kinds = HashSet::new();
        host_node_kinds.insert(host_node_kind.into());
        self.inline_injections.push(InlineInjection {
            host_node_kinds,
            language: inline_language,
            highlights_query: query,
        });
        Ok(self)
    }

    /// Overrides how Tree-sitter capture names are translated into [`HighlightTag`]s.
    pub fn with_capture_mapper(
        mut self,
        mapper: impl Fn(&str) -> Option<HighlightTag> + Send + Sync + 'static,
    ) -> Self {
        self.capture_mapper = Arc::new(mapper);
        self
    }

    /// Returns the compiled Tree-sitter [`Language`].
    pub fn language(&self) -> &Language {
        &self.language
    }

    /// Returns `true` if either a `folds.scm` query or fold node kinds were configured.
    pub fn has_folding(&self) -> bool {
        self.folds_query.is_some() || !self.fold_node_kinds.is_empty()
    }

    /// Returns `true` if syntax-driven indentation node kinds were configured.
    pub fn has_indentation(&self) -> bool {
        !self.indent_node_kinds.is_empty()
    }
}

/// Default mapping from standard Tree-sitter `highlights.scm` capture names (across official
/// grammars, Neovim, Helix, and Zed) to `damirror-language`'s [`HighlightTag`].
///
/// Internal predicate captures starting with `_` as well as `@none` and `@embedded` return
/// `None` so they do not paint over nested tokens. Unknown dotted captures fall back to
/// [`HighlightTag::custom`], which [`damirror_language::HighlightStyle::get`] resolves
/// hierarchically.
pub fn map_capture_name(capture: &str) -> Option<HighlightTag> {
    if capture.is_empty()
        || capture.starts_with('_')
        || matches!(capture, "none" | "embedded" | "spell" | "nospell")
    {
        return None;
    }

    match capture {
        // Control-flow keywords
        "keyword.control"
        | "keyword.return"
        | "keyword.conditional"
        | "keyword.repeat"
        | "keyword.exception" => Some(HighlightTag::ControlKeyword),

        // Other keywords & built-in receiver variables (`self`, `cls`, `super`)
        "keyword" | "variable.builtin" => Some(HighlightTag::Keyword),

        // Macros, attributes, labels, preprocessor directives
        "function.macro" | "attribute" | "label" | "preproc" | "tag.attribute" => {
            Some(HighlightTag::Meta)
        }

        // Functions & methods
        "function" | "function.method" | "function.builtin" | "function.call" => {
            Some(HighlightTag::FunctionName)
        }

        // Types & constructors
        "type" | "type.builtin" | "constructor" | "module" | "namespace" => {
            Some(HighlightTag::TypeName)
        }

        // Properties & JSON object keys
        "property" | "field" | "string.special.key" => Some(HighlightTag::PropertyName),

        // Escapes & operators
        "escape" | "string.escape" | "operator" => Some(HighlightTag::Operator),

        // Links & URIs
        "string.special.uri" | "string.special.url" | "markup.link" | "markup.link.url"
        | "markup.link.label" | "text.uri" | "text.reference" => Some(HighlightTag::Link),

        // Strings & characters
        "string" | "character" => Some(HighlightTag::String),

        // Numbers, booleans & constants
        "number" | "float" | "boolean" | "constant" | "constant.builtin" | "constant.numeric" => {
            Some(HighlightTag::Number)
        }

        // Comments
        "comment" | "comment.documentation" => Some(HighlightTag::Comment),

        // Punctuation
        "punctuation" | "punctuation.bracket" | "punctuation.delimiter" | "punctuation.special" => {
            Some(HighlightTag::Punctuation)
        }

        // Variables
        "variable" | "variable.parameter" | "variable.member" => Some(HighlightTag::VariableName),

        // Markup / Markdown
        "markup.heading" | "text.title" => Some(HighlightTag::Heading),
        "markup.italic" | "text.emphasis" => Some(HighlightTag::Emphasis),
        "markup.bold" | "markup.strong" | "text.strong" => Some(HighlightTag::Strong),
        "markup.raw" | "markup.raw.inline" | "markup.raw.block" | "text.literal" => {
            Some(HighlightTag::Monospace)
        }

        // Errors
        "error" | "invalid" => Some(HighlightTag::Invalid),

        // Prefix-based fallbacks for dotted sub-captures (e.g. `keyword.modifier`, `markup.heading.1`)
        other => {
            if other.starts_with("keyword.control.") {
                Some(HighlightTag::ControlKeyword)
            } else if other.starts_with("keyword.") {
                Some(HighlightTag::Keyword)
            } else if other.starts_with("function.macro.") {
                Some(HighlightTag::Meta)
            } else if other.starts_with("function.") {
                Some(HighlightTag::FunctionName)
            } else if other.starts_with("type.") {
                Some(HighlightTag::TypeName)
            } else if other.starts_with("string.escape") {
                Some(HighlightTag::Operator)
            } else if other.starts_with("string.") {
                Some(HighlightTag::String)
            } else if other.starts_with("comment.") {
                Some(HighlightTag::Comment)
            } else if other.starts_with("constant.") || other.starts_with("number.") {
                Some(HighlightTag::Number)
            } else if other.starts_with("property.") {
                Some(HighlightTag::PropertyName)
            } else if other.starts_with("punctuation.") {
                Some(HighlightTag::Punctuation)
            } else if other.starts_with("markup.heading.") || other.starts_with("text.title.") {
                Some(HighlightTag::Heading)
            } else if other.starts_with("markup.raw.") || other.starts_with("text.literal.") {
                Some(HighlightTag::Monospace)
            } else if other.starts_with("markup.link.") {
                Some(HighlightTag::Link)
            } else if other.starts_with("variable.") {
                Some(HighlightTag::VariableName)
            } else {
                Some(HighlightTag::custom(other.to_owned()))
            }
        }
    }
}
