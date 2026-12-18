//! Live GPUI 0.3 WebAssembly tabbed playground for the `damirror` documentation homepage.
//!
//! Switches live between:
//! - **Code IDE** (all 5 official plugin crates: syntax highlighting, bracket matching,
//!   auto-closing/auto-indent, clickable code folding, live diagnostics + Quick Fixes,
//!   autocomplete, Find & Replace, selection match highlights, rectangular selection)
//! - **Typst Studio** (Obsidian-like rich live preview, mixed inline font sizes on a
//!   shared baseline, clickable checkboxes, and flippable GPUI flashcard widgets)

mod code_ide;
mod typst_studio;

use std::borrow::Cow;

use damirror::{Editor, EditorEvent, FoldField, LintField, SyntaxField};
use gpui::{
    App, AppContext, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Render, Styled, Window, WindowOptions, div, px, rgb, rgba,
};
use wasm_bindgen::prelude::*;

use crate::code_ide::CodeIdeTab;
use crate::typst_studio::TypstStudioTab;

pub(crate) const PROSE_FONT: &str = "Lato";
pub(crate) const MONO_FONT: &str = "JetBrains Mono";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DemoTab {
    CodeIde,
    TypstStudio,
}

struct WebDemoApp {
    active_tab: DemoTab,
    code_ide: CodeIdeTab,
    typst_studio: TypstStudioTab,
    is_dark: bool,
}

impl WebDemoApp {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let code_ide = CodeIdeTab::new(window, cx);
        let typst_studio = TypstStudioTab::new(window, cx);

        let fh = code_ide.editor.read(cx).focus_handle().clone();
        window.focus(&fh, cx);

        cx.subscribe(&code_ide.editor, |_, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::Update(_)) {
                cx.notify();
            }
        })
        .detach();

        cx.subscribe(&typst_studio.editor, |_, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::Update(_)) {
                cx.notify();
            }
        })
        .detach();

        Self {
            active_tab: DemoTab::CodeIde,
            code_ide,
            typst_studio,
            is_dark: true,
        }
    }

    fn switch_tab(&mut self, tab: DemoTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_tab == tab {
            return;
        }
        self.active_tab = tab;
        let fh = match tab {
            DemoTab::CodeIde => self.code_ide.editor.read(cx).focus_handle().clone(),
            DemoTab::TypstStudio => self.typst_studio.editor.read(cx).focus_handle().clone(),
        };
        window.focus(&fh, cx);
        cx.notify();
    }

    fn toggle_theme(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.is_dark = !self.is_dark;
        self.code_ide.set_dark(self.is_dark, cx);
        self.typst_studio.set_dark(self.is_dark, cx);
        cx.notify();
    }
}

