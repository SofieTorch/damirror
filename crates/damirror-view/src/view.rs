//! GPUI [`EditorView`] entity (CodeMirror 6 `EditorView` counterpart),
//! declarative [`Editor`] styled wrapper, [`ViewUpdate`], and [`EditorEvent`].

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use damirror_state::{
    ChangeError, EditorSelection, EditorState, Extension, Facet, SelectionRange, Transaction,
    TransactionSpec, UserEvent, facet_of,
};
use gpui::{
    App, Context, CursorStyle, Entity, EventEmitter, ExternalPaths, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, RenderOnce, ScrollDelta,
    ScrollEvent, StyleRefinement, Styled, Subscription, Task, Window, div, px,
};

use crate::cursor::{self, TripleClickBehavior, TripleClickBehaviorFacet};
use crate::decoration::{Decoration, DecorationsFacet};
use crate::element::EditorElement;
use crate::events::{
    DropHandlersFacet, EditorDropEvent, EditorPointerEvent, PointerEventKind, PointerHandlersFacet,
};
use crate::gutter::GutterFacet;
use crate::keymap::KeymapFacet;
use crate::layout::{HeightMap, LayoutSnapshot};
use crate::overlay::{
    ClearHoverTooltip, HoverTooltipFacet, Panel, PanelFacet, PanelPosition, SetHoverTooltip,
    TooltipSpec,
};
use crate::plugin::{ViewPlugin, ViewPluginSpec, Viewport};
use crate::theme::{LineWrapping, ScrollPastEndFacet, ThemeFacet};
use damirror_state::RangeSet;

// ---------------------------------------------------------------------------
// ViewUpdate, UpdateListenerFacet, EditorEvent
// ---------------------------------------------------------------------------

/// Immutable summary of a dispatched state transition on [`EditorView`].
#[derive(Clone)]
pub struct ViewUpdate {
    pub start_state: EditorState,
    pub state: EditorState,
    pub transaction: Transaction,
}

impl ViewUpdate {
    #[inline]
    pub fn doc_changed(&self) -> bool {
        self.transaction.doc_changed()
    }

    #[inline]
    pub fn selection_changed(&self) -> bool {
        self.transaction.selection_changed()
    }

    #[inline]
    pub fn reconfigured(&self) -> bool {
        self.transaction.reconfigured()
    }
}

pub type UpdateListenerFn = Arc<dyn Fn(&ViewUpdate) + Send + Sync>;

/// CodeMirror-style listener facet invoked after every dispatched [`ViewUpdate`].
pub struct UpdateListenerFacet;

impl Facet for UpdateListenerFacet {
    type Input = UpdateListenerFn;
    type Output = Vec<UpdateListenerFn>;

    fn combine(inputs: &[&UpdateListenerFn]) -> Vec<UpdateListenerFn> {
        inputs.iter().map(|f| Arc::clone(f)).collect()
    }
}

/// Registers an update listener callback as a standard [`Extension`].
pub fn update_listener(f: impl Fn(&ViewUpdate) + Send + Sync + 'static) -> Extension {
    facet_of::<UpdateListenerFacet>(Arc::new(f))
}

pub type ClickAddsSelectionFn = Arc<dyn Fn(&Modifiers) -> bool + Send + Sync>;

/// Facet deciding whether a mouse click adds an additional selection cursor
/// (mirroring CodeMirror 6's `EditorView.clickAddsSelectionRange`).
pub struct ClickAddsSelectionFacet;

impl Facet for ClickAddsSelectionFacet {
    type Input = ClickAddsSelectionFn;
    type Output = Vec<ClickAddsSelectionFn>;

    fn combine(inputs: &[&ClickAddsSelectionFn]) -> Vec<ClickAddsSelectionFn> {
        inputs.iter().map(|f| Arc::clone(f)).collect()
    }
}

/// Opt-in extension enabling `Alt+Click` to add multiple cursors.
pub fn click_adds_selection() -> Extension {
    click_adds_selection_when(|mods| mods.alt && !mods.control && !mods.platform)
}

/// Opt-in extension enabling multi-cursor clicking whenever `predicate(&modifiers)` returns `true`.
pub fn click_adds_selection_when(
    predicate: impl Fn(&Modifiers) -> bool + Send + Sync + 'static,
) -> Extension {
    facet_of::<ClickAddsSelectionFacet>(Arc::new(predicate))
}

/// Facet enabling `Alt+Drag` rectangular / column box multi-cursor selection
/// (mirroring CodeMirror 6's `rectangularSelection`).
pub struct RectangularSelectionFacet;

impl Facet for RectangularSelectionFacet {
    type Input = bool;
    type Output = bool;

    fn combine(inputs: &[&bool]) -> bool {
        inputs.first().copied().copied().unwrap_or(false)
    }
}

/// Opt-in extension enabling `Alt+Drag` rectangular / column selection across lines.
pub fn rectangular_selection() -> Extension {
    facet_of::<RectangularSelectionFacet>(true)
}

