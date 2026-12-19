//! Stateful, viewport-aware GPUI [`ViewPlugin`]s and the built-in
//! [`highlight_active_line`] extension.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use damirror_state::{EditorState, Extension, Precedence, RangeEntry, RangeSet};
use gpui::{AnyElement, Context, Hsla};

use crate::decoration::{Decoration, LineStyle};
use crate::overlay::PanelPosition;
use crate::theme::ThemeFacet;
use crate::view::{EditorView, ViewUpdate};

static NEXT_PLUGIN_SPEC_ID: AtomicU64 = AtomicU64::new(1);

/// Visible document range currently displayed in the editor viewport.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Viewport {
    /// First visible document byte offset.
    pub from: usize,
    /// Last visible document byte offset.
    pub to: usize,
    /// First visible 0-based logical line index.
    pub first_line: usize,
    /// Exclusive upper bound of visible 0-based logical line indices.
    pub last_line_excl: usize,
}

/// A stateful, GPUI-aware plugin attached to an [`EditorView`].
///
/// Unlike [`StateField`](damirror_state::StateField) (pure headless state), a
/// `ViewPlugin` knows the current [`Viewport`], receives `Context<EditorView>` to
/// spawn async GPUI tasks, and can emit view-scoped [`Decoration`]s.
pub trait ViewPlugin: 'static {
    /// Called after every dispatched transaction.
    fn update(&mut self, _update: &ViewUpdate, _viewport: Viewport, _cx: &mut Context<EditorView>) {
    }

    /// Called when scrolling or resizing changes the visible [`Viewport`].
    fn on_viewport_change(
        &mut self,
        _state: &EditorState,
        _viewport: Viewport,
        _cx: &mut Context<EditorView>,
    ) {
    }

    /// Returns view-scoped [`Decoration`]s queried during `EditorElement::prepaint`.
    fn decorations(
        &self,
        _state: &EditorState,
        _viewport: Viewport,
        _is_focused: bool,
    ) -> Option<RangeSet<Decoration>> {
        None
    }

    /// Optionally renders a stateful docked GPUI panel owned by this `ViewPlugin`
    /// (for panels that persist GPUI `Entity`s or `FocusHandle`s across frames,
    /// such as a Find & Replace bar).
    fn panel(&self) -> Option<(PanelPosition, AnyElement)> {
        None
    }
}

pub(crate) type ViewPluginFactory =
    Arc<dyn Fn(&EditorState, &mut Context<EditorView>) -> Box<dyn ViewPlugin> + Send + Sync>;

/// Opaque payload stored via `Extension::view_data` so `damirror-state` stays GPUI-free.
#[derive(Clone)]
pub(crate) struct ViewPluginSpec {
    pub id: u64,
    pub create: ViewPluginFactory,
}

/// Registers a [`ViewPlugin`] factory as an [`Extension`].
///
/// If placed inside a [`Compartment`](damirror_state::Compartment), reconfiguring
/// cleanly mounts new plugins, preserves surviving plugin instances, and drops removed ones.
pub fn view_plugin<P: ViewPlugin>(
    factory: impl Fn(&EditorState, &mut Context<EditorView>) -> P + Send + Sync + 'static,
) -> Extension {
    let spec = ViewPluginSpec {
        id: NEXT_PLUGIN_SPEC_ID.fetch_add(1, Ordering::Relaxed),
        create: Arc::new(move |state, cx| Box::new(factory(state, cx))),
    };
    Extension::view_data(spec)
}

// ---------------------------------------------------------------------------
// Built-in opt-in ViewPlugin: `highlight_active_line`
// ---------------------------------------------------------------------------

struct ActiveLinePlugin {
    custom_color: Option<Hsla>,
}

impl ViewPlugin for ActiveLinePlugin {
    fn decorations(
        &self,
        state: &EditorState,
        _viewport: Viewport,
        is_focused: bool,
    ) -> Option<RangeSet<Decoration>> {
        if !is_focused {
            return None;
        }
        let main = state.selection().main();
        if !main.is_empty() {
            return None;
        }
        let bg = self
            .custom_color
            .unwrap_or_else(|| state.facet::<ThemeFacet>().active_line);
        let line_info = state.doc().line_info_at(main.head);
        Some(RangeSet::of([RangeEntry::point(
            line_info.from,
            -100,
            Decoration::Line(LineStyle {
                background_color: Some(bg),
                ..Default::default()
            }),
        )]))
    }
}

/// Opt-in extension that highlights the active cursor line using the theme's `active_line` color.
///
/// Built purely as a [`ViewPlugin`] emitting `Decoration::Line` — zero hardcoded active-line
/// logic inside `EditorElement`.
pub fn highlight_active_line() -> Extension {
    view_plugin(|_, _| ActiveLinePlugin { custom_color: None }).with_precedence(Precedence::Lowest)
}

/// Like [`highlight_active_line`], overriding the highlight color explicitly.
pub fn highlight_active_line_color(color: Hsla) -> Extension {
    view_plugin(move |_, _| ActiveLinePlugin {
        custom_color: Some(color),
    })
    .with_precedence(Precedence::Lowest)
}
