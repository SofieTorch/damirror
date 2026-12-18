//! General editor pointer and file-drop event hooks (`PointerHandlersFacet`,
//! `DropHandlersFacet`, [`pointer_handler`], [`on_editor_mouse_down`],
//! [`on_editor_mouse_move`], [`on_editor_mouse_up`], [`on_editor_drop`]) —
//! mirroring CodeMirror 6's `EditorView.domEventHandlers`.
//!
//! Handlers run in `(Precedence, registration_order)` order. Returning `true`
//! consumes the event and prevents lower-precedence handlers and default editor
//! selection behavior from running; returning `false` falls through.

use std::path::PathBuf;
use std::sync::Arc;

use damirror_state::{Extension, Facet, facet_of};
use gpui::{Context, Modifiers, MouseButton, Pixels, Point, Window};

use crate::view::EditorView;

/// Kind of pointer event dispatched through [`PointerHandlersFacet`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PointerEventKind {
    MouseDown,
    MouseUp,
    MouseMove,
}

/// Hit-tested pointer event delivered to plugin [`PointerHandlerFn`] callbacks.
#[derive(Clone, Debug)]
pub struct EditorPointerEvent {
    pub kind: PointerEventKind,
    /// Hit-tested UTF-8 document byte offset when the pointer is over text content
    /// (outside gutters and interactive widgets/tooltips).
    pub pos: Option<usize>,
    /// Window pixel coordinates of the pointer.
    pub position: Point<Pixels>,
    /// Active keyboard modifiers (`Cmd`/`Ctrl`/`Alt`/`Shift`).
    pub modifiers: Modifiers,
    /// Mouse button associated with the event (`Some(...)` for down/up, or the held
    /// button during drag moves).
    pub button: Option<MouseButton>,
    /// Click count for `MouseDown` (`1` single, `2` double, `3` triple; `0` otherwise).
    pub click_count: usize,
}

/// Callback invoked for editor pointer events. Return `true` to consume the event.
pub type PointerHandlerFn = Arc<
    dyn Fn(&EditorPointerEvent, &mut EditorView, &mut Window, &mut Context<EditorView>) -> bool
        + Send
        + Sync,
>;

/// Facet collecting plugin pointer event handlers in `(Precedence, order)` order.
pub struct PointerHandlersFacet;

impl Facet for PointerHandlersFacet {
    type Input = PointerHandlerFn;
    type Output = Vec<PointerHandlerFn>;

    fn combine(inputs: &[&PointerHandlerFn]) -> Vec<PointerHandlerFn> {
        inputs.iter().map(|h| Arc::clone(h)).collect()
    }
}

/// Registers a general pointer event handler receiving `MouseDown`, `MouseUp`, and `MouseMove`.
pub fn pointer_handler(
    handler: impl Fn(
        &EditorPointerEvent,
        &mut EditorView,
        &mut Window,
        &mut Context<EditorView>,
    ) -> bool
    + Send
    + Sync
    + 'static,
) -> Extension {
    facet_of::<PointerHandlersFacet>(Arc::new(handler))
}

/// Registers a handler invoked only on [`PointerEventKind::MouseDown`] (left, right, or middle).
pub fn on_editor_mouse_down(
    handler: impl Fn(
        &EditorPointerEvent,
        &mut EditorView,
        &mut Window,
        &mut Context<EditorView>,
    ) -> bool
    + Send
    + Sync
    + 'static,
) -> Extension {
    pointer_handler(move |ev, view, window, cx| {
        if ev.kind == PointerEventKind::MouseDown {
            handler(ev, view, window, cx)
        } else {
            false
        }
    })
}

/// Registers a handler invoked only on [`PointerEventKind::MouseMove`].
pub fn on_editor_mouse_move(
    handler: impl Fn(
        &EditorPointerEvent,
        &mut EditorView,
        &mut Window,
        &mut Context<EditorView>,
    ) -> bool
    + Send
    + Sync
    + 'static,
) -> Extension {
    pointer_handler(move |ev, view, window, cx| {
        if ev.kind == PointerEventKind::MouseMove {
            handler(ev, view, window, cx)
        } else {
            false
        }
    })
}

/// Registers a handler invoked only on [`PointerEventKind::MouseUp`].
pub fn on_editor_mouse_up(
    handler: impl Fn(
        &EditorPointerEvent,
        &mut EditorView,
        &mut Window,
        &mut Context<EditorView>,
    ) -> bool
    + Send
    + Sync
    + 'static,
) -> Extension {
    pointer_handler(move |ev, view, window, cx| {
        if ev.kind == PointerEventKind::MouseUp {
            handler(ev, view, window, cx)
        } else {
            false
        }
    })
}

/// External file-drop event hit-tested against the editor document.
#[derive(Clone, Debug)]
pub struct EditorDropEvent {
    /// Dropped filesystem paths.
    pub paths: Vec<PathBuf>,
    /// Hit-tested UTF-8 document byte offset at the drop point, if available.
    pub pos: Option<usize>,
    /// Window pixel coordinates of the pointer at drop time.
    pub position: Point<Pixels>,
}

/// Callback invoked when external files are dropped onto the editor. Return `true` to consume.
pub type DropHandlerFn = Arc<
    dyn Fn(&EditorDropEvent, &mut EditorView, &mut Window, &mut Context<EditorView>) -> bool
        + Send
        + Sync,
>;

/// Facet collecting plugin external-drop handlers in `(Precedence, order)` order.
pub struct DropHandlersFacet;

impl Facet for DropHandlersFacet {
    type Input = DropHandlerFn;
    type Output = Vec<DropHandlerFn>;

    fn combine(inputs: &[&DropHandlerFn]) -> Vec<DropHandlerFn> {
        inputs.iter().map(|h| Arc::clone(h)).collect()
    }
}

/// Registers a handler invoked when external files are dropped onto the editor surface.
pub fn on_editor_drop(
    handler: impl Fn(&EditorDropEvent, &mut EditorView, &mut Window, &mut Context<EditorView>) -> bool
    + Send
    + Sync
    + 'static,
) -> Extension {
    facet_of::<DropHandlersFacet>(Arc::new(handler))
}