/// GPUI event emitted by [`EditorView`] for `cx.subscribe(...)` consumers.
#[derive(Clone)]
pub enum EditorEvent {
    Update(Arc<ViewUpdate>),
    /// Emitted when the hovered UTF-8 document byte offset changes (`None` when leaving text).
    /// Useful for triggering asynchronous hover lookups (e.g. LSP `textDocument/hover`)
    /// and pushing the result back via [`set_hover_tooltip_spec`](crate::set_hover_tooltip_spec).
    Hover(Option<usize>),
    Focus,
    Blur,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DragGranularity {
    Char,
    Word,
    VisualLine,
    LogicalLine,
    Rectangular { anchor_pos: Point<Pixels> },
}

#[derive(Clone, Debug)]
pub(crate) struct DragState {
    pub granularity: DragGranularity,
    pub anchor_range: Range<usize>,
}

// ---------------------------------------------------------------------------
// EditorView — Long-lived GPUI Entity mirroring CodeMirror 6's EditorView
// ---------------------------------------------------------------------------

/// Stateful GPUI editor view owning the current [`EditorState`], virtualized
/// scroll/height state, cached [`LayoutSnapshot`], IME marked text, and focus.
pub struct EditorView {
    pub(crate) state: EditorState,
    pub(crate) doc_version: u64,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) scroll_y: f64,
    pub(crate) height_map: HeightMap,
    pub(crate) layout_snapshot: Option<Arc<LayoutSnapshot>>,
    /// UTF-8 byte range of active IME composition (marked text), if any.
    pub(crate) marked_range: Option<Range<usize>>,
    pub(crate) drag_state: Option<DragState>,
    pub(crate) is_focused: bool,
    pub(crate) caret_visible: bool,
    pub(crate) blink_epoch: u64,
    _blink_task: Option<Task<()>>,
    pub(crate) pending_scroll_into_view: bool,
    pub(crate) hover_pos: Option<usize>,
    pub(crate) pushed_hover_tooltip: Option<TooltipSpec>,
    pub(crate) pending_chord: Vec<gpui::Keystroke>,
    pub(crate) viewport: Viewport,
    plugins: Vec<(u64, Box<dyn ViewPlugin>)>,
    _subscriptions: Vec<Subscription>,
}

impl EditorView {
    /// Creates a new `EditorView` initialized with `state`.
    pub fn new(state: EditorState, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let theme = state.facet::<ThemeFacet>();
        let height_map = HeightMap::new(state.doc().len_lines(), theme.line_height);
        let focus_handle = cx.focus_handle();

        let plugins: Vec<(u64, Box<dyn ViewPlugin>)> = state
            .view_data::<ViewPluginSpec>()
            .map(|spec| (spec.id, (spec.create)(&state, cx)))
            .collect();

        let on_focus = cx.on_focus(&focus_handle, window, |this, _window, cx| {
            this.is_focused = true;
            this.reset_blink(cx);
            cx.emit(EditorEvent::Focus);
            cx.notify();
        });
        let on_blur = cx.on_blur(&focus_handle, window, |this, _window, cx| {
            this.is_focused = false;
            this.blink_epoch = this.blink_epoch.wrapping_add(1);
            this._blink_task = None;
            this.caret_visible = false;
            this.drag_state = None;
            this.marked_range = None;
            this.pending_chord.clear();
            this.pushed_hover_tooltip = None;
            if this.hover_pos.take().is_some() {
                cx.emit(EditorEvent::Hover(None));
            }
            cx.emit(EditorEvent::Blur);
            cx.notify();
        });

        Self {
            state,
            doc_version: 0,
            focus_handle,
            scroll_y: 0.0,
            height_map,
            layout_snapshot: None,
            marked_range: None,
            drag_state: None,
            is_focused: false,
            caret_visible: true,
            blink_epoch: 0,
            _blink_task: None,
            pending_scroll_into_view: false,
            hover_pos: None,
            pushed_hover_tooltip: None,
            pending_chord: Vec::new(),
            viewport: Viewport::default(),
            plugins,
            _subscriptions: vec![on_focus, on_blur],
        }
    }

    /// Reconciles live [`ViewPlugin`] instances against `state`, preserving surviving plugins.
    /// Returns the set of plugin IDs that were newly created during this call.
    fn reconcile_plugins(
        &mut self,
        state: &EditorState,
        cx: &mut Context<Self>,
    ) -> std::collections::HashSet<u64> {
        let mut existing: std::collections::HashMap<u64, Box<dyn ViewPlugin>> =
            self.plugins.drain(..).collect();
        let specs: Vec<ViewPluginSpec> = state.view_data::<ViewPluginSpec>().cloned().collect();
        let mut next = Vec::with_capacity(specs.len());
        let mut newly_created = std::collections::HashSet::new();
        for spec in specs {
            let instance = match existing.remove(&spec.id) {
                Some(prev) => prev,
                None => {
                    newly_created.insert(spec.id);
                    (spec.create)(state, cx)
                }
            };
            next.push((spec.id, instance));
        }
        self.plugins = next;
        newly_created
    }

    /// Collects view-scoped decorations from all active [`ViewPlugin`]s.
    pub fn plugin_decorations(&self, is_focused: bool) -> Vec<RangeSet<Decoration>> {
        self.plugin_decorations_in_viewport(self.viewport, is_focused)
    }

    pub(crate) fn plugin_decorations_in_viewport(
        &self,
        viewport: Viewport,
        is_focused: bool,
    ) -> Vec<RangeSet<Decoration>> {
        self.plugins
            .iter()
            .filter_map(|(_, plugin)| plugin.decorations(&self.state, viewport, is_focused))
            .collect()
    }

    /// Adjusts a horizontal cursor movement from `prev_pos` to `target_pos` so it skips
    /// cleanly across [`AtomicRanges`](damirror_state::AtomicRanges), state-level
    /// [`DecorationsFacet`] replacements, and active [`ViewPlugin`] replacements.
    pub fn skip_atomic_ranges(
        &self,
        prev_pos: usize,
        target_pos: usize,
        moving_left: bool,
    ) -> usize {
        let plugin_decos = self.plugin_decorations(true);
        crate::display_map::skip_atomic_ranges_with(
            &self.state,
            &plugin_decos,
            prev_pos,
            target_pos,
            moving_left,
        )
    }

    /// Combines state-level [`DecorationsFacet`] sets (highest precedence first) with
    /// view-scoped [`ViewPlugin`] decorations so reverse-order merging lets higher-precedence
    /// state decorations override lower-precedence plugins (such as `highlight_active_line`).
    pub(crate) fn collect_all_decorations(&self, is_focused: bool) -> Vec<RangeSet<Decoration>> {
        self.collect_all_decorations_in_viewport(self.viewport, is_focused)
    }