impl Render for WebDemoApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (bar_bg, bar_fg, muted, border, pill_bg, tab_track_bg, active_bg, active_fg) =
            if self.is_dark {
                (
                    rgb(0x181825),
                    rgb(0xcdd6f4),
                    rgb(0x9399b2),
                    rgb(0x313244),
                    rgb(0x262637),
                    rgb(0x11111b),
                    rgb(0x89b4fa),
                    rgb(0x11111b),
                )
            } else {
                (
                    rgb(0xf6f8fa),
                    rgb(0x24292f),
                    rgb(0x57606a),
                    rgb(0xd0d7de),
                    rgb(0xeaeef2),
                    rgb(0xe6ebf1),
                    rgb(0x0969da),
                    rgb(0xffffff),
                )
            };

        let is_code_tab = self.active_tab == DemoTab::CodeIde;

        let code_state = self.code_ide.editor.read(cx).state().clone();
        let code_doc = code_state.doc();
        let code_main = code_state.selection().main();
        let code_line = code_doc.line_of_byte(code_main.head);
        let code_col = code_main.head - code_doc.line_info(code_line).from + 1;
        let fold_count = code_state.field::<FoldField>().spans().len();
        let lint_counts = code_state.field::<LintField>().counts();
        let token_count = code_state
            .try_field::<SyntaxField>()
            .map(|t| t.len())
            .unwrap_or(0);

        let mut right_actions = div().flex().items_center().gap(px(6.0));

        if is_code_tab {
            let diag_total = lint_counts.total();
            let diag_bg = if diag_total > 0 {
                if self.is_dark {
                    rgba(0xf9e2af24)
                } else {
                    rgba(0xbf87001f)
                }
            } else {
                pill_bg
            };
            let diag_fg = if diag_total > 0 {
                if self.is_dark {
                    rgb(0xf9e2af)
                } else {
                    rgb(0x9a6700)
                }
            } else {
                bar_fg
            };

            right_actions = right_actions
                .child(
                    div()
                        .px(px(9.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .bg(pill_bg)
                        .border_1()
                        .border_color(border)
                        .text_size(px(12.0))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, w, cx| {
                                this.code_ide.toggle_fold_all(w, cx);
                                cx.notify();
                            }),
                        )
                        .child(if fold_count > 0 {
                            "Expand All"
                        } else {
                            "Fold All"
                        }),
                )
                .child(
                    div()
                        .px(px(9.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .bg(diag_bg)
                        .border_1()
                        .border_color(border)
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(diag_fg)
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.code_ide.toggle_lint_panel(cx);
                                cx.notify();
                            }),
                        )
                        .child(format!("Diagnostics ({diag_total})")),
                )
                .child(
                    div()
                        .px(px(9.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .bg(pill_bg)
                        .border_1()
                        .border_color(border)
                        .text_size(px(12.0))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.code_ide.open_search(cx);
                                cx.notify();
                            }),
                        )
                        .child("Find"),
                );
        } else {
            right_actions = right_actions
                .child(
                    div()
                        .px(px(9.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .bg(pill_bg)
                        .border_1()
                        .border_color(border)
                        .text_size(px(12.0))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.typst_studio.toggle_live_preview(cx);
                                cx.notify();
                            }),
                        )
                        .child(if self.typst_studio.live_preview_on {
                            "Mode: Live Preview"
                        } else {
                            "Mode: Raw Source"
                        }),
                )
                .child(
                    div()
                        .px(px(9.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .bg(pill_bg)
                        .border_1()
                        .border_color(border)
                        .text_size(px(12.0))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.typst_studio.open_search(cx);
                                cx.notify();
                            }),
                        )
                        .child("Find"),
                );
        }

        right_actions = right_actions.child(
            div()
                .px(px(9.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .bg(pill_bg)
                .border_1()
                .border_color(border)
                .text_size(px(12.0))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, w, cx| this.toggle_theme(w, cx)),
                )
                .child(if self.is_dark { "Light" } else { "Dark" }),
        );

        let mut root = div()
            .flex()
            .flex_col()
            .size_full()
            .bg(bar_bg)
            .font_family(PROSE_FONT)
            .text_color(bar_fg)
            // Top playground tab & action bar
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(12.0))
                    .py(px(7.0))
                    .border_b_1()
                    .border_color(border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .p(px(3.0))
                            .rounded(px(8.0))
                            .bg(tab_track_bg)
                            .border_1()
                            .border_color(border)
                            .child(
                                div()
                                    .px(px(11.0))
                                    .py(px(3.0))
                                    .rounded(px(6.0))
                                    .bg(if is_code_tab { active_bg } else { tab_track_bg })
                                    .text_color(if is_code_tab { active_fg } else { bar_fg })
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::BOLD)
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            this.switch_tab(DemoTab::CodeIde, w, cx);
                                        }),
                                    )
                                    .child("Code IDE (Rust)"),
                            )
                            .child(
                                div()
                                    .px(px(11.0))
                                    .py(px(3.0))
                                    .rounded(px(6.0))
                                    .bg(if !is_code_tab {
                                        active_bg
                                    } else {
                                        tab_track_bg
                                    })
                                    .text_color(if !is_code_tab { active_fg } else { bar_fg })
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::BOLD)
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, w, cx| {
                                            this.switch_tab(DemoTab::TypstStudio, w, cx);
                                        }),
                                    )
                                    .child("Typst Studio (Rich)"),
                            ),
                    )
                    .child(right_actions),
            )
            // Active editor instance (both tabs stay mounted in memory preserving edits & undo)
            .child(div().flex_1().w_full().min_h_0().child(if is_code_tab {
                Editor::new(&self.code_ide.editor).size_full()
            } else {
                Editor::new(&self.typst_studio.editor).size_full()
            }));

        if is_code_tab {
            root = root.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(12.0))
                    .py(px(5.0))
                    .border_t_1()
                    .border_color(border)
                    .text_size(px(11.5))
                    .text_color(muted)
                    .child(format!(
                        "Ln {}, Col {}  ·  {} tokens  ·  {} folded  ·  {} diagnostics",
                        code_line + 1,
                        code_col,
                        token_count,
                        fold_count,
                        lint_counts.total()
                    ))
                    .child("Hover squiggles for Quick Fix  ·  Mod+Shift+M Panel  ·  F8 Next Issue  ·  Alt+Drag Column"),
            );
        }

        root
    }
}

#[wasm_bindgen(start)]
pub fn start() {
    gpui_platform::application().run(|cx: &mut App| {
        let _ = cx.text_system().add_fonts(vec![
            Cow::Borrowed(include_bytes!("../fonts/Lato-Regular.ttf").as_slice()),
            Cow::Borrowed(include_bytes!("../fonts/Lato-Bold.ttf").as_slice()),
            Cow::Borrowed(include_bytes!("../fonts/JetBrainsMono-Regular.ttf").as_slice()),
            Cow::Borrowed(include_bytes!("../fonts/JetBrainsMono-Bold.ttf").as_slice()),
        ]);

        cx.open_window(WindowOptions::default(), |window, cx| {
            cx.new(|cx| WebDemoApp::new(window, cx))
        })
        .detach();
        cx.activate(true);
    });
}
