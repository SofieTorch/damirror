//! Native desktop UI palette and layout primitives for `e2e-inspector`.
//!
//! Styled as a macOS / native IDE split-view test navigator: full-height sidebar
//! integrating with the unified titlebar, recessed segmented speed control,
//! inset source-list selection, and structured step/telemetry drawers.

use damirror::EditorTheme;
use gpui::{
    AnyElement, App, Bounds, Div, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, Pixels, SharedString, Stateful,
    StatefulInteractiveElement, Styled, TitlebarOptions, Window, WindowAppearance, WindowBounds,
    WindowOptions, div, point, px, rgb, rgba, size,
};

pub const UI_FONT: &str = ".SystemUIFont";
pub const TITLEBAR_HEIGHT: Pixels = px(38.0);
pub const SIDEBAR_WIDTH: Pixels = px(276.0);

pub fn titlebar_left_inset() -> Pixels {
    if cfg!(target_os = "macos") {
        px(78.0)
    } else {
        px(12.0)
    }
}

pub fn is_system_dark(window: &Window) -> bool {
    matches!(
        window.appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

/// Builds centered native window options with a unified transparent titlebar.
pub fn window_options(title: &str, width: f32, height: f32, cx: &App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(SharedString::from(title.to_owned())),
            appears_transparent: true,
            traffic_light_position: Some(point(px(14.0), px(12.0))),
        }),
        ..Default::default()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub window_bg: Hsla,
    pub titlebar_bg: Hsla,
    pub sidebar_bg: Hsla,
    pub canvas_bg: Hsla,
    pub gutter_bg: Hsla,
    pub panel_bg: Hsla,
    pub subtle_bg: Hsla,
    pub status_bg: Hsla,
    pub border: Hsla,
    pub border_subtle: Hsla,
    pub control_bg: Hsla,
    pub control_hover: Hsla,
    pub control_active: Hsla,
    pub control_border: Hsla,
    pub ghost_hover: Hsla,
    pub segment_track: Hsla,
    pub segment_active_bg: Hsla,
    pub segment_active_border: Hsla,
    pub row_selected_bg: Hsla,
    pub row_hover_bg: Hsla,
    pub fg: Hsla,
    pub fg_secondary: Hsla,
    pub fg_muted: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_active: Hsla,
    pub accent_fg: Hsla,
    pub accent_tint: Hsla,
    pub accent_text: Hsla,
    pub success: Hsla,
    pub success_tint: Hsla,
    pub danger: Hsla,
    pub danger_tint: Hsla,
    pub warning: Hsla,
}

impl Palette {
    pub fn for_mode(is_dark: bool) -> Self {
        if is_dark {
            Self {
                window_bg: rgb(0x1c1c1f).into(),
                titlebar_bg: rgb(0x252529).into(),
                sidebar_bg: rgb(0x202024).into(),
                canvas_bg: rgb(0x1b1b1e).into(),
                gutter_bg: rgb(0x18181b).into(),
                panel_bg: rgb(0x222226).into(),
                subtle_bg: rgb(0x1f1f23).into(),
                status_bg: rgb(0x232327).into(),
                border: rgb(0x35353b).into(),
                border_subtle: rgb(0x2c2c32).into(),
                control_bg: rgb(0x2f2f35).into(),
                control_hover: rgb(0x3a3a42).into(),
                control_active: rgb(0x27272c).into(),
                control_border: rgb(0x43434c).into(),
                ghost_hover: rgba(0xffffff10).into(),
                segment_track: rgba(0x00000038).into(),
                segment_active_bg: rgb(0x3b3b44).into(),
                segment_active_border: rgba(0xffffff18).into(),
                row_selected_bg: rgba(0x0a84ff28).into(),
                row_hover_bg: rgba(0xffffff0c).into(),
                fg: rgb(0xe8e8ed).into(),
                fg_secondary: rgb(0xb8b8c2).into(),
                fg_muted: rgb(0x8e8e98).into(),
                accent: rgb(0x0a84ff).into(),
                accent_hover: rgb(0x2893ff).into(),
                accent_active: rgb(0x0071e3).into(),
                accent_fg: rgb(0xffffff).into(),
                accent_tint: rgba(0x0a84ff24).into(),
                accent_text: rgb(0x52a8ff).into(),
                success: rgb(0x32d74b).into(),
                success_tint: rgba(0x32d74b1a).into(),
                danger: rgb(0xff453a).into(),
                danger_tint: rgba(0xff453a1c).into(),
                warning: rgb(0xf5b942).into(),
            }
        } else {
            Self {
                window_bg: rgb(0xf4f4f6).into(),
                titlebar_bg: rgb(0xf2f2f5).into(),
                sidebar_bg: rgb(0xececef).into(),
                canvas_bg: rgb(0xffffff).into(),
                gutter_bg: rgb(0xf8f8fa).into(),
                panel_bg: rgb(0xf8f8fa).into(),
                subtle_bg: rgb(0xf5f5f7).into(),
                status_bg: rgb(0xf3f3f6).into(),
                border: rgb(0xdcdce1).into(),
                border_subtle: rgb(0xe8e8ed).into(),
                control_bg: rgb(0xffffff).into(),
                control_hover: rgb(0xf7f7fa).into(),
                control_active: rgb(0xebebf0).into(),
                control_border: rgb(0xd0d0d8).into(),
                ghost_hover: rgba(0x0000000b).into(),
                segment_track: rgba(0x0000000d).into(),
                segment_active_bg: rgb(0xffffff).into(),
                segment_active_border: rgba(0x00000014).into(),
                row_selected_bg: rgba(0x007aff1e).into(),
                row_hover_bg: rgba(0x00000009).into(),
                fg: rgb(0x1d1d1f).into(),
                fg_secondary: rgb(0x48484a).into(),
                fg_muted: rgb(0x6e6e73).into(),
                accent: rgb(0x007aff).into(),
                accent_hover: rgb(0x006ae0).into(),
                accent_active: rgb(0x005cc5).into(),
                accent_fg: rgb(0xffffff).into(),
                accent_tint: rgba(0x007aff18).into(),
                accent_text: rgb(0x0066d6).into(),
                success: rgb(0x1e8e3e).into(),
                success_tint: rgba(0x1e8e3e14).into(),
                danger: rgb(0xd70015).into(),
                danger_tint: rgba(0xd7001514).into(),
                warning: rgb(0xb25e09).into(),
            }
        }
    }
}