    pub(crate) fn collect_all_decorations_in_viewport(
        &self,
        viewport: Viewport,
        is_focused: bool,
    ) -> Vec<RangeSet<Decoration>> {
        let state_decorations = self.state.facet::<DecorationsFacet>();
        let plugin_decorations = self.plugin_decorations_in_viewport(viewport, is_focused);
        let mut all = Vec::with_capacity(state_decorations.len() + plugin_decorations.len());
        all.extend(state_decorations.iter().cloned());
        all.extend(plugin_decorations);
        all
    }

    /// Returns the buffered prefix keystrokes of an in-progress key chord (empty when idle).
    #[inline]
    pub fn pending_chord(&self) -> &[gpui::Keystroke] {
        &self.pending_chord
    }

    /// Cancels any in-progress key chord.
    #[inline]
    pub fn clear_pending_chord(&mut self) {
        self.pending_chord.clear();
    }

    /// Returns the currently active pushed/asynchronous hover tooltip, if any.
    #[inline]
    pub fn pushed_hover_tooltip(&self) -> Option<&TooltipSpec> {
        self.pushed_hover_tooltip.as_ref()
    }

    /// Sets or clears a pushed/asynchronous hover tooltip directly on this view.
    pub fn set_hover_tooltip(&mut self, tooltip: Option<TooltipSpec>, cx: &mut Context<Self>) {
        self.pushed_hover_tooltip = tooltip;
        cx.notify();
    }

    /// Updates the cached [`Viewport`] and returns `true` if it changed.
    pub(crate) fn set_viewport(&mut self, viewport: Viewport) -> bool {
        if self.viewport == viewport {
            return false;
        }
        self.viewport = viewport;
        true
    }

    /// Notifies active [`ViewPlugin`]s that the viewport changed (called outside `prepaint`).
    pub(crate) fn notify_viewport_plugins(&mut self, viewport: Viewport, cx: &mut Context<Self>) {
        if self.plugins.is_empty() {
            return;
        }
        let state = self.state.clone();
        let mut plugins = std::mem::take(&mut self.plugins);
        for (_, plugin) in &mut plugins {
            plugin.on_viewport_change(&state, viewport, cx);
        }
        self.plugins = plugins;
    }

    /// Returns the current immutable [`EditorState`].
    #[inline]
    pub fn state(&self) -> &EditorState {
        &self.state
    }

    /// Returns the most recently prepared [`LayoutSnapshot`] if it matches the current
    /// document version (preventing stale offsets after edits or `set_state`).
    #[inline]
    pub fn layout_snapshot(&self) -> Option<&LayoutSnapshot> {
        self.layout_snapshot
            .as_deref()
            .filter(|s| s.doc_version == self.doc_version)
    }

    #[inline]
    fn current_snapshot(&self) -> Option<Arc<LayoutSnapshot>> {
        self.layout_snapshot
            .as_ref()
            .filter(|s| s.doc_version == self.doc_version)
            .cloned()
    }

    /// Returns the document byte offset currently hovered by the pointer, if any.
    #[inline]
    pub fn hover_pos(&self) -> Option<usize> {
        self.hover_pos
    }

    /// Sets (or clears) the hovered document byte offset for [`HoverTooltipFacet`] providers.
    pub fn set_hover_pos(&mut self, pos: Option<usize>, cx: &mut Context<Self>) {
        let clamped = pos.map(|p| self.state.doc().floor_char_boundary(p));
        if self.hover_pos != clamped {
            self.hover_pos = clamped;
            cx.notify();
        }
    }

    /// Computes a [`TransactionSpec`] moving every cursor vertically by `row_steps` visual rows.
    pub fn move_vertically(
        &self,
        down: bool,
        row_steps: usize,
        extend: bool,
        window: &mut Window,
    ) -> TransactionSpec {
        let decorations = self.collect_all_decorations(self.focus_handle.is_focused(window));
        cursor::move_vertically_spec_with_decorations(
            &self.state,
            self.layout_snapshot(),
            &decorations,
            down,
            row_steps,
            extend,
            window,
        )
    }

    /// Computes a [`TransactionSpec`] moving every cursor to the start or end of its visual row.
    pub fn move_to_visual_line_boundary(
        &self,
        to_end: bool,
        extend: bool,
        window: &mut Window,
    ) -> TransactionSpec {
        let decorations = self.collect_all_decorations(self.focus_handle.is_focused(window));
        cursor::move_to_visual_line_boundary_spec_with_decorations(
            &self.state,
            self.layout_snapshot(),
            &decorations,
            to_end,
            extend,
            window,
        )
    }

    /// Number of visual rows corresponding to one viewport page.
    pub fn page_row_steps(&self) -> usize {
        cursor::page_row_steps(&self.state, self.layout_snapshot())
    }

