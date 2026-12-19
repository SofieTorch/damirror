//! Parser-agnostic semantic syntax highlighting (`HighlightTag`, `HighlightStyle`,
//! `HighlightStyleFacet`, `SyntaxProvider`, `ParseOutput`, `SyntaxField`, `SetSyntax`,
//! [`language`], [`language_fn`], [`async_language`]).

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use damirror_state::{
    Assoc, ChangeSet, EditorState, Extension, Facet, IntoExtension, RangeEntry, RangeSet,
    StateField, StateFieldExt, Text, Transaction, TransactionSpec, facet_of,
};
use damirror_view::{Decoration, MarkStyle, ThemeFacet, ViewPlugin, Viewport, view_plugin};
use gpui::{FontWeight, SharedString, rgb, rgba};

use crate::tree::{SyntaxTree, SyntaxTreeField};

/// Semantic syntax token categories mapped to visual styles by [`HighlightStyle`].
///
/// Built-in variants cover common language constructs, while [`HighlightTag::Custom`]
/// lets plugins define arbitrary domain or Tree-sitter capture names (such as
/// `"function.macro"` or `"rust.lifetime"`) with automatic hierarchical dotted fallback
/// in [`HighlightStyle::get`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum HighlightTag {
    Keyword,
    ControlKeyword,
    TypeName,
    FunctionName,
    VariableName,
    PropertyName,
    String,
    Number,
    Comment,
    Operator,
    Punctuation,
    Heading,
    Emphasis,
    Strong,
    Link,
    Monospace,
    Meta,
    Invalid,
    /// Custom plugin-defined highlight tag (e.g. `"keyword.storage"`, `"diff.added"`).
    Custom(SharedString),
}

impl HighlightTag {
    /// Creates a custom highlight tag from any string or static capture name.
    pub fn custom(name: impl Into<SharedString>) -> Self {
        Self::Custom(name.into())
    }

    /// Canonical name for this tag (used for dotted fallback resolution).
    pub fn as_str(&self) -> &str {
        match self {
            Self::Keyword => "keyword",
            Self::ControlKeyword => "keyword.control",
            Self::TypeName => "type",
            Self::FunctionName => "function",
            Self::VariableName => "variable",
            Self::PropertyName => "property",
            Self::String => "string",
            Self::Number => "number",
            Self::Comment => "comment",
            Self::Operator => "operator",
            Self::Punctuation => "punctuation",
            Self::Heading => "heading",
            Self::Emphasis => "emphasis",
            Self::Strong => "strong",
            Self::Link => "link",
            Self::Monospace => "monospace",
            Self::Meta => "meta",
            Self::Invalid => "invalid",
            Self::Custom(name) => name.as_ref(),
        }
    }

    /// Maps a canonical tag name back to a built-in [`HighlightTag`], if one exists.
    fn builtin_from_name(name: &str) -> Option<Self> {
        Some(match name {
            "keyword" => Self::Keyword,
            "keyword.control" => Self::ControlKeyword,
            "type" => Self::TypeName,
            "function" => Self::FunctionName,
            "variable" => Self::VariableName,
            "property" => Self::PropertyName,
            "string" => Self::String,
            "number" => Self::Number,
            "comment" => Self::Comment,
            "operator" => Self::Operator,
            "punctuation" => Self::Punctuation,
            "heading" => Self::Heading,
            "emphasis" => Self::Emphasis,
            "strong" => Self::Strong,
            "link" => Self::Link,
            "monospace" => Self::Monospace,
            "meta" => Self::Meta,
            "invalid" => Self::Invalid,
            _ => return None,
        })
    }
}

/// A highlighted span emitted by a [`SyntaxProvider`] or pushed via [`SetSyntax`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub range: Range<usize>,
    pub tag: HighlightTag,
}

impl Token {
    pub fn new(range: Range<usize>, tag: HighlightTag) -> Self {
        Self { range, tag }
    }
}

/// Maps semantic [`HighlightTag`]s (including custom dotted tags) to [`MarkStyle`]s.
#[derive(Clone, Debug, Default)]
pub struct HighlightStyle {
    styles: HashMap<HighlightTag, MarkStyle>,
}