pub fn native_editor_theme(is_dark: bool) -> EditorTheme {
    let p = Palette::for_mode(is_dark);
    if is_dark {
        EditorTheme {
            background: p.canvas_bg,
            foreground: rgb(0xe5e5ea).into(),
            selection: rgba(0x0a84ff40).into(),
            caret: p.accent,
            active_line: rgba(0xffffff09).into(),
            marked_text_underline: p.warning,
            gutter_background: p.gutter_bg,
            gutter_foreground: rgb(0x63636a).into(),
            gutter_active_foreground: rgb(0xd1d1d6).into(),
            gutter_border: p.border_subtle,
            ..EditorTheme::dark()
        }
    } else {
        EditorTheme {
            background: p.canvas_bg,
            foreground: p.fg,
            selection: rgba(0x007aff2c).into(),
            caret: p.accent,
            active_line: rgba(0x00000007).into(),
            marked_text_underline: p.warning,
            gutter_background: p.gutter_bg,
            gutter_foreground: rgb(0x98989f).into(),
            gutter_active_foreground: p.fg,
            gutter_border: p.border_subtle,
            ..EditorTheme::light()
        }
    }
}

pub fn primary_button<F>(
    id: impl Into<ElementId>,
    p: Palette,
    label: impl Into<SharedString>,
    on_click: F,
) -> Stateful<Div>
where
    F: Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
{
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .h(px(24.0))
        .px(px(10.0))
        .rounded(px(6.0))
        .bg(p.accent)
        .shadow_2xs()
        .text_size(px(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.accent_fg)
        .cursor_pointer()
        .hover(move |s| s.bg(p.accent_hover))
        .active(move |s| s.bg(p.accent_active))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(label.into())
}

pub fn secondary_button<F>(
    id: impl Into<ElementId>,
    p: Palette,
    label: impl Into<SharedString>,
    on_click: F,
) -> Stateful<Div>
where
    F: Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
{
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .h(px(24.0))
        .px(px(9.0))
        .rounded(px(6.0))
        .bg(p.control_bg)
        .border_1()
        .border_color(p.control_border)
        .shadow_2xs()
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.fg)
        .cursor_pointer()
        .hover(move |s| s.bg(p.control_hover))
        .active(move |s| s.bg(p.control_active))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(label.into())
}

pub fn segmented_control(p: Palette, items: impl IntoIterator<Item = AnyElement>) -> Div {
    let mut track = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .h(px(24.0))
        .p(px(2.0))
        .rounded(px(6.5))
        .bg(p.segment_track);
    for item in items {
        track = track.child(item);
    }
    track
}

pub fn segment_item<F>(
    id: impl Into<ElementId>,
    p: Palette,
    label: impl Into<SharedString>,
    active: bool,
    on_click: F,
) -> AnyElement
where
    F: Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
{
    let mut el = div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .h(px(20.0))
        .px(px(8.0))
        .rounded(px(4.5))
        .text_size(px(11.5))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if active { p.fg } else { p.fg_secondary })
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, on_click);

    if active {
        el = el
            .bg(p.segment_active_bg)
            .border_1()
            .border_color(p.segment_active_border)
            .shadow_2xs();
    } else {
        el = el.hover(move |s| s.text_color(p.fg).bg(p.ghost_hover));
    }
    el.child(label.into()).into_any_element()
}

