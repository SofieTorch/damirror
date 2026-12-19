//! Native-styled UI palette and toolbar/card primitives for the live WASM playground.
//!
//! Shares the same neutral desktop design language as the native GPUI examples while
//! using the bundled `Lato` font for consistent browser rendering.

use damirror::EditorTheme;
use gpui::{
    AnyElement, App, Div, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, SharedString, Stateful, StatefulInteractiveElement,
    Styled, Window, div, px, rgb, rgba,
};

use crate::PROSE_FONT;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    Accent,
    Success,
    Warning,
    Danger,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct NativePalette {
    pub window_bg: Hsla,
    pub titlebar_bg: Hsla,
    pub canvas_bg: Hsla,
    pub gutter_bg: Hsla,
    pub elevated_bg: Hsla,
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
    pub fg: Hsla,
    pub fg_secondary: Hsla,
    pub fg_muted: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_fg: Hsla,
    pub accent_tint: Hsla,
    pub accent_text: Hsla,
    pub success: Hsla,
    pub success_tint: Hsla,
    pub warning: Hsla,
    pub warning_tint: Hsla,
    pub danger: Hsla,
    pub danger_tint: Hsla,
    pub purple: Hsla,
    pub purple_tint: Hsla,
}

impl NativePalette {
    pub(crate) fn for_mode(is_dark: bool) -> Self {
        if is_dark {
            Self {
                window_bg: rgb(0x1c1c1f).into(),
                titlebar_bg: rgb(0x252529).into(),
                canvas_bg: rgb(0x1b1b1e).into(),
                gutter_bg: rgb(0x18181b).into(),
                elevated_bg: rgb(0x26262b).into(),
                subtle_bg: rgb(0x202025).into(),
                status_bg: rgb(0x222226).into(),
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
                fg: rgb(0xe8e8ed).into(),
                fg_secondary: rgb(0xb8b8c2).into(),
                fg_muted: rgb(0x8e8e98).into(),
                accent: rgb(0x0a84ff).into(),
                accent_hover: rgb(0x2893ff).into(),
                accent_fg: rgb(0xffffff).into(),
                accent_tint: rgba(0x0a84ff26).into(),
                accent_text: rgb(0x52a8ff).into(),
                success: rgb(0x32d74b).into(),
                success_tint: rgba(0x32d74b1a).into(),
                warning: rgb(0xf5b942).into(),
                warning_tint: rgba(0xf5b9421c).into(),
                danger: rgb(0xff453a).into(),
                danger_tint: rgba(0xff453a1c).into(),
                purple: rgb(0xbf5af2).into(),
                purple_tint: rgba(0xbf5af21f).into(),
            }
        } else {
            Self {
                window_bg: rgb(0xf4f4f6).into(),
                titlebar_bg: rgb(0xf2f2f5).into(),
                canvas_bg: rgb(0xffffff).into(),
                gutter_bg: rgb(0xf8f8fa).into(),
                elevated_bg: rgb(0xffffff).into(),
                subtle_bg: rgb(0xf6f6f8).into(),
                status_bg: rgb(0xf4f4f6).into(),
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
                fg: rgb(0x1d1d1f).into(),
                fg_secondary: rgb(0x48484a).into(),
                fg_muted: rgb(0x6e6e73).into(),
                accent: rgb(0x007aff).into(),
                accent_hover: rgb(0x006ae0).into(),
                accent_fg: rgb(0xffffff).into(),
                accent_tint: rgba(0x007aff1a).into(),
                accent_text: rgb(0x0066d6).into(),
                success: rgb(0x1e8e3e).into(),
                success_tint: rgba(0x1e8e3e14).into(),
                warning: rgb(0xb25e09).into(),
                warning_tint: rgba(0xd9770618).into(),
                danger: rgb(0xd70015).into(),
                danger_tint: rgba(0xd7001514).into(),
                purple: rgb(0x7c3aed).into(),
                purple_tint: rgba(0x7c3aed14).into(),
            }
        }
    }
}