impl HighlightStyle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with(mut self, tag: HighlightTag, style: MarkStyle) -> Self {
        self.styles.insert(tag, style);
        self
    }

    /// Registers a style for a custom tag name (shorthand for `.with(HighlightTag::custom(name), style)`).
    pub fn with_custom(self, name: impl Into<SharedString>, style: MarkStyle) -> Self {
        self.with(HighlightTag::custom(name), style)
    }

    /// Resolves the [`MarkStyle`] for `tag`.
    ///
    /// For [`HighlightTag::Custom`] tags containing dots (e.g. `"function.method.async"`),
    /// falls back progressively (`"function.method"` → `"function"` → built-in `FunctionName`)
    /// until a matching style is found.
    pub fn get(&self, tag: &HighlightTag) -> Option<&MarkStyle> {
        if let Some(style) = self.styles.get(tag) {
            return Some(style);
        }
        if let HighlightTag::Custom(name) = tag {
            let mut cur: &str = name.as_ref();
            if let Some(builtin) = HighlightTag::builtin_from_name(cur)
                && let Some(style) = self.styles.get(&builtin)
            {
                return Some(style);
            }
            while let Some((parent, _)) = cur.rsplit_once('.') {
                if let Some(style) = self
                    .styles
                    .get(&HighlightTag::Custom(parent.to_owned().into()))
                {
                    return Some(style);
                }
                if let Some(builtin) = HighlightTag::builtin_from_name(parent)
                    && let Some(style) = self.styles.get(&builtin)
                {
                    return Some(style);
                }
                cur = parent;
            }
        }
        None
    }

    /// Catppuccin Mocha–inspired dark syntax palette.
    pub fn catppuccin_mocha() -> Self {
        use HighlightTag::*;
        Self::new()
            .with(
                Keyword,
                MarkStyle::color(rgb(0xcba6f7).into()).with_weight(FontWeight::SEMIBOLD),
            )
            .with(
                ControlKeyword,
                MarkStyle::color(rgb(0xf38ba8).into()).with_weight(FontWeight::SEMIBOLD),
            )
            .with(TypeName, MarkStyle::color(rgb(0xf9e2af).into()))
            .with(FunctionName, MarkStyle::color(rgb(0x89b4fa).into()))
            .with(VariableName, MarkStyle::color(rgb(0xcdd6f4).into()))
            .with(PropertyName, MarkStyle::color(rgb(0x94e2d5).into()))
            .with(String, MarkStyle::color(rgb(0xa6e3a1).into()))
            .with(Number, MarkStyle::color(rgb(0xfab387).into()))
            .with(
                Comment,
                MarkStyle::color(rgb(0x6c7086).into()).with_italic(),
            )
            .with(Operator, MarkStyle::color(rgb(0x89dceb).into()))
            .with(Punctuation, MarkStyle::color(rgb(0x9399b2).into()))
            .with(
                Heading,
                MarkStyle::color(rgb(0x89b4fa).into()).with_weight(FontWeight::BOLD),
            )
            .with(Emphasis, MarkStyle::default().with_italic())
            .with(Strong, MarkStyle::default().with_weight(FontWeight::BOLD))
            .with(Link, MarkStyle::color(rgb(0x74c7ec).into()))
            .with(
                Monospace,
                MarkStyle::color(rgb(0xf9e2af).into()).with_background(rgba(0x45475a66).into()),
            )
            .with(Meta, MarkStyle::color(rgb(0xf5c2e7).into()))
            .with(
                Invalid,
                MarkStyle::color(rgb(0xf38ba8).into()).with_background(rgba(0xf38ba833).into()),
            )
    }

    /// GitHub Light–inspired syntax palette.
    pub fn github_light() -> Self {
        use HighlightTag::*;
        Self::new()
            .with(
                Keyword,
                MarkStyle::color(rgb(0xcf222e).into()).with_weight(FontWeight::SEMIBOLD),
            )
            .with(
                ControlKeyword,
                MarkStyle::color(rgb(0x8250df).into()).with_weight(FontWeight::SEMIBOLD),
            )
            .with(TypeName, MarkStyle::color(rgb(0x953800).into()))
            .with(FunctionName, MarkStyle::color(rgb(0x8250df).into()))
            .with(VariableName, MarkStyle::color(rgb(0x24292f).into()))
            .with(PropertyName, MarkStyle::color(rgb(0x0550ae).into()))
            .with(String, MarkStyle::color(rgb(0x0a3069).into()))
            .with(Number, MarkStyle::color(rgb(0x0550ae).into()))
            .with(
                Comment,
                MarkStyle::color(rgb(0x6e7781).into()).with_italic(),
            )
            .with(Operator, MarkStyle::color(rgb(0xcf222e).into()))
            .with(Punctuation, MarkStyle::color(rgb(0x57606a).into()))
            .with(
                Heading,
                MarkStyle::color(rgb(0x0969da).into()).with_weight(FontWeight::BOLD),
            )
            .with(Emphasis, MarkStyle::default().with_italic())
            .with(Strong, MarkStyle::default().with_weight(FontWeight::BOLD))
            .with(Link, MarkStyle::color(rgb(0x0969da).into()))
            .with(
                Monospace,
                MarkStyle::color(rgb(0x953800).into()).with_background(rgba(0xafb8c133).into()),
            )
            .with(Meta, MarkStyle::color(rgb(0x8250df).into()))
            .with(
                Invalid,
                MarkStyle::color(rgb(0xcf222e).into()).with_background(rgba(0xcf222e22).into()),
            )
    }
}