pub fn pill_badge(bg: Hsla, fg: Hsla, text: impl Into<SharedString>) -> Div {
    div()
        .px(px(6.5))
        .py(px(1.5))
        .rounded(px(5.0))
        .bg(bg)
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .child(text.into())
}

pub fn status_divider(p: Palette) -> Div {
    div().w(px(1.0)).h(px(10.0)).bg(p.border)
}

/// Thin 2px progress bar under the sidebar toolbar showing aggregate run progress.
pub fn progress_strip(p: Palette, passed: usize, failed: usize, total: usize) -> Div {
    let total_f = total.max(1) as f32;
    let passed_w = (passed as f32 / total_f) * 276.0;
    let failed_w = (failed as f32 / total_f) * 276.0;

    div()
        .flex()
        .flex_row()
        .w_full()
        .h(px(2.0))
        .bg(p.border_subtle)
        .child(div().h_full().w(px(passed_w)).bg(p.success))
        .child(div().h_full().w(px(failed_w)).bg(p.danger))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisualStatus {
    Idle,
    Running,
    Passed,
    Failed,
}

/// Native macOS inset source-list row for a single E2E scenario in the sidebar.
#[allow(clippy::too_many_arguments)]
pub fn scenario_row<F>(
    index: usize,
    p: Palette,
    id: &'static str,
    title: &'static str,
    status: VisualStatus,
    done_steps: usize,
    total_steps: usize,
    selected: bool,
    on_click: F,
) -> Stateful<Div>
where
    F: Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
{
    let (icon, icon_color) = match status {
        VisualStatus::Idle => ("○", p.fg_muted),
        VisualStatus::Running => ("●", p.accent),
        VisualStatus::Passed => ("✓", p.success),
        VisualStatus::Failed => ("✕", p.danger),
    };

    let mut row = div()
        .id(("scenario-row", index))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(9.0))
        .py(px(6.5))
        .rounded(px(6.5))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, on_click);

    if selected {
        row = row.bg(p.row_selected_bg);
    } else {
        row = row.hover(move |s| s.bg(p.row_hover_bg));
    }

    row.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .min_w(px(0.0))
            .flex_1()
            .child(
                div()
                    .w(px(14.0))
                    .text_size(px(12.0))
                    .text_color(icon_color)
                    .font_weight(FontWeight::BOLD)
                    .child(icon),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .min_w(px(0.0))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.5))
                            .font_weight(if selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if selected { p.fg } else { p.fg_secondary })
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(if selected { p.accent_text } else { p.fg_muted })
                            .child(id),
                    ),
            ),
    )
    .child(
        div()
            .px(px(5.5))
            .py(px(1.0))
            .rounded(px(4.0))
            .bg(if status == VisualStatus::Passed {
                p.success_tint
            } else if status == VisualStatus::Failed {
                p.danger_tint
            } else {
                p.ghost_hover
            })
            .text_size(px(10.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if status == VisualStatus::Passed {
                p.success
            } else if status == VisualStatus::Failed {
                p.danger
            } else {
                p.fg_muted
            })
            .child(format!("{done_steps}/{total_steps}")),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepVisual {
    Pending,
    Next,
    Passed,
    Failed,
}

/// Native inspector step row inside the bottom Steps & Assertions drawer.
pub fn step_row(
    p: Palette,
    step_num: usize,
    label: &'static str,
    visual: StepVisual,
    note: Option<&str>,
) -> Div {
    let (badge, badge_color) = match visual {
        StepVisual::Passed => ("✓", p.success),
        StepVisual::Failed => ("✕", p.danger),
        StepVisual::Next => ("▸", p.accent),
        StepVisual::Pending => ("·", p.fg_muted),
    };

    let row_bg = match visual {
        StepVisual::Next => p.accent_tint,
        StepVisual::Failed => p.danger_tint,
        _ => p.panel_bg,
    };

    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .px(px(9.0))
        .py(px(5.0))
        .rounded(px(6.0))
        .bg(row_bg)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .min_w(px(0.0))
                .child(
                    div()
                        .w(px(14.0))
                        .text_size(px(12.0))
                        .text_color(badge_color)
                        .font_weight(FontWeight::BOLD)
                        .child(badge),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(if visual == StepVisual::Next {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if visual == StepVisual::Pending {
                            p.fg_secondary
                        } else {
                            p.fg
                        })
                        .child(format!("{step_num}. {label}")),
                ),
        );

    if let Some(note_text) = note.filter(|s| !s.is_empty()) {
        row = row.child(
            div()
                .px(px(6.0))
                .py(px(1.5))
                .rounded(px(4.0))
                .bg(match visual {
                    StepVisual::Failed => p.danger_tint,
                    StepVisual::Passed => p.subtle_bg,
                    _ => p.panel_bg,
                })
                .text_size(px(11.0))
                .text_color(match visual {
                    StepVisual::Failed => p.danger,
                    _ => p.fg_muted,
                })
                .child(note_text.to_owned()),
        );
    }

    row
}
