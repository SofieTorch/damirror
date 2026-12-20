//! Custom GPUI [`Element`] implementing `damirror`'s prepaint-cache invariant:
//! - Queries [`DecorationsFacet`](crate::decoration::DecorationsFacet) + [`ViewPlugin`](crate::plugin::ViewPlugin)s
//! - Lays out [`GutterFacet`] columns, [`BlockPlan`] block widgets & replacements,
//!   visible lines (`Uniform` + `Rich` with inline GPUI `AnyElement` widgets), and
//!   anchored [`TooltipFacet`] overlays during `prepaint`
//! - Saves an immutable [`LayoutSnapshot`] on [`EditorView`]
//! - Paints gutters, backgrounds, selections, text, inline/block widgets, carets,
//!   scrollbar, and floating tooltips from that exact snapshot during `paint`.

use std::collections::HashMap;
use std::ops::Range;
use std::panic::Location;
use std::sync::Arc;

use damirror_state::{Affinity, EditorState, LineInfo, RangeSet};
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, Element, ElementId, ElementInputHandler,
    Entity, FocusHandle, Font, FontFeatures, FontStyle, FontWeight, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, ShapedLine, SharedString, Size, Style, TextAlign,
    TextRun, Window, fill, point, px, relative, rgba, size,
};

use crate::decoration::{Decoration, LineStyle};
use crate::display_map::{BlockPlan, BlockReplacement, LineProjection, collect_inline_decorations};
use crate::gutter::{Gutter, GutterFacet, GutterMarker};
use crate::layout::{
    GutterHit, InteractiveRegion, LaidOutLine, LayoutSnapshot, PreparedInlineWidget, RichSegment,
    VisibleLine, collect_line_decorations, shape_line_auto,
};
use crate::overlay::{HoverTooltipFacet, TooltipFacet, TooltipSpec};
use crate::plugin::Viewport;
use crate::theme::{EditorTheme, LineWrapping, PlaceholderFacet, ScrollPastEndFacet, ThemeFacet};
use crate::view::EditorView;

/// Low-level GPUI element rendered inside [`EditorView`].
pub struct EditorElement {
    view: Entity<EditorView>,
}

impl EditorElement {
    pub fn new(view: Entity<EditorView>) -> Self {
        Self { view }
    }
}

struct PreparedGutterCell {
    x_origin: Pixels,
    y_top: Pixels,
    line_height: Pixels,
    shaped: ShapedLine,
}

const MAX_DRAWN_LINES_PER_FRAME: usize = 2048;

/// Sanitizes single-line strings passed to GPUI's `shape_line` (which asserts no `\n`/`\r`).
fn sanitize_single_line(text: SharedString) -> SharedString {
    if text.as_bytes().iter().any(|&b| b == b'\n' || b == b'\r') {
        let cleaned: String = text
            .chars()
            .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
            .collect();
        SharedString::from(cleaned)
    } else {
        text
    }
}

enum HeightUpdate {
    Line(usize, f64),
    Range(Range<usize>, f64),
}

fn apply_height_updates(hm: &mut crate::height_map::HeightMap, updates: &[HeightUpdate]) -> bool {
    let mut changed = false;
    for u in updates {
        match u {
            HeightUpdate::Line(idx, h) => {
                changed |= hm.set_height_f64(*idx, *h);
            }
            HeightUpdate::Range(range, h) => {
                changed |= hm.set_range_height_f64(range.clone(), *h);
            }
        }
    }
    changed
}

pub struct EditorPrepaintState {
    snapshot: Arc<LayoutSnapshot>,
    state: EditorState,
    focus_handle: FocusHandle,
    caret_visible: bool,
    total_content_height: f64,
    gutter_total_width: Pixels,
    gutter_cells: Vec<PreparedGutterCell>,
    gutter_widgets: Vec<AnyElement>,
    placeholder_line: Option<(gpui::Point<Pixels>, Pixels, ShapedLine)>,
    inline_widgets: Vec<AnyElement>,
    block_widgets: Vec<AnyElement>,
    tooltips: Vec<AnyElement>,
}

