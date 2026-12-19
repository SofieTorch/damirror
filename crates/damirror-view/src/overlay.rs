//! Docked panels ([`Panel`], [`PanelFacet`]) and anchored floating overlays
//! ([`TooltipSpec`], [`TooltipFacet`]) — mirroring CodeMirror 6's `showPanel`
//! and `showTooltip` facets.

use std::sync::Arc;

use damirror_state::{EditorState, Extension, Facet, TransactionSpec, facet_of};
use gpui::{AnyElement, App, Entity, Window};

use crate::view::EditorView;

/// Vertical dock position of a [`Panel`] inside [`EditorView`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PanelPosition {
    Top,
    #[default]
    Bottom,
}

/// A docked GPUI panel rendered above or below the editor canvas (e.g., search bar,
/// diagnostics strip, flashcard study bar).
pub trait Panel: Send + Sync + 'static {
    /// Whether to dock at the top or bottom of the editor (default `Bottom`).
    fn position(&self) -> PanelPosition {
        PanelPosition::Bottom
    }

    /// Builds the GPUI element for this panel using the current immutable `state`
    /// and a handle to `view` (for dispatching transactions from event handlers).
    fn to_element(
        &self,
        state: &EditorState,
        view: &Entity<EditorView>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement;
}

/// Facet collecting all docked [`Panel`] extensions in precedence order.
pub struct PanelFacet;

impl Facet for PanelFacet {
    type Input = Arc<dyn Panel>;
    type Output = Vec<Arc<dyn Panel>>;

    fn combine(inputs: &[&Arc<dyn Panel>]) -> Vec<Arc<dyn Panel>> {
        inputs.iter().map(|p| Arc::clone(p)).collect()
    }
}

/// Registers a docked [`Panel`] as an [`Extension`].
pub fn panel(p: impl Panel) -> Extension {
    facet_of::<PanelFacet>(Arc::new(p))
}

// ---------------------------------------------------------------------------
// Floating Tooltips (`TooltipSpec`, `TooltipFacet`)
// ---------------------------------------------------------------------------

pub type TooltipBuilder = Arc<
    dyn Fn(&EditorState, &Entity<EditorView>, &mut Window, &mut App) -> AnyElement + Send + Sync,
>;

/// Specification for a floating GPUI overlay anchored to a document byte offset
/// (e.g., autocomplete dropdown, slash-command menu, hover documentation card).
#[derive(Clone)]
pub struct TooltipSpec {
    /// Document UTF-8 byte offset where this tooltip anchors.
    pub pos: usize,
    /// When `true`, prefer placing the tooltip above the anchored line instead of below.
    pub above: bool,
    /// Builder returning the GPUI element for the floating tooltip.
    pub build: TooltipBuilder,
}

impl TooltipSpec {
    /// Creates a tooltip anchored below document byte offset `pos`.
    pub fn below(
        pos: usize,
        build: impl Fn(&EditorState, &Entity<EditorView>, &mut Window, &mut App) -> AnyElement
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            pos,
            above: false,
            build: Arc::new(build),
        }
    }

    /// Creates a tooltip anchored above document byte offset `pos`.
    pub fn above(
        pos: usize,
        build: impl Fn(&EditorState, &Entity<EditorView>, &mut Window, &mut App) -> AnyElement
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            pos,
            above: true,
            build: Arc::new(build),
        }
    }
}

/// Facet collecting active floating [`TooltipSpec`] overlays from state fields or plugins.
pub struct TooltipFacet;

impl Facet for TooltipFacet {
    type Input = TooltipSpec;
    type Output = Vec<TooltipSpec>;

    fn combine(inputs: &[&TooltipSpec]) -> Vec<TooltipSpec> {
        inputs.iter().map(|t| (*t).clone()).collect()
    }
}

/// Registers a static floating [`TooltipSpec`] as an [`Extension`].
pub fn tooltip(spec: TooltipSpec) -> Extension {
    facet_of::<TooltipFacet>(spec)
}

// ---------------------------------------------------------------------------
// Hover Tooltips (`HoverTooltipSource`, `HoverTooltipFacet`, `hover_tooltip`)
// ---------------------------------------------------------------------------

/// Callback returning an optional floating [`TooltipSpec`] when the pointer hovers
/// over UTF-8 byte offset `pos` in `state`.
pub type HoverTooltipSource = Arc<dyn Fn(&EditorState, usize) -> Option<TooltipSpec> + Send + Sync>;

/// Facet collecting pointer-hover tooltip providers (mirroring CodeMirror 6's `hoverTooltip`).
pub struct HoverTooltipFacet;

impl Facet for HoverTooltipFacet {
    type Input = HoverTooltipSource;
    type Output = Vec<HoverTooltipSource>;

    fn combine(inputs: &[&HoverTooltipSource]) -> Vec<HoverTooltipSource> {
        inputs.iter().map(|s| Arc::clone(s)).collect()
    }
}

/// Registers a pointer-hover tooltip provider as an [`Extension`].
pub fn hover_tooltip(
    source: impl Fn(&EditorState, usize) -> Option<TooltipSpec> + Send + Sync + 'static,
) -> Extension {
    facet_of::<HoverTooltipFacet>(Arc::new(source))
}

/// Effect pushing an asynchronous/external hover tooltip (e.g. from an LSP
/// `textDocument/hover` response after receiving [`EditorEvent::Hover`](crate::EditorEvent::Hover)).
#[derive(Clone)]
pub struct SetHoverTooltip(pub Option<TooltipSpec>);

/// Effect clearing any pushed asynchronous hover tooltip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClearHoverTooltip;

/// Builds a [`TransactionSpec`] displaying an asynchronous/pushed hover tooltip.
pub fn set_hover_tooltip_spec(spec: TooltipSpec) -> TransactionSpec {
    TransactionSpec::new().effect(SetHoverTooltip(Some(spec)))
}

/// Builds a [`TransactionSpec`] clearing any pushed hover tooltip.
pub fn clear_hover_tooltip_spec() -> TransactionSpec {
    TransactionSpec::new().effect(ClearHoverTooltip)
}