/// Facet selecting the active [`HighlightStyle`] (highest-precedence wins; when unset,
/// [`language`] automatically picks dark vs light from [`ThemeFacet`]).
pub struct HighlightStyleFacet;

impl Facet for HighlightStyleFacet {
    type Input = HighlightStyle;
    type Output = Option<HighlightStyle>;

    fn combine(inputs: &[&HighlightStyle]) -> Option<HighlightStyle> {
        inputs.first().map(|s| (*s).clone())
    }
}

/// Registers an explicit [`HighlightStyle`] override (wrap in a `Compartment` to swap live).
pub fn highlight_style(style: HighlightStyle) -> Extension {
    facet_of::<HighlightStyleFacet>(style)
}

/// Combined tokens and syntax tree returned by [`SyntaxProvider::parse_incremental`].
#[derive(Clone, Debug, Default)]
pub struct ParseOutput {
    pub tokens: Vec<Token>,
    pub tree: SyntaxTree,
}

/// Pluggable parser/tokenizer interface — implement this to connect any language grammar
/// (`tree-sitter`, `typst-syntax`, or a custom lexer) to `damirror-language`.
///
/// For incremental parsing (e.g. `tree-sitter::Parser::parse` with an old tree), override
/// [`Self::parse_incremental`]. For completely off-UI-thread background parsing, use
/// [`async_language`] and push results with [`set_syntax_spec`].
pub trait SyntaxProvider: Send + Sync + 'static {
    fn tokenize(&self, doc: &Text) -> Vec<Token>;

    /// Builds a structured [`SyntaxTree`] for `doc`.
    ///
    /// Defaults to constructing a linear-time delimiter-nested tree (`BraceBlock`,
    /// `ParenGroup`, `BracketGroup`, `CodeFence`) from `tokens`.
    fn parse_tree(&self, doc: &Text, tokens: &[Token]) -> SyntaxTree {
        SyntaxTree::from_tokens_and_delimiters(doc, tokens)
    }

    /// Incremental parse hook invoked on document edits with the previous document,
    /// new document, exact [`ChangeSet`], previous tokens, and previous [`SyntaxTree`].
    ///
    /// Defaults to calling [`Self::tokenize`] followed by [`Self::parse_tree`].
    fn parse_incremental(
        &self,
        _old_doc: &Text,
        new_doc: &Text,
        _changes: &ChangeSet,
        _old_tokens: &[Token],
        _old_tree: &SyntaxTree,
    ) -> ParseOutput {
        let tokens = self.tokenize(new_doc);
        let tree = self.parse_tree(new_doc, &tokens);
        ParseOutput { tokens, tree }
    }
}

struct FnSyntaxProvider<F>(F);

impl<F> SyntaxProvider for FnSyntaxProvider<F>
where
    F: Fn(&Text) -> Vec<Token> + Send + Sync + 'static,
{
    fn tokenize(&self, doc: &Text) -> Vec<Token> {
        (self.0)(doc)
    }
}

/// Facet holding the active synchronous [`SyntaxProvider`] (first highest-precedence wins).
///
/// Stored as a facet so swapping languages in a `Compartment` updates immediately via
/// [`Transaction::facet`].
pub struct SyntaxProviderFacet;

impl Facet for SyntaxProviderFacet {
    type Input = Arc<dyn SyntaxProvider>;
    type Output = Option<Arc<dyn SyntaxProvider>>;

    fn combine(inputs: &[&Arc<dyn SyntaxProvider>]) -> Option<Arc<dyn SyntaxProvider>> {
        inputs.first().map(|p| Arc::clone(p))
    }
}

// ---------------------------------------------------------------------------
// Async / Background Syntax Effects (`SetSyntax`, `ClearSyntax`)
// ---------------------------------------------------------------------------

/// Effect pushing syntax tokens (and optionally a pre-built [`SyntaxTree`]) computed
/// asynchronously off the UI thread (e.g. from a background `tree-sitter` worker or LSP
/// semantic-tokens response).
#[derive(Clone, Debug)]
pub struct SetSyntax {
    pub tokens: Vec<Token>,
    pub tree: Option<SyntaxTree>,
}