#[allow(clippy::too_many_arguments)]
fn prepare_gutter_marker(
    marker: GutterMarker,
    gutter: &dyn Gutter,
    col_x: Pixels,
    y_top: Pixels,
    col_w: Pixels,
    cell_h: Pixels,
    state: &EditorState,
    view: &Entity<EditorView>,
    theme: &crate::theme::EditorTheme,
    gutter_cells: &mut Vec<PreparedGutterCell>,
    gutter_widgets: &mut Vec<AnyElement>,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(widget) = marker.widget {
        let mut elem = widget.to_element(state, view, window, cx);
        let _measured = elem.layout_as_root(
            size(
                AvailableSpace::Definite(col_w),
                AvailableSpace::Definite(cell_h),
            ),
            window,
            cx,
        );
        elem.prepaint_at(point(col_x, y_top), window, cx);
        gutter_widgets.push(elem);
    } else if !marker.text.is_empty() {
        let text = sanitize_single_line(marker.text);
        let font_size = theme.font_size * 0.88;
        let run = TextRun {
            len: text.len(),
            font: Font {
                family: theme.font_family.clone(),
                features: FontFeatures::default(),
                fallbacks: None,
                weight: marker.font_weight.unwrap_or(FontWeight::NORMAL),
                style: FontStyle::Normal,
            },
            color: marker.color.unwrap_or(theme.gutter_foreground),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window
            .text_system()
            .shape_line(text, font_size, &[run], None);
        let x_origin = if gutter.align_right() {
            col_x + (col_w - shaped.width - px(8.0)).max(px(4.0))
        } else {
            col_x + px(6.0)
        };
        gutter_cells.push(PreparedGutterCell {
            x_origin,
            y_top,
            line_height: cell_h,
            shaped,
        });
    }
}

struct PremeasuredBlock {
    doc_range: Range<usize>,
    elem: AnyElement,
    size: Size<Pixels>,
}

struct PremeasuredLine {
    line_info: LineInfo,
    line_style: LineStyle,
    laid_out: LaidOutLine,
    inline_widgets: Vec<PreparedInlineWidget>,
    above_widgets: Vec<PremeasuredBlock>,
    above_h: Pixels,
    below_widgets: Vec<PremeasuredBlock>,
    total_h: Pixels,
}

struct PremeasuredReplacement {
    widget: Option<(AnyElement, Size<Pixels>)>,
    height: Pixels,
}

#[allow(clippy::too_many_arguments)]
fn measure_normal_line(
    line_idx: usize,
    state: &EditorState,
    view: &Entity<EditorView>,
    theme: &EditorTheme,
    all_decorations: &[RangeSet<Decoration>],
    block_plan: &BlockPlan,
    marked_range: Option<&Range<usize>>,
    content_width: Pixels,
    wrap_width: Option<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> PremeasuredLine {
    let mut above_h = px(0.0);
    let mut above_widgets = Vec::new();
    for bw in block_plan.widgets_above(line_idx) {
        let mut elem = bw.widget.to_element(state, view, window, cx);
        let measured = elem.layout_as_root(
            size(
                AvailableSpace::Definite(content_width),
                AvailableSpace::MinContent,
            ),
            window,
            cx,
        );
        above_h += measured.height;
        above_widgets.push(PremeasuredBlock {
            doc_range: bw.doc_pos..bw.doc_pos,
            elem,
            size: measured,
        });
    }

    let doc = state.doc();
    let line_info = doc.line_info(line_idx);
    let line_text = doc.line_text(line_idx);
    let (line_style, marks) = collect_line_decorations(all_decorations, line_info);
    let inline_decos = collect_inline_decorations(all_decorations, line_info);
    let projection = LineProjection::build(&line_text, inline_decos);

    let ime_local = marked_range.and_then(|mr| {
        let start = mr.start.max(line_info.from);
        let end = mr.end.min(line_info.to);
        if start < end {
            Some((start - line_info.from)..(end - line_info.from))
        } else {
            None
        }
    });

    let (laid_out, inline_widgets) = shape_line_auto(
        &line_text,
        projection,
        theme,
        &line_style,
        &marks,
        ime_local,
        wrap_width,
        Some((state, view)),
        window,
        Some(cx),
    );
    let line_h = laid_out.height();

    let mut below_h = px(0.0);
    let mut below_widgets = Vec::new();
    for bw in block_plan.widgets_below(line_idx) {
        let mut elem = bw.widget.to_element(state, view, window, cx);
        let measured = elem.layout_as_root(
            size(
                AvailableSpace::Definite(content_width),
                AvailableSpace::MinContent,
            ),
            window,
            cx,
        );
        below_h += measured.height;
        below_widgets.push(PremeasuredBlock {
            doc_range: bw.doc_pos..bw.doc_pos,
            elem,
            size: measured,
        });
    }

    let total_h = above_h + line_h + below_h;
    PremeasuredLine {
        line_info,
        line_style,
        laid_out,
        inline_widgets,
        above_widgets,
        above_h,
        below_widgets,
        total_h,
    }
}

fn measure_replacement(
    rep: &BlockReplacement,
    state: &EditorState,
    view: &Entity<EditorView>,
    content_width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> PremeasuredReplacement {
    if let Some(widget) = &rep.widget {
        let mut elem = widget.to_element(state, view, window, cx);
        let measured = elem.layout_as_root(
            size(
                AvailableSpace::Definite(content_width),
                AvailableSpace::MinContent,
            ),
            window,
            cx,
        );
        PremeasuredReplacement {
            height: measured.height,
            widget: Some((elem, measured)),
        }
    } else {
        PremeasuredReplacement {
            widget: None,
            height: px(0.0),
        }
    }
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = EditorPrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let style = Style {
            size: Size {
                width: relative(1.0).into(),
                height: relative(1.0).into(),
            },
            ..Default::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let (
            state,
            doc_version,
            focus_handle,
            caret_visible,
            marked_range,
            mut scroll_y,
            was_scrolling_into_view,
            hover_pos,
            pushed_hover_tooltip,
        ) = self.view.update(cx, |view, _cx| {
            let theme = view.state.facet::<ThemeFacet>();
            if view.height_map.len() != view.state.doc().len_lines().max(1) {
                view.height_map
                    .sync_line_count(view.state.doc().len_lines(), theme.line_height);
            }
            let was_pending = view.pending_scroll_into_view;
            view.pending_scroll_into_view = false;
            (
                view.state.clone(),
                view.doc_version,
                view.focus_handle.clone(),
                view.caret_visible,
                view.marked_range.clone(),
                view.scroll_y,
                was_pending,
                view.hover_pos,
                view.pushed_hover_tooltip.clone(),
            )
        });

        let is_focused = focus_handle.is_focused(window);
        let theme = state.facet::<ThemeFacet>();
        let gutters = state.facet::<GutterFacet>();
        let wrapping = *state.facet::<LineWrapping>();
        let doc = state.doc();
        let line_count = doc.len_lines();

        // Compute gutter column widths.
        let gutter_col_widths: Vec<Pixels> =
            gutters.iter().map(|g| g.width(&state, &theme)).collect();
        let gutter_total_width = gutter_col_widths
            .iter()
            .copied()
            .fold(px(0.0), |acc, w| acc + w);
        let gutter_divider = if gutter_total_width > px(0.0) {
            px(1.0)
        } else {
            px(0.0)
        };

        let text_area_left = bounds.origin.x + gutter_total_width + gutter_divider;
        let content_width =
            (bounds.size.width - gutter_total_width - gutter_divider - theme.padding_x * 2.0)
                .max(px(1.0));
        let content_origin = point(
            text_area_left + theme.padding_x,
            bounds.origin.y + theme.padding_y,
        );
        let wrap_width = if wrapping { Some(content_width) } else { None };

        let bounds_h = f64::from(f32::from(bounds.size.height)).max(0.0);
        let theme_lh = f64::from(f32::from(theme.line_height)).max(1.0);
        let padding_y = f64::from(f32::from(theme.padding_y)).max(0.0);

        let extra_scroll_f64 = if *state.facet::<ScrollPastEndFacet>() {
            (bounds_h - theme_lh - padding_y * 2.0).max(0.0)
        } else {
            0.0
        };

        // Estimate the visible byte viewport BEFORE querying ViewPlugins so plugins
        // (syntax highlighting, lint squiggles, search highlights) slice strictly to
        // visible lines even on frame 1 or immediately after a paste / jump-scroll.
        let prepaint_viewport = if line_count > 0 {
            let max_vis_lines = ((bounds_h / theme_lh).ceil() as usize)
                .min(MAX_DRAWN_LINES_PER_FRAME)
                .saturating_add(8);
            let (cur_start_l, cur_end_l) = {
                let hm = &self.view.read(cx).height_map;
                let cur_top = (scroll_y - padding_y).max(0.0);
                let cur_bot = cur_top + bounds_h + theme_lh * 2.0;
                (hm.line_at_y_f64(cur_top).0, hm.line_at_y_f64(cur_bot).0)
            };
            let (est_first, est_last) = if was_scrolling_into_view {
                let cursor_line = doc.line_of_byte(state.selection().main().head);
                if cursor_line < cur_start_l {
                    (
                        cursor_line,
                        cursor_line
                            .saturating_add(max_vis_lines)
                            .min(line_count - 1),
                    )
                } else if cursor_line >= cur_end_l {
                    (
                        cursor_line.saturating_sub(max_vis_lines),
                        cursor_line.saturating_add(8).min(line_count - 1),
                    )
                } else {
                    (
                        cur_start_l.min(line_count - 1),
                        cur_end_l.saturating_add(8).min(line_count - 1),
                    )
                }
            } else {
                (
                    cur_start_l.min(line_count - 1),
                    cur_end_l.saturating_add(8).min(line_count - 1),
                )
            };
            Viewport {
                from: doc.line_info(est_first).from,
                to: doc.line_info(est_last).to_with_newline,
                first_line: est_first,
                last_line_excl: est_last + 1,
            }
        } else {
            Viewport::default()
        };

        // Merge state-level `DecorationsFacet` + view-scoped `ViewPlugin` decorations.
        let all_decorations = self
            .view
            .read(cx)
            .collect_all_decorations_in_viewport(prepaint_viewport, is_focused);

        // Scope `BlockPlan` strictly to the estimated viewport (plus the active cursor line when
        // scrolling into view) so 50,000+ folds stay `O(log F + visible_blocks)` per frame.
        let block_range = if was_scrolling_into_view && line_count > 0 {
            let cursor_info = doc.line_info(doc.line_of_byte(state.selection().main().head));
            prepaint_viewport.from.min(cursor_info.from)
                ..prepaint_viewport.to.max(cursor_info.to_with_newline)
        } else {
            prepaint_viewport.from..prepaint_viewport.to
        };
        let block_plan = BlockPlan::build_in_range(doc, &all_decorations, block_range);

        // Single-frame exact cursor positioning: when `scroll_into_view` is pending
        // (e.g. after pasting 150 wrapped paragraphs or jumping to EOF), measure the
        // cursor line and — when scrolling down — walk backward just enough lines to
        // fill one viewport height BEFORE computing final `scroll_y`. Every measured
        // line is cached and reused in the forward draw loop below (zero double shaping),
        // so the cursor lands in view on the very next frame with zero multi-frame crawl.
        let mut premeasured_lines: HashMap<usize, PremeasuredLine> = HashMap::new();
        let mut premeasured_replacements: HashMap<usize, PremeasuredReplacement> = HashMap::new();

        if was_scrolling_into_view && line_count > 0 && bounds_h > 0.0 {
            let main = state.selection().main();
            let cursor_line = doc.line_of_byte(main.head);
            let mut pre_updates: Vec<HeightUpdate> = Vec::new();

            // 1. Measure the cursor's own line (or its enclosing block replacement).
            let (anchor_top_line, caret_local_y, caret_h) = if let Some(rep) =
                block_plan.replacement_at_line(cursor_line)
            {
                let measured =
                    measure_replacement(rep, &state, &self.view, content_width, window, cx);
                let rep_h = f64::from(f32::from(measured.height)).max(0.0);
                let start_l = rep.start_line;
                let end_l = rep.end_line;
                pre_updates.push(HeightUpdate::Line(start_l, rep_h));
                if end_l > start_l {
                    pre_updates.push(HeightUpdate::Range((start_l + 1)..(end_l + 1), 0.0));
                }
                premeasured_replacements.insert(start_l, measured);
                (start_l, 0.0, rep_h.max(theme_lh))
            } else {
                let pm = measure_normal_line(
                    cursor_line,
                    &state,
                    &self.view,
                    &theme,
                    &all_decorations,
                    &block_plan,
                    marked_range.as_ref(),
                    content_width,
                    wrap_width,
                    window,
                    cx,
                );
                let caret = pm
                    .laid_out
                    .caret_for_offset(main.head.saturating_sub(pm.line_info.from), main.affinity);
                let local_y = f64::from(f32::from(pm.above_h + caret.origin.y));
                let ch = f64::from(f32::from(caret.height)).max(1.0);
                let total_h = f64::from(f32::from(pm.total_h)).max(0.0);
                pre_updates.push(HeightUpdate::Line(cursor_line, total_h));
                premeasured_lines.insert(cursor_line, pm);
                (cursor_line, local_y, ch)
            };

            let cursor_top_initial = self.view.update(cx, |view, _| {
                apply_height_updates(&mut view.height_map, &pre_updates);
                view.height_map.y_of_line_f64(anchor_top_line) + caret_local_y
            });
            pre_updates.clear();

            let visible_h = (bounds_h - padding_y * 2.0).max(caret_h);
            let cursor_bottom_initial = cursor_top_initial + caret_h;

            // 2. When scrolling down to reveal the cursor at the bottom of the viewport,
            //    measure upward from `anchor_top_line` until one full viewport height is
            //    covered so `y_of_line(anchor_top_line)` relative to `scroll_y` is exact.
            if cursor_bottom_initial > scroll_y + visible_h {
                let needed_above = (bounds_h - caret_local_y - caret_h).max(0.0) + theme_lh;
                let mut acc_above = 0.0f64;
                let mut probe = anchor_top_line;
                let mut steps = 0usize;

                while probe > 0 && acc_above < needed_above && steps < 512 {
                    probe -= 1;
                    steps += 1;
                    if let Some(rep) = block_plan.replacement_at_line(probe) {
                        let start_l = rep.start_line;
                        let end_l = rep.end_line;
                        probe = start_l;
                        let measured =
                            measure_replacement(rep, &state, &self.view, content_width, window, cx);
                        let rep_h = f64::from(f32::from(measured.height)).max(0.0);
                        pre_updates.push(HeightUpdate::Line(start_l, rep_h));
                        if end_l > start_l {
                            pre_updates.push(HeightUpdate::Range((start_l + 1)..(end_l + 1), 0.0));
                        }
                        acc_above += rep_h;
                        premeasured_replacements.insert(start_l, measured);
                    } else {
                        let pm = measure_normal_line(
                            probe,
                            &state,
                            &self.view,
                            &theme,
                            &all_decorations,
                            &block_plan,
                            marked_range.as_ref(),
                            content_width,
                            wrap_width,
                            window,
                            cx,
                        );
                        let total_h = f64::from(f32::from(pm.total_h)).max(0.0);
                        pre_updates.push(HeightUpdate::Line(probe, total_h));
                        acc_above += total_h;
                        premeasured_lines.insert(probe, pm);
                    }
                }
            }

            // 3. Flush batched height measurements and position `scroll_y` in `f64`.
            scroll_y = self.view.update(cx, |view, _| {
                if !pre_updates.is_empty() {
                    apply_height_updates(&mut view.height_map, &pre_updates);
                }
                let cursor_top_doc = view.height_map.y_of_line_f64(anchor_top_line) + caret_local_y;
                let cursor_bottom_doc = cursor_top_doc + caret_h;
                if cursor_top_doc < scroll_y {
                    scroll_y = cursor_top_doc.max(0.0);
                } else if cursor_bottom_doc > scroll_y + visible_h {
                    let total_now = view.height_map.total_height_f64();
                    let max_scroll =
                        (total_now + padding_y * 2.0 + extra_scroll_f64 - bounds_h).max(0.0);
                    scroll_y =
                        (cursor_bottom_doc - (bounds_h - padding_y * 2.0)).clamp(0.0, max_scroll);
                }
                view.scroll_y = scroll_y;
                scroll_y
            });
        }

        // Scroll anchoring: lines entering from the top (scrolling up) are measured here for the
        // first time. Their real height (e.g. a wrapped paragraph) usually differs from the
        // estimate, which would push the content the user is looking at down and make the view
        // jump. Measure them before drawing and shift `scroll_y` by the height difference so the
        // previous frame's first drawn line stays at the same screen position.
        if !was_scrolling_into_view && line_count > 0 && bounds_h > 0.0 && scroll_y > 0.0 {
            let prev_anchor = {
                let view = self.view.read(cx);
                view.layout_snapshot
                    .as_ref()
                    .filter(|s| s.doc_version == doc_version)
                    .map(|_| view.viewport.first_line)
                    .filter(|&l| l < line_count)
            };
            if let Some(anchor_line) = prev_anchor {
                let doc_top = (scroll_y - padding_y).max(0.0);
                let mut top_line = self.view.read(cx).height_map.line_at_y_f64(doc_top).0;
                if let Some(rep) = block_plan.replacement_at_line(top_line) {
                    top_line = rep.start_line;
                }
                let max_anchor_lines = ((bounds_h / theme_lh).ceil() as usize)
                    .saturating_mul(2)
                    .clamp(16, MAX_DRAWN_LINES_PER_FRAME);
                if top_line < anchor_line && anchor_line - top_line <= max_anchor_lines {
                    let mut updates: Vec<HeightUpdate> = Vec::new();
                    let mut probe = top_line;
                    while probe < anchor_line {
                        if let Some(rep) = block_plan.replacement_at_line(probe) {
                            let start_l = rep.start_line;
                            let end_l = rep.end_line;
                            if let std::collections::hash_map::Entry::Vacant(slot) =
                                premeasured_replacements.entry(start_l)
                            {
                                let measured = measure_replacement(
                                    rep,
                                    &state,
                                    &self.view,
                                    content_width,
                                    window,
                                    cx,
                                );
                                let rep_h = f64::from(f32::from(measured.height)).max(0.0);
                                updates.push(HeightUpdate::Line(start_l, rep_h));
                                if end_l > start_l {
                                    updates
                                        .push(HeightUpdate::Range((start_l + 1)..(end_l + 1), 0.0));
                                }
                                slot.insert(measured);
                            }
                            probe = end_l + 1;
                        } else {
                            if let std::collections::hash_map::Entry::Vacant(slot) =
                                premeasured_lines.entry(probe)
                            {
                                let pm = measure_normal_line(
                                    probe,
                                    &state,
                                    &self.view,
                                    &theme,
                                    &all_decorations,
                                    &block_plan,
                                    marked_range.as_ref(),
                                    content_width,
                                    wrap_width,
                                    window,
                                    cx,
                                );
                                let total_h = f64::from(f32::from(pm.total_h)).max(0.0);
                                updates.push(HeightUpdate::Line(probe, total_h));
                                slot.insert(pm);
                            }
                            probe += 1;
                        }
                    }
                    if !updates.is_empty() {
                        scroll_y = self.view.update(cx, |view, _| {
                            let before = view.height_map.y_of_line_f64(anchor_line);
                            apply_height_updates(&mut view.height_map, &updates);
                            let after = view.height_map.y_of_line_f64(anchor_line);
                            let shift = after - before;
                            let next = if shift.abs() > f64::EPSILON {
                                (scroll_y + shift).max(0.0)
                            } else {
                                scroll_y
                            };
                            view.scroll_y = next;
                            next
                        });
                    }
                }
            }
        }

        // Clamp scroll_y if viewport resized taller.
        let total_before = self.view.read(cx).height_map.total_height_f64();
        let max_scroll = (total_before + padding_y * 2.0 + extra_scroll_f64 - bounds_h).max(0.0);
        if scroll_y > max_scroll {
            scroll_y = max_scroll;
            self.view.update(cx, |view, _| view.scroll_y = scroll_y);
        }

        let doc_top = (scroll_y - padding_y).max(0.0);
        let viewport_bottom = doc_top + bounds_h + theme_lh * 2.0;
        let (mut line_idx, mut cur_y) = self.view.read(cx).height_map.line_at_y_f64(doc_top);

        // If `line_idx` landed on a folded continuation line of a block replacement, rewind to `start_line`.
        if let Some(rep) = block_plan.replacement_at_line(line_idx)
            && line_idx > rep.start_line
        {
            line_idx = rep.start_line;
            cur_y = self.view.read(cx).height_map.y_of_line_f64(line_idx);
        }

        let mut visible_lines = Vec::new();
        let mut measured_heights: Vec<HeightUpdate> = Vec::new();
        let mut gutter_cells = Vec::new();
        let mut gutter_widgets: Vec<AnyElement> = Vec::new();
        let mut inline_widgets: Vec<AnyElement> = Vec::new();
        let mut block_widgets: Vec<AnyElement> = Vec::new();
        let mut interactive_regions: Vec<InteractiveRegion> = Vec::new();
        let mut gutter_hits: Vec<GutterHit> = Vec::new();

        let active_line_idx = if is_focused {
            Some(doc.line_of_byte(state.selection().main().head))
        } else {
            None
        };

        let mut first_drawn_line: Option<usize> = None;
        let mut last_drawn_line: Option<usize> = None;
        let mut drawn_items = 0usize;

        while line_idx < line_count
            && cur_y < viewport_bottom
            && drawn_items < MAX_DRAWN_LINES_PER_FRAME
        {
            drawn_items += 1;
            let screen_y_offset = px((cur_y - scroll_y) as f32);

            // Case 1: Line range replaced by a block widget (or folded with `widget: None`).
            if let Some(rep) = block_plan.replacement_at_line(line_idx) {
                first_drawn_line.get_or_insert(rep.start_line);
                last_drawn_line = Some(rep.end_line);
                let measured_rep = premeasured_replacements
                    .remove(&rep.start_line)
                    .unwrap_or_else(|| {
                        measure_replacement(rep, &state, &self.view, content_width, window, cx)
                    });
                let rep_height = measured_rep.height;
                let rep_height_f64 = f64::from(f32::from(rep_height)).max(0.0);
                if let Some((mut elem, measured)) = measured_rep.widget {
                    let widget_origin = point(content_origin.x, content_origin.y + screen_y_offset);
                    elem.prepaint_at(widget_origin, window, cx);
                    interactive_regions.push(InteractiveRegion {
                        doc_range: rep.doc_range.clone(),
                        bounds: Bounds::new(widget_origin, measured),
                    });
                    block_widgets.push(elem);
                }

                // Prepare gutter markers + hit targets for `rep.start_line` (e.g., fold `▸` chevron + line number).
                if !gutters.is_empty() && rep_height > px(0.0) {
                    let start_info = doc.line_info(rep.start_line);
                    let is_active = active_line_idx == Some(rep.start_line);
                    let y_top = content_origin.y + screen_y_offset;
                    let marker_h = rep_height.min(theme.line_height);
                    let mut col_x = bounds.origin.x;
                    for (g_idx, (g, &col_w)) in
                        gutters.iter().zip(gutter_col_widths.iter()).enumerate()
                    {
                        gutter_hits.push(GutterHit {
                            gutter_index: g_idx,
                            line_info: start_info,
                            bounds: Bounds::new(point(col_x, y_top), size(col_w, rep_height)),
                        });
                        if let Some(marker) = g.marker(&state, start_info, is_active, &theme) {
                            prepare_gutter_marker(
                                marker,
                                g.as_ref(),
                                col_x,
                                y_top,
                                col_w,
                                marker_h,
                                &state,
                                &self.view,
                                &theme,
                                &mut gutter_cells,
                                &mut gutter_widgets,
                                window,
                                cx,
                            );
                        }
                        col_x += col_w;
                    }
                }

                measured_heights.push(HeightUpdate::Line(rep.start_line, rep_height_f64));
                if rep.end_line > rep.start_line {
                    measured_heights.push(HeightUpdate::Range(
                        (rep.start_line + 1)..(rep.end_line + 1),
                        0.0,
                    ));
                }
                cur_y += rep_height_f64;
                line_idx = rep.end_line + 1;
                continue;
            }

            // Case 2: Normal line (possibly with attached block widgets above/below + inline projections).
            let pm = premeasured_lines.remove(&line_idx).unwrap_or_else(|| {
                measure_normal_line(
                    line_idx,
                    &state,
                    &self.view,
                    &theme,
                    &all_decorations,
                    &block_plan,
                    marked_range.as_ref(),
                    content_width,
                    wrap_width,
                    window,
                    cx,
                )
            });

            let mut above_cursor = px(0.0);
            for mut bw in pm.above_widgets {
                let widget_origin = point(
                    content_origin.x,
                    content_origin.y + screen_y_offset + above_cursor,
                );
                bw.elem.prepaint_at(widget_origin, window, cx);
                interactive_regions.push(InteractiveRegion {
                    doc_range: bw.doc_range,
                    bounds: Bounds::new(widget_origin, bw.size),
                });
                block_widgets.push(bw.elem);
                above_cursor += bw.size.height;
            }

            let line_info = pm.line_info;
            let line_style = pm.line_style;
            let laid_out = pm.laid_out;
            let line_h = laid_out.height();
            let origin = point(
                content_origin.x,
                content_origin.y + screen_y_offset + pm.above_h,
            );

            for mut iw in pm.inline_widgets {
                let screen_origin =
                    point(origin.x + iw.local_origin.x, origin.y + iw.local_origin.y);
                iw.element.prepaint_at(screen_origin, window, cx);
                interactive_regions.push(InteractiveRegion {
                    doc_range: (line_info.from + iw.local_doc_range.start)
                        ..(line_info.from + iw.local_doc_range.end),
                    bounds: Bounds::new(screen_origin, iw.size),
                });
                inline_widgets.push(iw.element);
            }

            // Prepare gutter markers aligned with row 0 of this logical line.
            if !gutters.is_empty()
                && let Some(row0) = laid_out.rows().first()
            {
                let is_active = active_line_idx == Some(line_idx);
                let mut col_x = bounds.origin.x;
                for (g_idx, (g, &col_w)) in gutters.iter().zip(gutter_col_widths.iter()).enumerate()
                {
                    gutter_hits.push(GutterHit {
                        gutter_index: g_idx,
                        line_info,
                        bounds: Bounds::new(point(col_x, origin.y), size(col_w, line_h)),
                    });
                    if let Some(marker) = g.marker(&state, line_info, is_active, &theme) {
                        prepare_gutter_marker(
                            marker,
                            g.as_ref(),
                            col_x,
                            origin.y + row0.y_local_top,
                            col_w,
                            row0.height,
                            &state,
                            &self.view,
                            &theme,
                            &mut gutter_cells,
                            &mut gutter_widgets,
                            window,
                            cx,
                        );
                    }
                    col_x += col_w;
                }
            }

            first_drawn_line.get_or_insert(line_idx);
            last_drawn_line = Some(line_idx);
            visible_lines.push(VisibleLine {
                line_info,
                origin,
                style: line_style,
                laid_out,
                visual_row_range: 0..0,
            });

            // Attached block widgets below this line.
            let mut below_cursor = px(0.0);
            for mut bw in pm.below_widgets {
                let widget_origin = point(content_origin.x, origin.y + line_h + below_cursor);
                bw.elem.prepaint_at(widget_origin, window, cx);
                interactive_regions.push(InteractiveRegion {
                    doc_range: bw.doc_range,
                    bounds: Bounds::new(widget_origin, bw.size),
                });
                block_widgets.push(bw.elem);
                below_cursor += bw.size.height;
            }

            let total_line_h = f64::from(f32::from(pm.total_h)).max(0.0);
            measured_heights.push(HeightUpdate::Line(line_idx, total_line_h));
            cur_y += total_line_h;
            line_idx += 1;
        }

        let viewport =
            if let (Some(first_idx), Some(last_idx)) = (first_drawn_line, last_drawn_line) {
                let first_info = doc.line_info(first_idx);
                let last_info = doc.line_info(last_idx);
                Viewport {
                    from: first_info.from,
                    to: last_info.to_with_newline,
                    first_line: first_idx,
                    last_line_excl: last_idx + 1,
                }
            } else {
                Viewport::default()
            };

        let mut snapshot = LayoutSnapshot::build(
            doc_version,
            bounds,
            content_origin,
            content_width,
            bounds.size.height,
            px(scroll_y as f32),
            wrap_width,
            visible_lines,
        )
        .with_scroll_y_f64(scroll_y);

        // Prepare floating tooltips anchored to document byte offsets (`TooltipFacet` + `HoverTooltipFacet`).
        let mut tooltips: Vec<AnyElement> = Vec::new();
        let tooltip_specs = state.facet::<TooltipFacet>();
        let mut all_tooltips: Vec<TooltipSpec> = tooltip_specs.iter().cloned().collect();
        if let Some(hpos) = hover_pos {
            let hover_sources = state.facet::<HoverTooltipFacet>();
            for src in hover_sources.iter() {
                if let Some(spec) = src(&state, hpos) {
                    all_tooltips.push(spec);
                }
            }
        }
        if let Some(pushed) = pushed_hover_tooltip {
            all_tooltips.push(pushed);
        }
        for tip in &all_tooltips {
            if let Some(anchor) =
                snapshot.caret_bounds_for_offset(tip.pos, Affinity::Downstream, doc, px(2.0))
            {
                let mut elem = (tip.build)(&state, &self.view, window, cx);
                let sz = elem.layout_as_root(
                    size(AvailableSpace::MaxContent, AvailableSpace::MinContent),
                    window,
                    cx,
                );
                let max_x = (bounds.origin.x + bounds.size.width - sz.width - px(8.0))
                    .max(bounds.origin.x + px(4.0));
                let tip_x = anchor.origin.x.clamp(bounds.origin.x + px(4.0), max_x);
                let below_y = anchor.origin.y + anchor.size.height + px(4.0);
                let above_y =
                    (anchor.origin.y - sz.height - px(4.0)).max(bounds.origin.y + px(4.0));
                let fits_below = below_y + sz.height <= bounds.origin.y + bounds.size.height;
                let tip_y = if tip.above || !fits_below {
                    above_y
                } else {
                    below_y
                };
                let tip_origin = point(tip_x, tip_y);
                elem.prepaint_at(tip_origin, window, cx);
                interactive_regions.push(InteractiveRegion {
                    doc_range: tip.pos..tip.pos,
                    bounds: Bounds::new(tip_origin, sz),
                });
                tooltips.push(elem);
            }
        }
        snapshot.interactive_regions = interactive_regions;
        snapshot.gutter_hits = gutter_hits;

        let placeholder_line = if doc.is_empty()
            && marked_range.is_none()
            && let Some(hint) = state.facet::<PlaceholderFacet>().as_ref()
            && !hint.is_empty()
        {
            let cleaned = sanitize_single_line(hint.clone());
            let run = TextRun {
                len: cleaned.len(),
                font: Font {
                    family: theme.font_family.clone(),
                    features: FontFeatures::default(),
                    fallbacks: None,
                    weight: FontWeight::NORMAL,
                    style: FontStyle::Normal,
                },
                color: theme.gutter_foreground,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window
                .text_system()
                .shape_line(cleaned, theme.font_size, &[run], None);
            Some((content_origin, theme.line_height, shaped))
        } else {
            None
        };

        let snapshot = Arc::new(snapshot);

        let (total_content_height, viewport_changed, needs_next_frame) =
            self.view.update(cx, |view, _cx| {
                let any_height_changed =
                    apply_height_updates(&mut view.height_map, &measured_heights);
                view.layout_snapshot = Some(Arc::clone(&snapshot));
                let vp_changed = view.set_viewport(viewport);
                let mut need_frame =
                    viewport.from < prepaint_viewport.from || viewport.to > prepaint_viewport.to;
                if was_scrolling_into_view && any_height_changed {
                    let before = view.scroll_y;
                    view.ensure_cursor_visible(bounds.size.height);
                    if (view.scroll_y - before).abs() > 0.5 {
                        view.pending_scroll_into_view = true;
                        need_frame = true;
                    }
                }
                let total_h =
                    view.height_map.total_height_f64() + padding_y * 2.0 + extra_scroll_f64;
                (total_h, vp_changed, need_frame)
            });

        // GPUI silently ignores `cx.notify()` while in `DrawPhase::Prepaint`, so schedule
        // any follow-up frame via `window.request_animation_frame()` and notify `ViewPlugin`s
        // after `prepaint` releases its exclusive entity lease.
        if needs_next_frame {
            window.request_animation_frame();
        }
        if viewport_changed {
            let view_entity = self.view.clone();
            window.defer(cx, move |_window, cx| {
                view_entity.update(cx, |view, cx| {
                    view.notify_viewport_plugins(viewport, cx);
                });
            });
        }

        EditorPrepaintState {
            snapshot,
            state,
            focus_handle,
            caret_visible,
            total_content_height,
            gutter_total_width,
            gutter_cells,
            gutter_widgets,
            placeholder_line,
            inline_widgets,
            block_widgets,
            tooltips,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.handle_input(
            &prepaint.focus_handle,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );

        let is_focused = prepaint.focus_handle.is_focused(window);
        let theme = prepaint.state.facet::<ThemeFacet>();
        let doc = prepaint.state.doc();
        let selection = prepaint.state.selection();
        let gutter_w = prepaint.gutter_total_width;
        let text_area_left =
            bounds.origin.x + gutter_w + if gutter_w > px(0.0) { px(1.0) } else { px(0.0) };
        let text_area_width = (bounds.size.width - (text_area_left - bounds.origin.x)).max(px(0.0));

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            // 0. Gutter background, markers, and separator border
            if gutter_w > px(0.0) {
                let gutter_bounds = Bounds::new(bounds.origin, size(gutter_w, bounds.size.height));
                window.paint_quad(fill(gutter_bounds, theme.gutter_background));

                let divider_bounds = Bounds::new(
                    point(bounds.origin.x + gutter_w, bounds.origin.y),
                    size(px(1.0), bounds.size.height),
                );
                window.paint_quad(fill(divider_bounds, theme.gutter_border));

                for cell in &prepaint.gutter_cells {
                    let _ = cell.shaped.paint(
                        point(cell.x_origin, cell.y_top),
                        cell.line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
                for elem in &mut prepaint.gutter_widgets {
                    elem.paint(window, cx);
                }
            }

            // 1. Line backgrounds and left borders
            for vl in &prepaint.snapshot.visible_lines {
                let line_h = vl.laid_out.height();
                let full_row_bounds = Bounds::new(
                    point(text_area_left, vl.origin.y),
                    size(text_area_width, line_h),
                );

                if let Some(bg) = vl.style.background_color {
                    window.paint_quad(fill(full_row_bounds, bg));
                }

                if let Some((border_w, border_color)) = vl.style.border_left {
                    let border_bounds = Bounds::new(
                        point(
                            vl.origin.x - border_w - px(6.0),
                            vl.origin.y + vl.style.padding_top,
                        ),
                        size(
                            border_w,
                            (line_h - vl.style.padding_top - vl.style.padding_bottom).max(px(1.0)),
                        ),
                    );
                    window.paint_quad(fill(border_bounds, border_color));
                }
            }

            // 2. Selection highlights (binary-searched to visible byte range: O(log C + visible))
            let visible_byte_span = prepaint
                .snapshot
                .visible_lines
                .first()
                .zip(prepaint.snapshot.visible_lines.last())
                .map(|(first, last)| (first.line_info.from, last.line_info.to_with_newline));
            if let Some((vis_from, vis_to)) = visible_byte_span {
                let ranges = selection.ranges();
                let start_idx = ranges.partition_point(|r| r.to() <= vis_from);
                for sel_range in &ranges[start_idx..] {
                    if sel_range.from() >= vis_to {
                        break;
                    }
                    if sel_range.is_empty() {
                        continue;
                    }
                    for screen_rect in prepaint
                        .snapshot
                        .selection_rects_for_range(sel_range.as_range())
                    {
                        window.paint_quad(fill(screen_rect, theme.selection));
                    }
                }
            }

            // 3. Shaped text runs (`Uniform` fast path AND `Rich` mixed-size/widget path)
            for vl in &prepaint.snapshot.visible_lines {
                match &vl.laid_out {
                    LaidOutLine::Uniform {
                        wrapped,
                        line_height,
                        padding_top,
                        display_len,
                        ..
                    } => {
                        if *display_len > 0 {
                            let text_origin = point(vl.origin.x, vl.origin.y + *padding_top);
                            let _ = wrapped.paint_background(
                                text_origin,
                                *line_height,
                                TextAlign::Left,
                                None,
                                window,
                                cx,
                            );
                            let _ = wrapped.paint(
                                text_origin,
                                *line_height,
                                TextAlign::Left,
                                None,
                                window,
                                cx,
                            );
                        }
                    }
                    LaidOutLine::Rich { rich_rows, .. } => {
                        for rrow in rich_rows {
                            let row_baseline_y =
                                vl.origin.y + rrow.y_local_top + rrow.baseline_offset;
                            for seg in &rrow.segments {
                                if let RichSegment::Text {
                                    x_offset, shaped, ..
                                } = seg
                                {
                                    let glyph_h = shaped.ascent + shaped.descent;
                                    let (seg_origin, seg_lh, bg_origin, bg_lh) =
                                        if glyph_h > px(0.0) {
                                            let top = row_baseline_y - shaped.ascent;
                                            (
                                                point(vl.origin.x + *x_offset, top),
                                                glyph_h,
                                                point(vl.origin.x + *x_offset, top - px(2.0)),
                                                glyph_h + px(4.0),
                                            )
                                        } else {
                                            let o = point(
                                                vl.origin.x + *x_offset,
                                                vl.origin.y + rrow.y_local_top,
                                            );
                                            (o, rrow.height, o, rrow.height)
                                        };
                                    let _ = shaped.paint_background(
                                        bg_origin,
                                        bg_lh,
                                        TextAlign::Left,
                                        None,
                                        window,
                                        cx,
                                    );
                                    let _ = shaped.paint(
                                        seg_origin,
                                        seg_lh,
                                        TextAlign::Left,
                                        None,
                                        window,
                                        cx,
                                    );
                                }
                            }
                        }
                    }
                }
            }

            // 4. Inline GPUI widgets
            for elem in &mut prepaint.inline_widgets {
                elem.paint(window, cx);
            }

            // 5. Block GPUI widgets (attached & replacements)
            for elem in &mut prepaint.block_widgets {
                elem.paint(window, cx);
            }

            // 5b. Empty-document placeholder hint (`PlaceholderFacet`)
            if let Some((origin, lh, shaped)) = &prepaint.placeholder_line {
                let _ = shaped.paint(*origin, *lh, TextAlign::Left, None, window, cx);
            }

            // 6. Caret(s) (binary-searched to visible byte range: O(log C + visible))
            if is_focused
                && prepaint.caret_visible
                && let Some((vis_from, vis_to)) = visible_byte_span
            {
                let ranges = selection.ranges();
                let start_idx = ranges.partition_point(|r| r.to() < vis_from);
                for sel_range in &ranges[start_idx..] {
                    if sel_range.from() > vis_to {
                        break;
                    }
                    if let Some(caret_bounds) = prepaint.snapshot.caret_bounds_for_offset(
                        sel_range.head,
                        sel_range.affinity,
                        doc,
                        theme.caret_width,
                    ) {
                        window.paint_quad(fill(caret_bounds, theme.caret));
                    }
                }
            }

            // 7. Subtle vertical scrollbar thumb (`f64` precision for multi-million-line files)
            let bounds_h_f64 = f64::from(f32::from(bounds.size.height));
            if prepaint.total_content_height > bounds_h_f64 && bounds.size.height > px(20.0) {
                let ratio = (bounds_h_f64 / prepaint.total_content_height).clamp(0.05, 1.0) as f32;
                let thumb_h = (bounds.size.height * ratio).max(px(24.0));
                let max_scroll = (prepaint.total_content_height - bounds_h_f64).max(1.0);
                let scroll_frac =
                    (prepaint.snapshot.scroll_y_f64 / max_scroll).clamp(0.0, 1.0) as f32;
                let track_travel = (bounds.size.height - thumb_h - px(8.0)).max(px(0.0));
                let thumb_y = bounds.origin.y + px(4.0) + track_travel * scroll_frac;
                let thumb_bounds = Bounds::new(
                    point(bounds.origin.x + bounds.size.width - px(9.0), thumb_y),
                    size(px(5.0), thumb_h),
                );
                window.paint_quad(fill(thumb_bounds, rgba(0xffffff33)).corner_radii(px(3.0)));
            }

            // 8. Floating anchored tooltips (`TooltipFacet`), painted on top of everything
            for tip in &mut prepaint.tooltips {
                tip.paint(window, cx);
            }
        });
    }
}
