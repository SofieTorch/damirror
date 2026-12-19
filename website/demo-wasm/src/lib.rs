//! Live GPUI 0.3 WebAssembly tabbed playground for the `damirror` documentation homepage.
//!
//! Switches live between:
//! - **Code IDE** (all 5 official plugin crates: syntax highlighting, bracket matching,
//!   auto-closing/auto-indent, clickable code folding, live diagnostics + Quick Fixes,
//!   autocomplete, Find & Replace, selection match highlights, rectangular selection)
//! - **Typst Studio** (Obsidian-like rich live preview, mixed inline font sizes on a
//!   shared baseline, clickable checkboxes, and flippable GPUI flashcard widgets)
//!
//! Native-style toolbar, segmented controls, and card styling live separately in `src/ui.rs`.

mod code_ide;
mod typst_studio;
mod ui;

use std::borrow::Cow;

use damirror::{Editor, EditorEvent, FoldField, LintField, SyntaxField};
use gpui::{
    App, AppContext, Context, IntoElement, ParentElement, Render, Styled, Window, WindowOptions,
    div, px,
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
        let p = ui::NativePalette::for_mode(self.is_dark);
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

        let tab_switcher = ui::segmented_control(
            p,
            [
                ui::segment_item(
                    "tab-code",
                    p,
                    "Code IDE (Rust)",
                    is_code_tab,
                    cx.listener(|this, _, w, cx| this.switch_tab(DemoTab::CodeIde, w, cx)),
                ),
                ui::segment_item(
                    "tab-typst",
                    p,
                    "Typst Studio",
                    !is_code_tab,
                    cx.listener(|this, _, w, cx| this.switch_tab(DemoTab::TypstStudio, w, cx)),
                ),
            ],
        );

        let mut right_actions = div().flex().items_center().gap(px(6.0));
        if is_code_tab {
            let diag_tone = if lint_counts.errors > 0 {
                ui::Tone::Danger
            } else if lint_counts.warnings > 0 {
                ui::Tone::Warning
            } else if lint_counts.total() > 0 {
                ui::Tone::Accent
            } else {
                ui::Tone::Success
            };

            right_actions = right_actions
                .child(ui::toolbar_button(
                    "code-fold",
                    p,
                    if fold_count > 0 {
                        "Expand All"
                    } else {
                        "Fold All"
                    },
                    cx.listener(|this, _, w, cx| {
                        this.code_ide.toggle_fold_all(w, cx);
                        cx.notify();
                    }),
                ))
                .child(ui::toolbar_status_button(
                    "code-lint",
                    p,
                    "Diagnostics",
                    lint_counts.total(),
                    diag_tone,
                    cx.listener(|this, _, _, cx| {
                        this.code_ide.toggle_lint_panel(cx);
                        cx.notify();
                    }),
                ))
                .child(ui::toolbar_button(
                    "code-find",
                    p,
                    "Find",
                    cx.listener(|this, _, _, cx| {
                        this.code_ide.open_search(cx);
                        cx.notify();
                    }),
                ));
        } else {
            right_actions = right_actions
                .child(ui::toolbar_button(
                    "typst-mode",
                    p,
                    if self.typst_studio.live_preview_on {
                        "Raw Source"
                    } else {
                        "Live Preview"
                    },
                    cx.listener(|this, _, _, cx| {
                        this.typst_studio.toggle_live_preview(cx);
                        cx.notify();
                    }),
                ))
                .child(ui::toolbar_button(
                    "typst-find",
                    p,
                    "Find",
                    cx.listener(|this, _, _, cx| {
                        this.typst_studio.open_search(cx);
                        cx.notify();
                    }),
                ));
        }

        right_actions = right_actions
            .child(ui::toolbar_divider(p))
            .child(ui::toolbar_button(
                "toggle-theme",
                p,
                if self.is_dark { "Light" } else { "Dark" },
                cx.listener(|this, _, w, cx| this.toggle_theme(w, cx)),
            ));

        let mut root = div()
            .flex()
            .flex_col()
            .size_full()
            .bg(p.window_bg)
            .font_family(PROSE_FONT)
            .text_color(p.fg)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(38.0))
                    .px(px(12.0))
                    .bg(p.titlebar_bg)
                    .border_b_1()
                    .border_color(p.border)
                    .child(tab_switcher)
                    .child(right_actions),
            )
            .child(div().flex_1().w_full().min_h_0().child(if is_code_tab {
                Editor::new(&self.code_ide.editor).size_full()
            } else {
                Editor::new(&self.typst_studio.editor).size_full()
            }));

        if is_code_tab {
            root = root.child(ui::status_bar(
                p,
                [
                    format!("Ln {}, Col {}", code_line + 1, code_col),
                    format!("{token_count} tokens"),
                    format!("{fold_count} folded"),
                    format!("{} diagnostics", lint_counts.total()),
                ],
                [
                    "Hover squiggles for Quick Fix",
                    "Mod+Shift+M Panel",
                    "F8 Next Issue",
                    "Alt+Drag Column",
                ],
            ));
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