pub(crate) fn native_editor_theme(is_dark: bool) -> EditorTheme {
    let p = NativePalette::for_mode(is_dark);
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

pub(crate) fn toolbar_divider(p: NativePalette) -> Div {
    div().w(px(1.0)).h(px(14.0)).mx(px(2.0)).bg(p.border)
}

pub(crate) fn toolbar_button<F>(
    id: impl Into<ElementId>,
    p: NativePalette,
    label: impl Into<SharedString>,
    on_click: F,
) -> Stateful<Div>
where
    F: Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
{
    div()
        .id(id)
        .flex()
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

pub(crate) fn toolbar_status_button<F>(
    id: impl Into<ElementId>,
    p: NativePalette,
    label: impl Into<SharedString>,
    count: usize,
    tone: Tone,
    on_click: F,
) -> Stateful<Div>
where
    F: Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
{
    let (dot_color, badge_bg, badge_fg) = match tone {
        Tone::Accent => (p.accent, p.accent_tint, p.accent_text),
        Tone::Success => (p.success, p.success_tint, p.success),
        Tone::Warning => (p.warning, p.warning_tint, p.warning),
        Tone::Danger => (p.danger, p.danger_tint, p.danger),
    };

    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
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
        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_color))
        .child(label.into())
        .child(
            div()
                .px(px(5.0))
                .py(px(0.5))
                .rounded(px(4.0))
                .bg(badge_bg)
                .text_size(px(10.5))
                .font_weight(FontWeight::BOLD)
                .text_color(badge_fg)
                .child(count.to_string()),
        )
}

pub(crate) fn segmented_control(
    p: NativePalette,
    items: impl IntoIterator<Item = AnyElement>,
) -> Div {
    let mut track = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .h(px(26.0))
        .p(px(2.0))
        .rounded(px(7.0))
        .bg(p.segment_track);
    for item in items {
        track = track.child(item);
    }
    track
}