/// Effect clearing pushed syntax tokens and syntax tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClearSyntax;

/// Builds a [`TransactionSpec`] pushing background-parsed tokens and an optional syntax tree.
pub fn set_syntax_spec(
    tokens: impl IntoIterator<Item = Token>,
    tree: Option<SyntaxTree>,
) -> TransactionSpec {
    TransactionSpec::new().effect(SetSyntax {
        tokens: tokens.into_iter().collect(),
        tree,
    })
}

// ---------------------------------------------------------------------------
// Unified Internal Parse State + Public `SyntaxField` Projection
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub(crate) struct SyntaxSnapshot {
    pub tokens: Arc<Vec<Token>>,
    pub tree: Arc<SyntaxTree>,
}

pub(crate) struct SyntaxSnapshotField;

impl StateField for SyntaxSnapshotField {
    type Value = Arc<SyntaxSnapshot>;

    fn create(&self, state: &EditorState) -> Arc<SyntaxSnapshot> {
        if let Some(provider) = state.facet::<SyntaxProviderFacet>().as_ref() {
            let tokens = provider.tokenize(state.doc());
            let tree = provider.parse_tree(state.doc(), &tokens);
            Arc::new(SyntaxSnapshot {
                tokens: Arc::new(tokens),
                tree: Arc::new(tree),
            })
        } else {
            Arc::new(SyntaxSnapshot::default())
        }
    }

    fn update(&self, value: Arc<SyntaxSnapshot>, tr: &Transaction) -> Arc<SyntaxSnapshot> {
        let doc = tr.new_doc();

        // 1. Explicit async/background pushed syntax always wins on its transaction.
        let mut pushed: Option<SetSyntax> = None;
        let mut cleared = false;
        for eff in tr.effects() {
            if let Some(s) = eff.downcast_ref::<SetSyntax>() {
                pushed = Some(s.clone());
                cleared = false;
            } else if eff.is::<ClearSyntax>() {
                pushed = None;
                cleared = true;
            }
        }
        if let Some(SetSyntax { tokens, tree }) = pushed {
            let clamped = clamp_tokens(doc, tokens);
            let resolved_tree =
                tree.unwrap_or_else(|| SyntaxTree::from_tokens_and_delimiters(doc, &clamped));
            return Arc::new(SyntaxSnapshot {
                tokens: Arc::new(clamped),
                tree: Arc::new(resolved_tree),
            });
        }
        if cleared {
            return Arc::new(SyntaxSnapshot::default());
        }

        // 2. Synchronous provider (if active) runs incrementally on edits or freshly on reconfig.
        let provider_opt = tr.facet::<SyntaxProviderFacet>();
        if let Some(provider) = provider_opt.as_ref() {
            if tr.reconfigured() {
                let tokens = provider.tokenize(doc);
                let tree = provider.parse_tree(doc, &tokens);
                return Arc::new(SyntaxSnapshot {
                    tokens: Arc::new(tokens),
                    tree: Arc::new(tree),
                });
            }
            if tr.doc_changed() {
                let out = provider.parse_incremental(
                    tr.start_state().doc(),
                    doc,
                    tr.changes(),
                    &value.tokens,
                    &value.tree,
                );
                return Arc::new(SyntaxSnapshot {
                    tokens: Arc::new(out.tokens),
                    tree: Arc::new(out.tree),
                });
            }
            return value;
        }

        // 3. No synchronous provider (`async_language()` mode): remap pushed tokens & tree
        //    ranges cleanly across edits so highlighting stays aligned while background parsing runs.
        if tr.reconfigured() && tr.start_state().facet::<SyntaxProviderFacet>().is_some() {
            return Arc::new(SyntaxSnapshot::default());
        }
        if tr.doc_changed() && (!value.tokens.is_empty() || !value.tree.is_empty()) {
            let desc = tr.changes().desc();
            let mapped_tokens: Vec<Token> = value
                .tokens
                .iter()
                .filter_map(|tok| {
                    let start =
                        doc.floor_char_boundary(desc.map_pos(tok.range.start, Assoc::After));
                    let end = doc.floor_char_boundary(desc.map_pos(tok.range.end, Assoc::Before));
                    (start < end).then(|| Token::new(start..end, tok.tag.clone()))
                })
                .collect();
            let mapped_tree = value.tree.map_changes(&desc, doc);
            return Arc::new(SyntaxSnapshot {
                tokens: Arc::new(mapped_tokens),
                tree: Arc::new(mapped_tree),
            });
        }

        value
    }
}

