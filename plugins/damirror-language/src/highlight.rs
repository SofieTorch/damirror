//! Parser-agnostic semantic syntax highlighting (`HighlightTag`, `HighlightStyle`,
//! `HighlightStyleFacet`, `SyntaxProvider`, `SyntaxField`, [`language`]).

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use damirror_state::{
    EditorState, Extension, Facet, IntoExtension, RangeEntry, RangeSet, StateField, StateFieldExt,
    Text, Transaction, facet_of,
};
use damirror_view::{Decoration, MarkStyle, ThemeFacet, ViewPlugin, Viewport, view_plugin};
use gpui::{FontWeight, rgb, rgba};

/// Semantic syntax token categories mapped to visual styles by [`HighlightStyle`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
}

/// A highlighted span emitted by a [`SyntaxProvider`].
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

/// Maps semantic [`HighlightTag`]s to [`MarkStyle`]s.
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

    pub fn get(&self, tag: HighlightTag) -> Option<&MarkStyle> {
        self.styles.get(&tag)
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

/// Pluggable parser/tokenizer interface — implement this to connect any language grammar
/// (`tree-sitter`, `typst-syntax`, or a custom lexer) to `damirror-language`.
pub trait SyntaxProvider: Send + Sync + 'static {
    fn tokenize(&self, doc: &Text) -> Vec<Token>;

    /// Builds a structured [`SyntaxTree`](crate::tree::SyntaxTree) for `doc`.
    ///
    /// Defaults to constructing a delimiter-nested tree (`BraceBlock`, `ParenGroup`,
    /// `BracketGroup`, `CodeFence`) from `tokens`; override this when connecting a full
    /// parser such as `tree-sitter` or `typst-syntax`.
    fn parse_tree(&self, doc: &Text, tokens: &[Token]) -> crate::tree::SyntaxTree {
        crate::tree::SyntaxTree::from_tokens_and_delimiters(doc, tokens)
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

/// [`StateField`] storing the latest parsed [`Token`] list in [`EditorState`].
pub struct SyntaxField {
    provider: Arc<dyn SyntaxProvider>,
}

impl StateField for SyntaxField {
    type Value = Arc<Vec<Token>>;

    fn create(&self, state: &EditorState) -> Arc<Vec<Token>> {
        Arc::new(self.provider.tokenize(state.doc()))
    }

    fn update(&self, value: Arc<Vec<Token>>, tr: &Transaction) -> Arc<Vec<Token>> {
        if tr.doc_changed() || tr.reconfigured() {
            Arc::new(self.provider.tokenize(tr.new_doc()))
        } else {
            value
        }
    }
}

struct SyntaxHighlightPlugin;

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
        let palette = state
            .facet::<HighlightStyleFacet>()
            .as_ref()
            .as_ref()
            .cloned()
            .unwrap_or_else(|| {
                if state.facet::<ThemeFacet>().background.l < 0.5 {
                    HighlightStyle::catppuccin_mocha()
                } else {
                    HighlightStyle::github_light()
                }
            });

        let has_viewport = viewport.to > viewport.from;
        let mut entries = Vec::new();
        for tok in tokens.iter() {
            if tok.range.start >= tok.range.end {
                continue;
            }
            if has_viewport && (tok.range.end < viewport.from || tok.range.start > viewport.to) {
                continue;
            }
            if let Some(style) = palette.get(tok.tag) {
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

/// Attaches a [`SyntaxProvider`] to an editor, populating [`SyntaxField`] and
/// [`SyntaxTreeField`](crate::tree::SyntaxTreeField) and rendering viewport-sliced syntax
/// decorations with automatic Dark/Light [`HighlightStyle`] selection.
pub fn language(provider: impl SyntaxProvider) -> Extension {
    let provider: Arc<dyn SyntaxProvider> = Arc::new(provider);
    (
        StateFieldExt::new(SyntaxField {
            provider: Arc::clone(&provider),
        }),
        StateFieldExt::new(crate::tree::SyntaxTreeField { provider }).depends_on::<SyntaxField>(),
        view_plugin(|_, _| SyntaxHighlightPlugin),
    )
        .into_extension()
}

/// Convenience wrapper for closure-based [`SyntaxProvider`]s.
pub fn language_fn(f: impl Fn(&Text) -> Vec<Token> + Send + Sync + 'static) -> Extension {
    language(FnSyntaxProvider(f))
}
