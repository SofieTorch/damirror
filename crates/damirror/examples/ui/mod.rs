//! Shared native desktop UI chrome & styling helpers for `damirror` examples.
//!
//! Keeping window layout, palettes, titlebars, segmented controls, and card styling
//! here lets each example (`basic.rs`, `code_ide.rs`, `typst_studio.rs`) stay focused
//! on `damirror`'s state, plugin, and editor APIs.

#![allow(dead_code)]

use damirror::EditorTheme;
use gpui::{
    AnyElement, App, Bounds, Div, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, Pixels, SharedString, Stateful,
    StatefulInteractiveElement, Styled, TitlebarOptions, Window, WindowAppearance, WindowBounds,
    WindowControlArea, WindowOptions, div, point, px, rgb, rgba, size,
};

/// Cross-platform system UI font (SF Pro on macOS, Segoe UI on Windows, system sans on Linux).
pub const UI_FONT: &str = ".SystemUIFont";

/// Standard height for unified macOS-style titlebars & toolbars.
pub const TITLEBAR_HEIGHT: Pixels = px(38.0);

/// Horizontal clearance reserved on macOS for the native traffic-light window controls.
pub fn titlebar_left_inset() -> Pixels {
    if cfg!(target_os = "macos") {
        px(78.0)
    } else {
        px(12.0)
    }
}

/// Returns `true` when the active OS window appearance is dark.
pub fn is_system_dark(window: &Window) -> bool {
    matches!(
        window.appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

/// Builds native desktop `WindowOptions` with a centered window and a unified transparent
/// titlebar so the toolbar integrates cleanly with OS window controls.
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

/// Formats a shortcut label using macOS symbols on macOS and `Ctrl+` elsewhere.
pub fn shortcut(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        other
    }
}

/// Semantic tone for badges and status dots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Accent,
    Success,
    Warning,
    Danger,
}

/// Adaptive neutral desktop palette inspired by macOS Aqua / Dark Aqua and native IDEs.
#[derive(Clone, Copy, Debug)]
pub struct NativePalette {
    pub is_dark: bool,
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
    pub ghost_active: Hsla,
    pub segment_track: Hsla,
    pub segment_active_bg: Hsla,
    pub segment_active_border: Hsla,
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
    pub warning: Hsla,
    pub warning_tint: Hsla,
    pub danger: Hsla,
    pub danger_tint: Hsla,
    pub purple: Hsla,
    pub purple_tint: Hsla,
}

impl NativePalette {
    pub fn for_mode(is_dark: bool) -> Self {
        if is_dark { Self::dark() } else { Self::light() }
    }

