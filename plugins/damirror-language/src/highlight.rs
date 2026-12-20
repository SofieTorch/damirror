//! Parser-agnostic semantic syntax highlighting (`HighlightTag`, `HighlightStyle`,
//! `HighlightStyleFacet`, `SyntaxProvider`, `ParseOutput`, `SyntaxField`, `SetSyntax`,
//! [`language`], [`language_fn`], [`async_language`]).

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use damirror_state::{
    Assoc, ChangeSet, EditorState, Extension, Facet, IntoExtension, MapMode, RangeEntry, RangeSet,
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
    /// Secondary string-keyed index for `HighlightTag::Custom` so dotted fallback lookups
    /// never heap-allocate a `String` per token during viewport decoration building.
    custom_styles: HashMap<String, MarkStyle>,
}

impl HighlightStyle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with(mut self, tag: HighlightTag, style: MarkStyle) -> Self {
        if let HighlightTag::Custom(ref name) = tag {
            self.custom_styles.insert(name.to_string(), style.clone());
        }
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
    /// until a matching style is found — with zero heap allocations.
    pub fn get(&self, tag: &HighlightTag) -> Option<&MarkStyle> {
        if let HighlightTag::Custom(name) = tag {
            let mut cur: &str = name.as_ref();
            if let Some(style) = self.custom_styles.get(cur) {
                return Some(style);
            }
            if let Some(builtin) = HighlightTag::builtin_from_name(cur)
                && let Some(style) = self.styles.get(&builtin)
            {
                return Some(style);
            }
            while let Some((parent, _)) = cur.rsplit_once('.') {
                if let Some(style) = self.custom_styles.get(parent) {
                    return Some(style);
                }
                if let Some(builtin) = HighlightTag::builtin_from_name(parent)
                    && let Some(style) = self.styles.get(&builtin)
                {
                    return Some(style);
                }
                cur = parent;
            }
            None
        } else {
            self.styles.get(tag)
        }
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

    #[doc(hidden)]
    fn uses_default_delimiter_tree(&self) -> bool {
        false
    }

    #[doc(hidden)]
    fn parse_incremental_tokens_only(
        &self,
        _old_doc: &Text,
        _new_doc: &Text,
        _changes: &ChangeSet,
        _old_tokens: &[Token],
    ) -> Option<Vec<Token>> {
        None
    }

    /// Byte threshold above which `SyntaxSnapshotField` defers full-document lexing and
    /// `SyntaxHighlightPlugin` highlights strictly the visible viewport on demand.
    #[doc(hidden)]
    fn large_doc_viewport_threshold(&self) -> Option<usize> {
        None
    }

    /// Tokenizes only the visible `viewport` byte range (plus any necessary lookback context)
    /// for huge documents exceeding [`Self::large_doc_viewport_threshold`].
    #[doc(hidden)]
    fn tokenize_viewport(&self, _doc: &Text, _viewport: Range<usize>) -> Option<Vec<Token>> {
        None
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

    fn uses_default_delimiter_tree(&self) -> bool {
        true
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
            let doc = state.doc();
            if provider
                .large_doc_viewport_threshold()
                .is_some_and(|limit| doc.len_bytes() > limit)
            {
                return Arc::new(SyntaxSnapshot {
                    tokens: Arc::new(Vec::new()),
                    tree: Arc::new(SyntaxTree::lazy_from_provider(
                        doc.clone(),
                        Arc::clone(provider),
                    )),
                });
            }
            let tokens = Arc::new(provider.tokenize(doc));
            let tree = if provider.uses_default_delimiter_tree() {
                SyntaxTree::lazy_from_tokens(doc.clone(), Arc::clone(&tokens))
            } else {
                provider.parse_tree(doc, &tokens)
            };
            Arc::new(SyntaxSnapshot {
                tokens,
                tree: Arc::new(tree),
            })
        } else {
            Arc::new(SyntaxSnapshot::default())
        }
    }

    fn update(&self, value: Arc<SyntaxSnapshot>, tr: &Transaction) -> Arc<SyntaxSnapshot> {
        self.update_ref(&value, tr).unwrap_or(value)
    }

    fn update_ref(
        &self,
        value: &Arc<SyntaxSnapshot>,
        tr: &Transaction,
    ) -> Option<Arc<SyntaxSnapshot>> {
        let doc = tr.new_doc();

        // 1. Explicit async/background pushed syntax always wins on its transaction.
        let mut pushed: Option<&SetSyntax> = None;
        let mut cleared = false;
        for eff in tr.effects() {
            if let Some(s) = eff.downcast_ref::<SetSyntax>() {
                pushed = Some(s);
                cleared = false;
            } else if eff.is::<ClearSyntax>() {
                pushed = None;
                cleared = true;
            }
        }
        if let Some(SetSyntax { tokens, tree }) = pushed {
            let clamped = Arc::new(clamp_tokens(doc, tokens.clone()));
            let resolved_tree = tree
                .clone()
                .unwrap_or_else(|| SyntaxTree::lazy_from_tokens(doc.clone(), Arc::clone(&clamped)));
            return Some(Arc::new(SyntaxSnapshot {
                tokens: clamped,
                tree: Arc::new(resolved_tree),
            }));
        }
        if cleared {
            return Some(Arc::new(SyntaxSnapshot::default()));
        }

        // Fast zero-work exit on pure selection / hover / unrelated-effect transactions.
        if !tr.reconfigured() && !tr.doc_changed() {
            return None;
        }

        // 2. Synchronous provider (if active) runs incrementally on edits or freshly on reconfig.
        let provider_opt = tr.facet::<SyntaxProviderFacet>();
        if let Some(provider) = provider_opt.as_ref() {
            let over_large_threshold = provider
                .large_doc_viewport_threshold()
                .is_some_and(|limit| doc.len_bytes() > limit);
            if over_large_threshold {
                return Some(Arc::new(SyntaxSnapshot {
                    tokens: Arc::new(Vec::new()),
                    tree: Arc::new(SyntaxTree::lazy_from_provider(
                        doc.clone(),
                        Arc::clone(provider),
                    )),
                }));
            }

            let was_viewport_only = provider
                .large_doc_viewport_threshold()
                .is_some_and(|limit| tr.start_state().doc().len_bytes() > limit);

            if tr.reconfigured() || (tr.doc_changed() && was_viewport_only) {
                let tokens = Arc::new(provider.tokenize(doc));
                let tree = if provider.uses_default_delimiter_tree() {
                    SyntaxTree::lazy_from_tokens(doc.clone(), Arc::clone(&tokens))
                } else {
                    provider.parse_tree(doc, &tokens)
                };
                return Some(Arc::new(SyntaxSnapshot {
                    tokens,
                    tree: Arc::new(tree),
                }));
            }
            if tr.doc_changed() {
                if let Some(inc_tokens) = provider.parse_incremental_tokens_only(
                    tr.start_state().doc(),
                    doc,
                    tr.changes(),
                    &value.tokens,
                ) {
                    let tokens = Arc::new(inc_tokens);
                    let tree = SyntaxTree::lazy_from_tokens(doc.clone(), Arc::clone(&tokens));
                    return Some(Arc::new(SyntaxSnapshot {
                        tokens,
                        tree: Arc::new(tree),
                    }));
                }
                let out = provider.parse_incremental(
                    tr.start_state().doc(),
                    doc,
                    tr.changes(),
                    &value.tokens,
                    &value.tree,
                );
                return Some(Arc::new(SyntaxSnapshot {
                    tokens: Arc::new(out.tokens),
                    tree: Arc::new(out.tree),
                }));
            }
            return None;
        }

        // 3. No synchronous provider (`async_language()` mode): remap pushed tokens & tree
        //    ranges cleanly in `O(T + C)` across edits so highlighting stays aligned while
        //    background parsing runs.
        if tr.reconfigured() && tr.start_state().facet::<SyntaxProviderFacet>().is_some() {
            return Some(Arc::new(SyntaxSnapshot::default()));
        }
        if tr.doc_changed() && (!value.tokens.is_empty() || !value.tree.is_empty()) {
            let desc = tr.changes().desc();
            let table = desc.build_map_table();
            let mut cursor = 0usize;
            let mapped_tokens = Arc::new(
                value
                    .tokens
                    .iter()
                    .filter_map(|tok| {
                        let start = doc.floor_char_boundary(
                            table
                                .map_pos_monotonic(
                                    &mut cursor,
                                    tok.range.start,
                                    Assoc::After,
                                    MapMode::Simple,
                                )
                                .unwrap_or(0),
                        );
                        let end = doc.floor_char_boundary(
                            table
                                .map_pos_from(cursor, tok.range.end, Assoc::Before, MapMode::Simple)
                                .unwrap_or(start),
                        );
                        (start < end).then(|| Token::new(start..end, tok.tag.clone()))
                    })
                    .collect::<Vec<_>>(),
            );
            let mapped_tree = if value.tree.is_lazy() {
                SyntaxTree::lazy_from_tokens(doc.clone(), Arc::clone(&mapped_tokens))
            } else {
                value.tree.map_changes(&desc, doc)
            };
            return Some(Arc::new(SyntaxSnapshot {
                tokens: mapped_tokens,
                tree: Arc::new(mapped_tree),
            }));
        }

        None
    }
}

fn clamp_tokens(doc: &Text, tokens: Vec<Token>) -> Vec<Token> {
    let len = doc.len_bytes();
    let mut is_sorted = true;
    let mut prev_key = (0usize, 0usize);
    let mut out: Vec<Token> = tokens
        .into_iter()
        .filter_map(|mut tok| {
            let start = doc.floor_char_boundary(tok.range.start.min(len));
            let end = doc.floor_char_boundary(tok.range.end.min(len));
            if start < end {
                let key = (start, end);
                if key < prev_key {
                    is_sorted = false;
                }
                prev_key = key;
                tok.range = start..end;
                Some(tok)
            } else {
                None
            }
        })
        .collect();
    if !is_sorted {
        out.sort_unstable_by_key(|t| (t.range.start, t.range.end));
    }
    out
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

    fn update(&self, value: Arc<Vec<Token>>, tr: &Transaction) -> Arc<Vec<Token>> {
        self.update_ref(&value, tr).unwrap_or(value)
    }

    fn update_ref(&self, value: &Arc<Vec<Token>>, tr: &Transaction) -> Option<Arc<Vec<Token>>> {
        let snap = tr.new_field::<SyntaxSnapshotField>()?;
        if Arc::ptr_eq(&snap.tokens, value) {
            None
        } else {
            Some(Arc::clone(&snap.tokens))
        }
    }
}

struct ViewportTokenCache {
    doc_version_id: u64,
    provider_ptr: usize,
    from: usize,
    to: usize,
    tokens: Vec<Token>,
}

struct SyntaxHighlightPlugin {
    viewport_cache: RefCell<Option<ViewportTokenCache>>,
}

impl SyntaxHighlightPlugin {
    fn new() -> Self {
        Self {
            viewport_cache: RefCell::new(None),
        }
    }
}

fn default_highlight_style(is_dark: bool) -> &'static HighlightStyle {
    static DARK: OnceLock<HighlightStyle> = OnceLock::new();
    static LIGHT: OnceLock<HighlightStyle> = OnceLock::new();
    if is_dark {
        DARK.get_or_init(HighlightStyle::catppuccin_mocha)
    } else {
        LIGHT.get_or_init(HighlightStyle::github_light)
    }
}