    /// Returns the editor's [`FocusHandle`].
    #[inline]
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus_handle
    }

    /// Focuses this editor view in `window`.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }

    /// Replaces the entire [`EditorState`] directly (resetting scroll, snapshot, hover, drag, chord, and marked text).
    pub fn set_state(&mut self, state: EditorState, cx: &mut Context<Self>) {
        let theme = state.facet::<ThemeFacet>();
        self.height_map
            .reset(state.doc().len_lines(), theme.line_height);
        self.state = state;
        self.doc_version = self.doc_version.wrapping_add(1);
        self.layout_snapshot = None;
        self.marked_range = None;
        self.drag_state = None;
        self.pending_chord.clear();
        self.pushed_hover_tooltip = None;
        if self.hover_pos.take().is_some() {
            cx.emit(EditorEvent::Hover(None));
        }
        self.scroll_y = 0.0;
        self.viewport = Viewport::default();
        let st = self.state.clone();
        let _ = self.reconcile_plugins(&st, cx);
        self.reset_blink(cx);
        cx.notify();
    }

    /// Evaluates and applies a [`TransactionSpec`], notifying update listeners,
    /// GPUI subscribers, height tracking, blink timer, and re-rendering.
    pub fn dispatch(
        &mut self,
        spec: TransactionSpec,
        cx: &mut Context<Self>,
    ) -> Result<Transaction, ChangeError> {
        let start_state = self.state.clone();
        let tr = start_state.update(spec)?;
        let next_state = tr.state().clone();

        if tr.doc_changed() && self.hover_pos.take().is_some() {
            cx.emit(EditorEvent::Hover(None));
        }

        if tr.reconfigured() {
            let old_theme = start_state.facet::<ThemeFacet>();
            let new_theme = next_state.facet::<ThemeFacet>();
            let old_wrap = *start_state.facet::<LineWrapping>();
            let new_wrap = *next_state.facet::<LineWrapping>();
            let layout_changed = old_theme.line_height != new_theme.line_height
                || old_theme.font_size != new_theme.font_size
                || old_theme.font_family != new_theme.font_family
                || old_theme.padding_x != new_theme.padding_x
                || old_wrap != new_wrap;
            if layout_changed {
                self.height_map
                    .reset(next_state.doc().len_lines(), new_theme.line_height);
            } else if tr.doc_changed() {
                self.height_map.apply_changes(
                    start_state.doc(),
                    next_state.doc(),
                    tr.changes(),
                    new_theme.line_height,
                );
            }
            self.doc_version = self.doc_version.wrapping_add(1);
        } else if tr.doc_changed() {
            let theme = next_state.facet::<ThemeFacet>();
            self.height_map.apply_changes(
                start_state.doc(),
                next_state.doc(),
                tr.changes(),
                theme.line_height,
            );
            self.doc_version = self.doc_version.wrapping_add(1);
        }

        // Remap active IME `marked_range` across document edits so concurrent programmatic
        // updates never leave stale or mid-UTF-8 composition bounds.
        if tr.doc_changed()
            && let Some(mr) = self.marked_range.take()
        {
            let desc = tr.changes().desc();
            let doc = next_state.doc();
            let len = doc.len_bytes();
            let s = doc.floor_char_boundary(
                desc.map_pos(mr.start, damirror_state::Assoc::After)
                    .min(len),
            );
            let e = doc
                .floor_char_boundary(desc.map_pos(mr.end, damirror_state::Assoc::Before).min(len));
            if s < e {
                self.marked_range = Some(s..e);
            }
        }

        if tr.scroll_into_view() {
            self.pending_scroll_into_view = true;
        }

        self.state = next_state.clone();
        let newly_created_plugins = if tr.reconfigured() {
            self.reconcile_plugins(&next_state, cx)
        } else {
            std::collections::HashSet::new()
        };
        self.reset_blink(cx);

        let update = Arc::new(ViewUpdate {
            start_state,
            state: next_state.clone(),
            transaction: tr.clone(),
        });

        let vp = self.viewport;
        let mut plugins = std::mem::take(&mut self.plugins);
        for (id, plugin) in &mut plugins {
            if !newly_created_plugins.contains(id) {
                plugin.update(&update, vp, cx);
            }
        }
        self.plugins = plugins;

        for listener in next_state.facet::<UpdateListenerFacet>().iter() {
            listener(&update);
        }

        let prev_hover_was_some = self.pushed_hover_tooltip.is_some();
        let mut hover_effect_seen = false;
        for eff in tr.effects() {
            if let Some(SetHoverTooltip(spec)) = eff.downcast_ref::<SetHoverTooltip>() {
                self.pushed_hover_tooltip = spec.clone();
                hover_effect_seen = true;
            } else if eff.is::<ClearHoverTooltip>() {
                self.pushed_hover_tooltip = None;
                hover_effect_seen = true;
            }
        }
        if !hover_effect_seen && tr.doc_changed() && prev_hover_was_some {
            self.pushed_hover_tooltip = None;
        }

        cx.emit(EditorEvent::Update(update));
        cx.notify();
        Ok(tr)
    }

    /// Returns the current vertical scroll offset in pixels.
    #[inline]
    pub fn scroll_y(&self) -> Pixels {
        px(self.scroll_y as f32)
    }

    /// Returns the exact full-precision vertical scroll offset in `f64` pixels.
    #[inline]
    pub fn scroll_y_f64(&self) -> f64 {
        self.scroll_y
    }

    /// Updates `scroll_y` so the active cursor is visible inside `viewport_height`
    /// and returns the resulting scroll offset.
    pub fn scroll_y_for_viewport(&mut self, viewport_height: Pixels) -> Pixels {
        self.ensure_cursor_visible(viewport_height);
        px(self.scroll_y as f32)
    }

    pub(crate) fn extra_scroll_padding_f64(&self, viewport_h: f64) -> f64 {
        if *self.state.facet::<ScrollPastEndFacet>() {
            let theme = self.state.facet::<ThemeFacet>();
            let lh = f64::from(f32::from(theme.line_height)).max(1.0);
            let py = f64::from(f32::from(theme.padding_y)).max(0.0);
            (viewport_h - lh - py * 2.0).max(0.0)
        } else {
            0.0
        }
    }

    /// Scrolls vertically by `delta_y` pixels (positive scrolls down), clamped to content bounds.
    pub fn scroll_by(&mut self, delta_y: Pixels, cx: &mut Context<Self>) {
        self.scroll_by_f64(f64::from(f32::from(delta_y)), cx);
    }

    /// Scrolls vertically by `delta_y` (`f64` pixels, positive scrolls down) with full precision
    /// even at 10,000,000+ lines.
    pub fn scroll_by_f64(&mut self, delta_y: f64, cx: &mut Context<Self>) {
        if !delta_y.is_finite() {
            return;
        }
        let viewport_h = self
            .layout_snapshot
            .as_ref()
            .map(|s| f64::from(f32::from(s.viewport_height)))
            .unwrap_or(0.0);
        let theme = self.state.facet::<ThemeFacet>();
        let py = f64::from(f32::from(theme.padding_y)).max(0.0);
        let content_h = self.height_map.total_height_f64()
            + py * 2.0
            + self.extra_scroll_padding_f64(viewport_h);
        let max_scroll = (content_h - viewport_h).max(0.0);
        let next = (self.scroll_y + delta_y).clamp(0.0, max_scroll);
        if (next - self.scroll_y).abs() > 0.01 {
            self.scroll_y = next;
            cx.notify();
        }
    }

    /// Ensures the main cursor visual row is visible inside the viewport (`f64` precision).
    pub(crate) fn ensure_cursor_visible(&mut self, viewport_height: Pixels) {
        let vh = f64::from(f32::from(viewport_height));
        if !vh.is_finite() || vh <= 0.0 {
            return;
        }
        let theme = self.state.facet::<ThemeFacet>();
        let py = f64::from(f32::from(theme.padding_y)).max(0.0);
        let main = self.state.selection().main();
        let doc = self.state.doc();

        let (row_top_doc, row_h) = if let Some(snap) = &self.layout_snapshot
            && snap.doc_version == self.doc_version
            && let Some(vr_idx) = snap.visual_row_for_cursor(main.head, main.affinity, doc)
            && let Some(vr) = snap.visual_rows.get(vr_idx)
        {
            // Convert screen Y back into document-relative `f64` Y.
            let doc_y = f64::from(f32::from(vr.y_top - snap.content_origin.y)) + snap.scroll_y_f64;
            (doc_y, f64::from(f32::from(vr.height)).max(1.0))
        } else {
            let line_idx = doc.line_of_byte(main.head);
            (
                self.height_map.y_of_line_f64(line_idx),
                self.height_map.line_height_f64(line_idx),
            )
        };

        let row_bottom_doc = row_top_doc + row_h;
        let visible_top = self.scroll_y;
        let visible_bottom = self.scroll_y + (vh - py * 2.0).max(row_h);

        if row_top_doc < visible_top {
            self.scroll_y = row_top_doc.max(0.0);
        } else if row_bottom_doc > visible_bottom {
            let max_scroll =
                (self.height_map.total_height_f64() + py * 2.0 + self.extra_scroll_padding_f64(vh)
                    - vh)
                    .max(0.0);
            self.scroll_y = (row_bottom_doc - (vh - py * 2.0)).clamp(0.0, max_scroll);
        }
    }

    pub(crate) fn reset_blink(&mut self, cx: &mut Context<Self>) {
        self.caret_visible = true;
        self.blink_epoch = self.blink_epoch.wrapping_add(1);
        if !self.is_focused {
            self._blink_task = None;
            return;
        }
        let epoch = self.blink_epoch;

        // Storing the `Task` cancels any previous timer immediately on replacement/blur/drop,
        // preventing timer accumulation during rapid typing.
        self._blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let keep_going = this
                    .update(cx, |view, cx| {
                        if view.blink_epoch != epoch || !view.is_focused {
                            return false;
                        }
                        view.caret_visible = !view.caret_visible;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    // -----------------------------------------------------------------------
    // Mouse & Keyboard Event Handlers
    // -----------------------------------------------------------------------

    fn dispatch_pointer_event(
        &mut self,
        event: &EditorPointerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let handlers = self.state.facet::<PointerHandlersFacet>();
        for handler in handlers.iter() {
            if handler(event, self, window, cx) {
                return true;
            }
        }
        false
    }

    fn pointer_doc_pos(&self, snapshot: &LayoutSnapshot, position: Point<Pixels>) -> Option<usize> {
        if snapshot.bounds.contains(&position)
            && !snapshot.is_point_in_interactive_region(position)
            && snapshot.gutter_hit_at(position).is_none()
        {
            Some(
                snapshot
                    .hit_test_point(position, self.state.doc())
                    .doc_offset,
            )
        } else {
            None
        }
    }

    fn on_external_drop(
        &mut self,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handlers = self.state.facet::<DropHandlersFacet>();
        if handlers.is_empty() {
            return;
        }
        let position = window.mouse_position();
        let pos = self
            .current_snapshot()
            .and_then(|snap| self.pointer_doc_pos(&snap, position));
        let drop_ev = EditorDropEvent {
            paths: paths.paths().to_vec(),
            pos,
            position,
        };
        for handler in handlers.iter() {
            if handler(&drop_ev, self, window, cx) {
                cx.stop_propagation();
                return;
            }
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(snapshot) = self.current_snapshot() else {
            window.focus(&self.focus_handle, cx);
            self.marked_range = None;
            self.pending_chord.clear();
            return;
        };
        // Never steal focus or hijack clicks that land inside an interactive block widget or floating tooltip.
        if snapshot.is_point_in_interactive_region(event.position) {
            return;
        }
        window.focus(&self.focus_handle, cx);
        self.marked_range = None;
        self.pending_chord.clear();
        if self.pushed_hover_tooltip.take().is_some() {
            cx.notify();
        }
        // Dispatch left-clicks on pluggable gutter columns (e.g., fold/unfold chevron, breakpoints).
        if event.button == MouseButton::Left
            && let Some(ghit) = snapshot.gutter_hit_at(event.position)
        {
            let gutters = self.state.facet::<GutterFacet>();
            if let Some(g) = gutters.get(ghit.gutter_index).cloned()
                && g.on_click(ghit.line_info, self, window, cx)
            {
                self.drag_state = None;
                return;
            }
        }

        // Dispatch general plugin pointer handlers (`PointerHandlersFacet`) before default selection.
        if !self.state.facet::<PointerHandlersFacet>().is_empty() {
            let ptr_ev = EditorPointerEvent {
                kind: PointerEventKind::MouseDown,
                pos: self.pointer_doc_pos(&snapshot, event.position),
                position: event.position,
                modifiers: event.modifiers,
                button: Some(event.button),
                click_count: event.click_count,
            };
            if self.dispatch_pointer_event(&ptr_ev, window, cx) {
                self.drag_state = None;
                cx.stop_propagation();
                return;
            }
        }

        // Default caret / drag selection only runs for primary (left) button clicks.
        if event.button != MouseButton::Left {
            return;
        }

        let hit = snapshot.hit_test_point(event.position, self.state.doc());
        let offset = hit.doc_offset;
        let affinity = hit.affinity;

        let rect_drag = *self.state.facet::<RectangularSelectionFacet>()
            && event.modifiers.alt
            && !event.modifiers.control
            && !event.modifiers.platform;

        // Multi-cursor opt-in via `ClickAddsSelectionFacet` (e.g., `Alt+Click`).
        let adds_cursor = self
            .state
            .facet::<ClickAddsSelectionFacet>()
            .iter()
            .any(|pred| pred(&event.modifiers));
        if adds_cursor {
            let mut ranges = self.state.selection().ranges().to_vec();
            let new_range = SelectionRange::cursor_with_affinity(offset, affinity);
            let main_idx = ranges.len();
            ranges.push(new_range);
            let sel = EditorSelection::create(ranges, main_idx);
            let _ = self.dispatch(
                TransactionSpec::new()
                    .selection(sel)
                    .user_event(UserEvent::select()),
                cx,
            );
            self.drag_state = if rect_drag {
                Some(DragState {
                    granularity: DragGranularity::Rectangular {
                        anchor_pos: event.position,
                    },
                    anchor_range: offset..offset,
                })
            } else {
                None
            };
            return;
        }

        if rect_drag {
            let sel = EditorSelection::create(
                [SelectionRange::cursor_with_affinity(offset, affinity)],
                0,
            );
            let _ = self.dispatch(
                TransactionSpec::new()
                    .selection(sel)
                    .user_event(UserEvent::select()),
                cx,
            );
            self.drag_state = Some(DragState {
                granularity: DragGranularity::Rectangular {
                    anchor_pos: event.position,
                },
                anchor_range: offset..offset,
            });
            return;
        }

        if event.modifiers.shift {
            let anchor = self.state.selection().main().anchor;
            let sel = EditorSelection::create(
                [SelectionRange {
                    anchor,
                    head: offset,
                    affinity,
                    goal_x: None,
                }],
                0,
            );
            let _ = self.dispatch(
                TransactionSpec::new()
                    .selection(sel)
                    .user_event(UserEvent::select()),
                cx,
            );
            self.drag_state = Some(DragState {
                granularity: DragGranularity::Char,
                anchor_range: anchor..anchor,
            });
            return;
        }

        let triple_behavior = *self.state.facet::<TripleClickBehaviorFacet>();
        let (sel, drag) = match event.click_count {
            2 => {
                let r = cursor::word_range_at(self.state.doc(), offset);
                (
                    EditorSelection::single(r.start, r.end),
                    DragState {
                        granularity: DragGranularity::Word,
                        anchor_range: r,
                    },
                )
            }
            3 => match triple_behavior {
                TripleClickBehavior::VisualLine => {
                    let r = cursor::visual_line_range_at(
                        &self.state,
                        Some(&snapshot),
                        offset,
                        affinity,
                        window,
                    );
                    let ends_soft = hit
                        .visual_row_index
                        .map(|idx| snapshot.visual_rows[idx].ends_with_soft_wrap)
                        .unwrap_or(false);
                    let head_affinity = if ends_soft {
                        damirror_state::Affinity::Upstream
                    } else {
                        damirror_state::Affinity::Downstream
                    };
                    (
                        EditorSelection::create(
                            [SelectionRange::range(r.start, r.end).with_affinity(head_affinity)],
                            0,
                        ),
                        DragState {
                            granularity: DragGranularity::VisualLine,
                            anchor_range: r,
                        },
                    )
                }
                TripleClickBehavior::LogicalLine => {
                    let r = cursor::line_range_at(self.state.doc(), offset);
                    (
                        EditorSelection::single(r.start, r.end),
                        DragState {
                            granularity: DragGranularity::LogicalLine,
                            anchor_range: r,
                        },
                    )
                }
            },
            4.. => {
                let r = cursor::line_range_at(self.state.doc(), offset);
                (
                    EditorSelection::single(r.start, r.end),
                    DragState {
                        granularity: DragGranularity::LogicalLine,
                        anchor_range: r,
                    },
                )
            }
            _ => (
                EditorSelection::create(
                    [SelectionRange::cursor_with_affinity(offset, affinity)],
                    0,
                ),
                DragState {
                    granularity: DragGranularity::Char,
                    anchor_range: offset..offset,
                },
            ),
        };

        self.drag_state = Some(drag);
        let _ = self.dispatch(
            TransactionSpec::new()
                .selection(sel)
                .user_event(UserEvent::select()),
            cx,
        );
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.state.facet::<PointerHandlersFacet>().is_empty()
            && let Some(snapshot) = self.current_snapshot()
        {
            let ptr_ev = EditorPointerEvent {
                kind: PointerEventKind::MouseMove,
                pos: self.pointer_doc_pos(&snapshot, event.position),
                position: event.position,
                modifiers: event.modifiers,
                button: event.pressed_button,
                click_count: 0,
            };
            if self.dispatch_pointer_event(&ptr_ev, window, cx) {
                return;
            }
        }

        if event.pressed_button != Some(MouseButton::Left) {
            self.drag_state = None;
            if let Some(snapshot) = self.current_snapshot() {
                if snapshot.is_point_in_interactive_region(event.position) {
                    // Preserve active hover tooltip while the pointer moves inside it
                    // (e.g., to click a quick-fix action button or link).
                    return;
                }
                let next_hover = if snapshot.bounds.contains(&event.position)
                    && snapshot.gutter_hit_at(event.position).is_none()
                {
                    let hit = snapshot.hit_test_point(event.position, self.state.doc());
                    Some(hit.doc_offset)
                } else {
                    None
                };
                if next_hover != self.hover_pos {
                    self.hover_pos = next_hover;
                    let had_pushed = if next_hover.is_none() {
                        self.pushed_hover_tooltip.take().is_some()
                    } else {
                        false
                    };
                    cx.emit(EditorEvent::Hover(next_hover));
                    if had_pushed || !self.state.facet::<HoverTooltipFacet>().is_empty() {
                        cx.notify();
                    }
                }
            }
            return;
        }
        let Some(drag) = self.drag_state.clone() else {
            return;
        };
        let Some(snapshot) = self.current_snapshot() else {
            return;
        };

        if let DragGranularity::Rectangular { anchor_pos } = drag.granularity {
            let min_x = anchor_pos.x.min(event.position.x);
            let max_x = anchor_pos.x.max(event.position.x);
            let min_y = anchor_pos.y.min(event.position.y);
            let max_y = anchor_pos.y.max(event.position.y);
            let left_to_right = event.position.x >= anchor_pos.x;

            let doc = self.state.doc();
            let mut ranges = Vec::new();
            for vr in &snapshot.visual_rows {
                let row_bottom = vr.y_top + vr.height;
                if row_bottom >= min_y && vr.y_top <= max_y {
                    let (left_off, _) = snapshot.offset_for_x_in_visual_row(
                        vr.visual_index,
                        min_x - vr.x_origin,
                        doc,
                    );
                    let (right_off, _) = snapshot.offset_for_x_in_visual_row(
                        vr.visual_index,
                        max_x - vr.x_origin,
                        doc,
                    );
                    let range = if left_to_right {
                        SelectionRange::range(left_off, right_off)
                    } else {
                        SelectionRange::range(right_off, left_off)
                    };
                    ranges.push(range);
                }
            }
            if !ranges.is_empty() {
                let main_idx = if event.position.y >= anchor_pos.y {
                    ranges.len() - 1
                } else {
                    0
                };
                let sel = EditorSelection::create(ranges, main_idx);
                if sel != *self.state.selection() {
                    let _ = self.dispatch(
                        TransactionSpec::new()
                            .selection(sel)
                            .user_event(UserEvent::select())
                            .scroll_into_view(true),
                        cx,
                    );
                }
            }
            return;
        }

        let hit = snapshot.hit_test_point(event.position, self.state.doc());
        let offset = hit.doc_offset;
        let mut affinity = hit.affinity;
        let doc = self.state.doc();

        let (anchor, head) = match drag.granularity {
            DragGranularity::Char => (drag.anchor_range.start, offset),
            DragGranularity::Word => {
                let hovered = cursor::word_range_at(doc, offset);
                if hovered.start < drag.anchor_range.start {
                    (drag.anchor_range.end, hovered.start)
                } else {
                    (drag.anchor_range.start, hovered.end)
                }
            }
            DragGranularity::VisualLine => {
                let hovered = cursor::visual_line_range_at(
                    &self.state,
                    Some(&snapshot),
                    offset,
                    affinity,
                    window,
                );
                if hovered.start < drag.anchor_range.start {
                    affinity = damirror_state::Affinity::Downstream;
                    (drag.anchor_range.end, hovered.start)
                } else {
                    let ends_soft = hit
                        .visual_row_index
                        .map(|idx| snapshot.visual_rows[idx].ends_with_soft_wrap)
                        .unwrap_or(false);
                    affinity = if ends_soft {
                        damirror_state::Affinity::Upstream
                    } else {
                        damirror_state::Affinity::Downstream
                    };
                    (drag.anchor_range.start, hovered.end)
                }
            }
            DragGranularity::LogicalLine => {
                let hovered = cursor::line_range_at(doc, offset);
                if hovered.start < drag.anchor_range.start {
                    (drag.anchor_range.end, hovered.start)
                } else {
                    (drag.anchor_range.start, hovered.end)
                }
            }
            DragGranularity::Rectangular { .. } => return,
        };

        let sel = EditorSelection::create(
            [SelectionRange {
                anchor,
                head,
                affinity,
                goal_x: None,
            }],
            0,
        );
        if sel != *self.state.selection() {
            let _ = self.dispatch(
                TransactionSpec::new()
                    .selection(sel)
                    .user_event(UserEvent::select())
                    .scroll_into_view(true),
                cx,
            );
        }
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.state.facet::<PointerHandlersFacet>().is_empty()
            && let Some(snapshot) = self.current_snapshot()
        {
            let ptr_ev = EditorPointerEvent {
                kind: PointerEventKind::MouseUp,
                pos: self.pointer_doc_pos(&snapshot, event.position),
                position: event.position,
                modifiers: event.modifiers,
                button: Some(event.button),
                click_count: event.click_count,
            };
            let _ = self.dispatch_pointer_event(&ptr_ev, window, cx);
        }
        self.drag_state = None;
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.hover_pos.take().is_some() {
            cx.emit(EditorEvent::Hover(None));
        }
        self.pushed_hover_tooltip = None;
        let theme = self.state.facet::<ThemeFacet>();
        let delta_y = match event.delta {
            ScrollDelta::Pixels(p) => -p.y,
            ScrollDelta::Lines(l) => -theme.line_height * (l.y * 3.0),
        };
        self.scroll_by(delta_y, cx);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // While an IME composition is active, let the OS IME handle navigation/confirm keys
        // without bubbling keystrokes up to any enclosing EditorView.
        if self.marked_range.is_some() {
            self.pending_chord.clear();
            cx.stop_propagation();
            return;
        }

        // Dispatch strictly through `KeymapFacet` (ordered by Precedence + registration order),
        // supporting both single-stroke bindings (`"Mod-z"`) and multi-stroke chords (`"Ctrl-k Ctrl-s"`).
        // Zero-allocation fast path when no chord prefix is buffered (99.9% of keystrokes).
        let bindings = self.state.facet::<KeymapFacet>();
        let chord_buf: Vec<gpui::Keystroke>;
        let candidate: &[gpui::Keystroke] = if self.pending_chord.is_empty() {
            std::slice::from_ref(&event.keystroke)
        } else {
            chord_buf = self
                .pending_chord
                .iter()
                .cloned()
                .chain(std::iter::once(event.keystroke.clone()))
                .collect();
            &chord_buf
        };

        // Walk bindings in strict `(Precedence, registration order)` so a higher-precedence
        // chord prefix (e.g., `Highest` `"Mod-a Mod-b"`) is never shadowed by a lower-precedence
        // single-stroke binding (`Default` `"Mod-a"`).
        for binding in bindings.iter() {
            if binding.matches_sequence(candidate) {
                if (binding.run)(self, window, cx) {
                    self.pending_chord.clear();
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
            } else if binding.is_prefix_for(candidate) {
                self.pending_chord = candidate.to_vec();
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }

        // An unbound second stroke (or Escape) cancels the pending chord without leaking text
        // into the document.
        if !self.pending_chord.is_empty() {
            self.pending_chord.clear();
            cx.stop_propagation();
            cx.notify();
            return;
        }

        // Prevent unhandled non-platform Control combinations (e.g. `Ctrl+Shift+Down` on macOS)
        // and non-printable navigation keys from falling through into macOS
        // `NSTextInputContext::handleEvent:`, which otherwise queries `selectedRange` /
        // `attributedSubstringForProposedRange` on huge selections or inserts raw control chars.
        // Preserves `Cmd+*` (`platform`), `Cmd+Ctrl+Space` (emoji picker), `Cmd+Ctrl+F`, and
        // printable / dead-key typing (`Option+e`, etc.).
        let mods = &event.keystroke.modifiers;
        let is_non_printable_nav = matches!(
            event.keystroke.key.as_str(),
            "up" | "down"
                | "left"
                | "right"
                | "home"
                | "end"
                | "pageup"
                | "pagedown"
                | "backspace"
                | "delete"
                | "insert"
        );
        if (mods.control && !mods.platform) || (!mods.platform && is_non_printable_nav) {
            cx.stop_propagation();
        }
    }
}

impl Focusable for EditorView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<EditorEvent> for EditorView {}

/// Deferred `RenderOnce` wrapper for docked [`Panel`]s so `Panel::to_element` runs
/// **after** `EditorView::render` releases its exclusive GPUI entity lease — preventing
/// re-entrant `view.read(cx)` panics even if a third-party panel inspects `EditorView`.
#[derive(IntoElement)]
struct PanelSlot {
    panel: Arc<dyn Panel>,
    view: Entity<EditorView>,
}

impl RenderOnce for PanelSlot {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = self.view.read(cx).state().clone();
        self.panel.to_element(&state, &self.view, window, cx)
    }
}

impl Render for EditorView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.state.facet::<ThemeFacet>();
        let panels = self.state.facet::<PanelFacet>();
        let entity = cx.entity();

        let mut top_panels = Vec::new();
        let mut bottom_panels = Vec::new();
        for p in panels.iter() {
            let slot = PanelSlot {
                panel: Arc::clone(p),
                view: entity.clone(),
            };
            match p.position() {
                PanelPosition::Top => top_panels.push(slot.into_any_element()),
                PanelPosition::Bottom => bottom_panels.push(slot.into_any_element()),
            }
        }
        for (_, plugin) in &self.plugins {
            if let Some((pos, elem)) = plugin.panel() {
                match pos {
                    PanelPosition::Top => top_panels.push(elem),
                    PanelPosition::Bottom => bottom_panels.push(elem),
                }
            }
        }

        let editor_body = div()
            .flex_1()
            .min_h_0()
            .size_full()
            .overflow_hidden()
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_drop(cx.listener(Self::on_external_drop))
            .on_scroll(cx.listener(Self::on_scroll))
            .child(EditorElement::new(entity));

        let mut root = div()
            .key_context("DamirrorEditor")
            .track_focus(&self.focus_handle)
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .bg(theme.background)
            .on_key_down(cx.listener(Self::on_key_down));

        for p in top_panels {
            root = root.child(p);
        }
        root = root.child(editor_body);
        for p in bottom_panels {
            root = root.child(p);
        }
        root
    }
}

// ---------------------------------------------------------------------------
// Editor — Declarative `Styled` wrapper around `&Entity<EditorView>`
// ---------------------------------------------------------------------------

/// Declarative GPUI component wrapper around an [`Entity<EditorView>`],
/// implementing [`Styled`] so host apps can apply container styles directly
/// in `Render::render`.
#[derive(IntoElement)]
pub struct Editor {
    view: Entity<EditorView>,
    style: StyleRefinement,
}

impl Editor {
    /// Wraps `view` as a styled GPUI element.
    ///
    /// Defaults to `size_full()` and `overflow_hidden()`, which callers can override
    /// via any [`Styled`] method (e.g. `.h(px(28.0))` for a single-line input).
    pub fn new(view: &Entity<EditorView>) -> Self {
        let mut ed = Self {
            view: view.clone(),
            style: StyleRefinement::default(),
        };
        ed.style.size.width = Some(gpui::relative(1.0).into());
        ed.style.size.height = Some(gpui::relative(1.0).into());
        ed.style.overflow.x = Some(gpui::Overflow::Hidden);
        ed.style.overflow.y = Some(gpui::Overflow::Hidden);
        ed
    }
}

impl Styled for Editor {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Editor {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let mut container = div();
        *container.style() = self.style;
        container.child(self.view)
    }
}