    pub fn dark() -> Self {
        Self {
            is_dark: true,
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
            ghost_active: rgba(0xffffff1a).into(),
            segment_track: rgba(0x00000038).into(),
            segment_active_bg: rgb(0x3b3b44).into(),
            segment_active_border: rgba(0xffffff18).into(),
            fg: rgb(0xe8e8ed).into(),
            fg_secondary: rgb(0xb8b8c2).into(),
            fg_muted: rgb(0x8e8e98).into(),
            accent: rgb(0x0a84ff).into(),
            accent_hover: rgb(0x2893ff).into(),
            accent_active: rgb(0x0071e3).into(),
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
    }

    pub fn light() -> Self {
        Self {
            is_dark: false,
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
            ghost_active: rgba(0x00000014).into(),
            segment_track: rgba(0x0000000d).into(),
            segment_active_bg: rgb(0xffffff).into(),
            segment_active_border: rgba(0x00000014).into(),
            fg: rgb(0x1d1d1f).into(),
            fg_secondary: rgb(0x48484a).into(),
            fg_muted: rgb(0x6e6e73).into(),
            accent: rgb(0x007aff).into(),
            accent_hover: rgb(0x006ae0).into(),
            accent_active: rgb(0x005cc5).into(),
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

/// Editor color palette harmonized with [`NativePalette`] so the editor canvas and gutter
/// sit seamlessly inside the native window chrome.
pub fn native_editor_theme(is_dark: bool) -> EditorTheme {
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

/// Adaptive rich-document accent colors for Typst/Markdown live-preview examples.
#[derive(Clone, Copy, Debug)]
pub struct DocumentColors {
    pub h1: Hsla,
    pub h2: Hsla,
    pub quote_fg: Hsla,
    pub quote_border: Hsla,
    pub code_fg: Hsla,
    pub code_bg: Hsla,
    pub code_fence_fg: Hsla,
    pub code_block_bg: Hsla,
    pub big_fg: Hsla,
    pub small_fg: Hsla,
    pub done_fg: Hsla,
    pub flashcard_source_bg: Hsla,
    pub flashcard_source_border: Hsla,
    pub rust_comment: Hsla,
    pub rust_string: Hsla,
    pub rust_keyword: Hsla,
    pub rust_type: Hsla,
}

impl DocumentColors {
    pub fn for_mode(is_dark: bool) -> Self {
        if is_dark {
            Self {
                h1: rgb(0x64b5ff).into(),
                h2: rgb(0x6ee7b7).into(),
                quote_fg: rgb(0xa1a1aa).into(),
                quote_border: rgb(0xbf5af2).into(),
                code_fg: rgb(0xf6c177).into(),
                code_bg: rgba(0xffffff12).into(),
                code_fence_fg: rgb(0x71717a).into(),
                code_block_bg: rgba(0x00000033).into(),
                big_fg: rgb(0xff6b81).into(),
                small_fg: rgb(0x5eead4).into(),
                done_fg: rgb(0x71717a).into(),
                flashcard_source_bg: rgba(0xbf5af216).into(),
                flashcard_source_border: rgb(0xbf5af2).into(),
                rust_comment: rgb(0x71717a).into(),
                rust_string: rgb(0x86efac).into(),
                rust_keyword: rgb(0xc084fc).into(),
                rust_type: rgb(0xfcd34d).into(),
            }
        } else {
            Self {
                h1: rgb(0x005cc5).into(),
                h2: rgb(0x16794c).into(),
                quote_fg: rgb(0x52525b).into(),
                quote_border: rgb(0x7c3aed).into(),
                code_fg: rgb(0x9a3412).into(),
                code_bg: rgba(0x0000000c).into(),
                code_fence_fg: rgb(0x71717a).into(),
                code_block_bg: rgb(0xf6f6f8).into(),
                big_fg: rgb(0xcf222e).into(),
                small_fg: rgb(0x0f766e).into(),
                done_fg: rgb(0x8e8e98).into(),
                flashcard_source_bg: rgba(0x7c3aed10).into(),
                flashcard_source_border: rgb(0x7c3aed).into(),
                rust_comment: rgb(0x71717a).into(),
                rust_string: rgb(0x0a3069).into(),
                rust_keyword: rgb(0xcf222e).into(),
                rust_type: rgb(0x953800).into(),
            }
        }
    }
}

/// Top-level native application frame (system UI font, titlebar, editor body, optional status bar).
pub fn window_shell(
    palette: NativePalette,
    titlebar: impl IntoElement,
    body: impl IntoElement,
    status_bar: Option<AnyElement>,
) -> Div {
    let mut root = div()
        .flex()
        .flex_col()
        .size_full()
        .bg(palette.window_bg)
        .font_family(UI_FONT)
        .text_color(palette.fg)
        .child(titlebar)
        .child(div().flex_1().w_full().min_h(px(0.0)).child(body));

    if let Some(bar) = status_bar {
        root = root.child(bar);
    }
    root
}

/// Unified 38px macOS-style titlebar & toolbar with native window-drag hit region.
pub fn unified_titlebar(
    palette: NativePalette,
    left: impl IntoElement,
    right: impl IntoElement,
) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .h(TITLEBAR_HEIGHT)
        .pl(titlebar_left_inset())
        .pr(px(12.0))
        .bg(palette.titlebar_bg)
        .border_b_1()
        .border_color(palette.border)
        .window_control_area(WindowControlArea::Drag)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(left),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(right),
        )
}

/// Native window title + optional subtle secondary descriptor.
pub fn window_title(
    palette: NativePalette,
    title: impl Into<SharedString>,
    subtitle: Option<&str>,
) -> Div {
    let mut row = div().flex().flex_row().items_center().gap(px(7.0)).child(
        div()
            .text_size(px(13.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(palette.fg)
            .child(title.into()),
    );

    if let Some(sub) = subtitle {
        row = row
            .child(div().w(px(1.0)).h(px(12.0)).bg(palette.border))
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(palette.fg_muted)
                    .child(sub.to_owned()),
            );
    }
    row
}

/// Subtle vertical hairline divider between toolbar button groups.
pub fn toolbar_divider(palette: NativePalette) -> Div {
    div().w(px(1.0)).h(px(14.0)).mx(px(2.0)).bg(palette.border)
}

/// Tactile native toolbar button (`24px` height, hairline border, hover & press feedback).
pub fn toolbar_button<F>(
    id: impl Into<ElementId>,
    palette: NativePalette,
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
        .bg(palette.control_bg)
        .border_1()
        .border_color(palette.control_border)
        .shadow_2xs()
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.fg)
        .cursor_pointer()
        .hover(move |s| s.bg(palette.control_hover))
        .active(move |s| s.bg(palette.control_active))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(label.into())
}

/// Toggleable native toolbar button that reflects active state with a subtle accent tint.
pub fn toolbar_toggle<F>(
    id: impl Into<ElementId>,
    palette: NativePalette,
    label: impl Into<SharedString>,
    is_active: bool,
    on_click: F,
) -> Stateful<Div>
where
    F: Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
{
    let bg = if is_active {
        palette.accent_tint
    } else {
        palette.control_bg
    };
    let border = if is_active {
        palette.accent
    } else {
        palette.control_border
    };
    let fg = if is_active {
        palette.accent_text
    } else {
        palette.fg
    };
    let hover_bg = if is_active {
        palette.accent_tint
    } else {
        palette.control_hover
    };

    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .h(px(24.0))
        .px(px(9.0))
        .rounded(px(6.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(palette.control_active))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(label.into())
}

/// Toolbar button with a semantic colored indicator dot and numeric badge (e.g., Diagnostics).
pub fn toolbar_status_button<F>(
    id: impl Into<ElementId>,
    palette: NativePalette,
    label: impl Into<SharedString>,
    count: usize,
    tone: Tone,
    on_click: F,
) -> Stateful<Div>
where
    F: Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
{
    let (dot_color, badge_bg, badge_fg) = match tone {
        Tone::Neutral => (palette.fg_muted, palette.ghost_hover, palette.fg_muted),
        Tone::Accent => (palette.accent, palette.accent_tint, palette.accent_text),
        Tone::Success => (palette.success, palette.success_tint, palette.success),
        Tone::Warning => (palette.warning, palette.warning_tint, palette.warning),
        Tone::Danger => (palette.danger, palette.danger_tint, palette.danger),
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
        .bg(palette.control_bg)
        .border_1()
        .border_color(palette.control_border)
        .shadow_2xs()
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.fg)
        .cursor_pointer()
        .hover(move |s| s.bg(palette.control_hover))
        .active(move |s| s.bg(palette.control_active))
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
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(badge_fg)
                .child(count.to_string()),
        )
}

/// Recessed native macOS segmented control track holding mutually exclusive options.
pub fn segmented_control(
    palette: NativePalette,
    items: impl IntoIterator<Item = AnyElement>,
) -> Div {
    let mut track = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .h(px(24.0))
        .p(px(2.0))
        .rounded(px(6.5))
        .bg(palette.segment_track);
    for item in items {
        track = track.child(item);
    }
    track
}

/// Individual option inside [`segmented_control`].
pub fn segment_item<F>(
    id: impl Into<ElementId>,
    palette: NativePalette,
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
        .px(px(9.0))
        .rounded(px(4.5))
        .text_size(px(11.5))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if active {
            palette.fg
        } else {
            palette.fg_secondary
        })
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, on_click);

    if active {
        el = el
            .bg(palette.segment_active_bg)
            .border_1()
            .border_color(palette.segment_active_border)
            .shadow_2xs();
    } else {
        el = el.hover(move |s| s.text_color(palette.fg).bg(palette.ghost_hover));
    }

    el.child(label.into()).into_any_element()
}

/// Compact 24px native status bar with clean hairline dividers between metrics and hints.
pub fn status_bar(
    palette: NativePalette,
    left_items: impl IntoIterator<Item = String>,
    right_items: impl IntoIterator<Item = &'static str>,
) -> AnyElement {
    let mut left = div().flex().flex_row().items_center().gap(px(10.0));
    for (idx, item) in left_items.into_iter().enumerate() {
        if idx > 0 {
            left = left.child(div().w(px(1.0)).h(px(10.0)).bg(palette.border));
        }
        left = left.child(div().child(item));
    }

    let mut right = div().flex().flex_row().items_center().gap(px(10.0));
    for (idx, hint) in right_items.into_iter().enumerate() {
        if idx > 0 {
            right = right.child(div().w(px(1.0)).h(px(10.0)).bg(palette.border));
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
        .bg(palette.status_bg)
        .border_t_1()
        .border_color(palette.border)
        .text_size(px(11.0))
        .text_color(palette.fg_muted)
        .child(left)
        .child(right)
        .into_any_element()
}

/// Native-styled inline checkbox widget for `typst_studio`.
pub fn checkbox_widget_view<F>(checked: bool, is_dark: bool, on_toggle: F) -> AnyElement
where
    F: Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
{
    let p = NativePalette::for_mode(is_dark);
    let (bg, border, fg, mark) = if checked {
        (p.accent, p.accent, p.accent_fg, "✓")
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

/// Native-styled flippable flashcard block widget for `typst_studio`.
pub fn flashcard_widget_view<FFlip, FEdit>(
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
        .font_family(UI_FONT)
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
                                .font_weight(FontWeight::SEMIBOLD)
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
                .font_weight(FontWeight::SEMIBOLD)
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

/// Native-styled docked bottom Study Deck bar for `typst_studio`.
pub fn study_deck_panel_view<F>(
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
        .font_family(UI_FONT)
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
                .child(format!(
                    "/ Slash Menu  ·  {} Find  ·  {} Multi-cursor",
                    shortcut("⌘F", "Ctrl+F"),
                    shortcut("⌘D", "Ctrl+D"),
                )),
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
                .child("Flip All Cards"),
        )
        .into_any_element()
}