fn build_highlight_decorations(
    tokens: &[Token],
    viewport: Viewport,
    has_viewport: bool,
    palette: &HighlightStyle,
) -> Option<RangeSet<Decoration>> {
    if tokens.is_empty() {
        return None;
    }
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

impl ViewPlugin for SyntaxHighlightPlugin {
    fn decorations(
        &self,
        state: &EditorState,
        viewport: Viewport,
        _is_focused: bool,
    ) -> Option<RangeSet<Decoration>> {
        let custom_palette = state.facet::<HighlightStyleFacet>();
        let palette: &HighlightStyle = match custom_palette.as_ref().as_ref() {
            Some(p) => p,
            None => default_highlight_style(state.facet::<ThemeFacet>().background.l < 0.5),
        };

        let has_viewport = viewport.to > viewport.from;
        let state_tokens = state.try_field::<SyntaxField>()?;
        if !state_tokens.is_empty() {
            return build_highlight_decorations(state_tokens, viewport, has_viewport, palette);
        }

        // Huge-document viewport-driven path: tokenize strictly the visible range on demand
        // (cached by `(doc.version_id(), provider, viewport)` so blink/hover frames cost O(1)).
        let doc = state.doc();
        let provider_facet = state.facet::<SyntaxProviderFacet>();
        let provider = provider_facet.as_ref().as_ref()?;
        let limit = provider.large_doc_viewport_threshold()?;
        if doc.len_bytes() <= limit {
            return None;
        }

        let (vp_from, vp_to) = if has_viewport {
            (
                viewport.from.min(doc.len_bytes()),
                viewport.to.min(doc.len_bytes()),
            )
        } else {
            (0, doc.floor_char_boundary(16_384.min(doc.len_bytes())))
        };
        if vp_from >= vp_to {
            return None;
        }

        let vid = doc.version_id();
        let provider_ptr = Arc::as_ptr(provider) as *const () as usize;
        let mut cache_ref = self.viewport_cache.borrow_mut();
        let hit = cache_ref.as_ref().is_some_and(|c| {
            c.doc_version_id == vid
                && c.provider_ptr == provider_ptr
                && c.from == vp_from
                && c.to == vp_to
        });
        if !hit {
            let fresh = provider.tokenize_viewport(doc, vp_from..vp_to)?;
            *cache_ref = Some(ViewportTokenCache {
                doc_version_id: vid,
                provider_ptr,
                from: vp_from,
                to: vp_to,
                tokens: fresh,
            });
        }

        let slice_vp = Viewport {
            from: vp_from,
            to: vp_to,
            ..viewport
        };
        let cached_tokens = &cache_ref.as_ref()?.tokens;
        build_highlight_decorations(cached_tokens, slice_vp, true, palette)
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
        view_plugin(|_, _| SyntaxHighlightPlugin::new()),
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