fn clamp_tokens(doc: &Text, tokens: Vec<Token>) -> Vec<Token> {
    let len = doc.len_bytes();
    tokens
        .into_iter()
        .filter_map(|mut tok| {
            let start = doc.floor_char_boundary(tok.range.start.min(len));
            let end = doc.floor_char_boundary(tok.range.end.min(len));
            if start < end {
                tok.range = start..end;
                Some(tok)
            } else {
                None
            }
        })
        .collect()
}

/// [`StateField`] storing the latest parsed [`Token`] list in [`EditorState`].
pub struct SyntaxField;

impl StateField for SyntaxField {
    type Value = Arc<Vec<Token>>;

    fn create(&self, state: &EditorState) -> Arc<Vec<Token>> {
        state
            .try_field::<SyntaxSnapshotField>()
            .map(|snap| Arc::clone(&snap.tokens))
            .unwrap_or_default()
    }

    fn update(&self, _value: Arc<Vec<Token>>, tr: &Transaction) -> Arc<Vec<Token>> {
        tr.new_field::<SyntaxSnapshotField>()
            .map(|snap| Arc::clone(&snap.tokens))
            .unwrap_or_default()
    }
}

struct SyntaxHighlightPlugin;

fn default_highlight_style(is_dark: bool) -> &'static HighlightStyle {
    static DARK: OnceLock<HighlightStyle> = OnceLock::new();
    static LIGHT: OnceLock<HighlightStyle> = OnceLock::new();
    if is_dark {
        DARK.get_or_init(HighlightStyle::catppuccin_mocha)
    } else {
        LIGHT.get_or_init(HighlightStyle::github_light)
    }
}

impl ViewPlugin for SyntaxHighlightPlugin {
    fn decorations(
        &self,
        state: &EditorState,
        viewport: Viewport,
        _is_focused: bool,
    ) -> Option<RangeSet<Decoration>> {
        let tokens = state.try_field::<SyntaxField>()?;
        if tokens.is_empty() {
            return None;
        }
        let custom_palette = state.facet::<HighlightStyleFacet>();
        let palette: &HighlightStyle = match custom_palette.as_ref().as_ref() {
            Some(p) => p,
            None => default_highlight_style(state.facet::<ThemeFacet>().background.l < 0.5),
        };

        let has_viewport = viewport.to > viewport.from;
        let start_idx = if has_viewport {
            tokens.partition_point(|t| t.range.end < viewport.from)
        } else {
            0
        };

        let mut entries = Vec::new();
        for tok in &tokens[start_idx..] {
            if has_viewport && tok.range.start > viewport.to {
                break;
            }
            if tok.range.start >= tok.range.end {
                continue;
            }
            if has_viewport && tok.range.end < viewport.from {
                continue;
            }
            if let Some(style) = palette.get(&tok.tag) {
                entries.push(RangeEntry::new(
                    tok.range.start,
                    tok.range.end,
                    Decoration::Mark(style.clone()),
                ));
            }
        }
        Some(RangeSet::of(entries))
    }
}

/// Registers syntax state fields and the highlighting view plugin without a synchronous
/// parser — use this when parsing happens asynchronously off the UI thread and results
/// are pushed via [`set_syntax_spec`] / [`SetSyntax`].
///
/// While background parsing is in flight, existing token and tree ranges are automatically
/// remapped across user edits so highlighting stays aligned.
pub fn async_language() -> Extension {
    (
        StateFieldExt::new(SyntaxSnapshotField),
        StateFieldExt::new(SyntaxField).depends_on::<SyntaxSnapshotField>(),
        StateFieldExt::new(SyntaxTreeField).depends_on::<SyntaxSnapshotField>(),
        view_plugin(|_, _| SyntaxHighlightPlugin),
    )
        .into_extension()
}

/// Attaches a synchronous (or incremental) [`SyntaxProvider`] to an editor, populating
/// [`SyntaxField`] and [`SyntaxTreeField`] and rendering viewport-sliced syntax
/// decorations with automatic Dark/Light [`HighlightStyle`] selection.
pub fn language(provider: impl SyntaxProvider) -> Extension {
    let provider: Arc<dyn SyntaxProvider> = Arc::new(provider);
    (facet_of::<SyntaxProviderFacet>(provider), async_language()).into_extension()
}

/// Convenience wrapper for closure-based [`SyntaxProvider`]s.
pub fn language_fn(f: impl Fn(&Text) -> Vec<Token> + Send + Sync + 'static) -> Extension {
    language(FnSyntaxProvider(f))
}