pub(crate) fn segment_item<F>(
    id: impl Into<ElementId>,
    p: NativePalette,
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
        .h(px(22.0))
        .px(px(10.0))
        .rounded(px(5.0))
        .text_size(px(12.0))
        .font_weight(if active {
            FontWeight::BOLD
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

pub(crate) fn status_bar(
    p: NativePalette,
    left_items: impl IntoIterator<Item = String>,
    right_items: impl IntoIterator<Item = &'static str>,
) -> Div {
    let mut left = div().flex().flex_row().items_center().gap(px(10.0));
    for (idx, item) in left_items.into_iter().enumerate() {
        if idx > 0 {
            left = left.child(div().w(px(1.0)).h(px(10.0)).bg(p.border));
        }
        left = left.child(div().child(item));
    }

    let mut right = div().flex().flex_row().items_center().gap(px(10.0));
    for (idx, hint) in right_items.into_iter().enumerate() {
        if idx > 0 {
            right = right.child(div().w(px(1.0)).h(px(10.0)).bg(p.border));
        }
        right = right.child(div().child(hint));
    }

    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .h(px(24.0))
        .px(px(12.0))
        .bg(p.status_bg)
        .border_t_1()
        .border_color(p.border)
        .text_size(px(11.0))
        .text_color(p.fg_muted)
        .child(left)
        .child(right)
}

pub(crate) fn checkbox_widget_view<F>(checked: bool, is_dark: bool, on_toggle: F) -> AnyElement
where
    F: Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
{
    let p = NativePalette::for_mode(is_dark);
    let (bg, border, fg, mark) = if checked {
        (p.accent, p.accent, p.accent_fg, "v")
    } else {
        (p.control_bg, p.control_border, p.fg, " ")
    };

    div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(16.0))
        .h(px(16.0))
        .mr(px(7.0))
        .rounded(px(4.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .shadow_2xs()
        .text_size(px(11.0))
        .font_weight(FontWeight::BOLD)
        .text_color(fg)
        .cursor_pointer()
        .hover(move |s| {
            if checked {
                s.bg(p.accent_hover)
            } else {
                s.border_color(p.accent)
            }
        })
        .on_mouse_down(MouseButton::Left, on_toggle)
        .child(mark)
        .into_any_element()
}

pub(crate) fn flashcard_widget_view<FFlip, FEdit>(
    question: String,
    answer: String,
    flipped: bool,
    is_dark: bool,
    on_flip: FFlip,
    on_edit: FEdit,
) -> AnyElement
where
    FFlip: Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    FEdit: Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
{
    let p = NativePalette::for_mode(is_dark);

    let mut card = div()
        .flex()
        .flex_col()
        .w_full()
        .my(px(6.0))
        .p(px(14.0))
        .gap(px(10.0))
        .rounded(px(10.0))
        .bg(p.elevated_bg)
        .border_1()
        .border_color(p.border)
        .shadow_xs()
        .font_family(PROSE_FONT)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(p.purple_tint)
                        .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(p.purple))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(p.purple)
                                .child("FLASHCARD"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .h(px(22.0))
                                .px(px(9.0))
                                .rounded(px(5.0))
                                .bg(p.control_bg)
                                .border_1()
                                .border_color(p.control_border)
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.fg)
                                .cursor_pointer()
                                .hover(move |s| s.bg(p.control_hover))
                                .on_mouse_down(MouseButton::Left, on_flip)
                                .child(if flipped {
                                    "Hide Answer"
                                } else {
                                    "Show Answer"
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .h(px(22.0))
                                .px(px(9.0))
                                .rounded(px(5.0))
                                .border_1()
                                .border_color(p.border_subtle)
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.fg_secondary)
                                .cursor_pointer()
                                .hover(move |s| s.bg(p.ghost_hover).text_color(p.fg))
                                .on_mouse_down(MouseButton::Left, on_edit)
                                .child("Edit Source"),
                        ),
                ),
        )
        .child(
            div()
                .text_size(px(15.0))
                .font_weight(FontWeight::BOLD)
                .text_color(p.fg)
                .child(question),
        );

    if flipped {
        card = card.child(
            div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(10.0))
                .p(px(10.0))
                .rounded(px(7.0))
                .bg(p.subtle_bg)
                .border_1()
                .border_color(p.border_subtle)
                .child(div().w(px(2.5)).rounded_full().bg(p.success))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(13.5))
                        .text_color(p.fg_secondary)
                        .child(answer),
                ),
        );
    }

    card.into_any_element()
}

pub(crate) fn study_deck_panel_view<F>(
    is_dark: bool,
    flashcards_total: usize,
    flashcards_flipped: usize,
    tasks_done: usize,
    tasks_total: usize,
    on_flip_all: F,
) -> AnyElement
where
    F: Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
{
    let p = NativePalette::for_mode(is_dark);

    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .h(px(30.0))
        .px(px(12.0))
        .bg(p.status_bg)
        .border_t_1()
        .border_color(p.border)
        .font_family(PROSE_FONT)
        .text_size(px(11.5))
        .text_color(p.fg_muted)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.fg_secondary)
                        .child(format!(
                            "Flashcards: {flashcards_flipped}/{flashcards_total} revealed"
                        )),
                )
                .child(div().w(px(1.0)).h(px(10.0)).bg(p.border))
                .child(format!("Tasks: {tasks_done}/{tasks_total} done"))
                .child(div().w(px(1.0)).h(px(10.0)).bg(p.border))
                .child("/ Slash Menu  ·  Mod+F Find  ·  Mod+D Multi-cursor"),
        )
        .child(
            div()
                .flex()
                .items_center()
                .h(px(21.0))
                .px(px(9.0))
                .rounded(px(5.0))
                .bg(p.control_bg)
                .border_1()
                .border_color(p.control_border)
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.fg)
                .cursor_pointer()
                .hover(move |s| s.bg(p.control_hover))
                .on_mouse_down(MouseButton::Left, on_flip_all)
                .child("Flip All"),
        )
        .into_any_element()
}
