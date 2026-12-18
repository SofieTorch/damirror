//! `damirror-language` & `damirror-lint` Code IDE Showcase
//!
//! Demonstrates all five official plugin crates working together on top of `damirror`:
//! - `damirror-commands`: `basic_setup()` (editing, navigation, coalescing Undo/Redo)
//! - `damirror-language`:
//!   - Live-swappable `rust_language()` / `typst_language()` syntax highlighting via `Compartment`
//!   - Automatic Catppuccin Mocha (Dark) / GitHub Light syntax palettes
//!   - `bracket_matching()` highlighting matched `()` / `[]` / `{}` pairs (and red unmatched brackets)
//!   - `close_brackets()` auto-closing delimiters, skipping over closers, and paired Backspace
//!   - `code_folding()` clickable `▾`/`▸` gutter chevrons, clickable `⋯ N lines` fold pills, and `Mod+Shift+[` / `]`
//! - `damirror-lint`:
//!   - Live wavy squiggles, hover diagnostic cards with 1-click Quick Fixes, clickable severity gutter,
//!     `F8` / `Shift+F8` navigation, and docked bottom Diagnostics Panel (`Mod+Shift+M`)
//! - `damirror-autocomplete`: keyword & snippet autocomplete (`Ctrl+Space` or typing identifiers)
//! - `damirror-search`: docked Find & Replace bar (`Mod+F`) and multi-cursor Select Next (`Mod+D`)

use damirror::{
    Compartment, CompletionKind, CompletionOption, CompletionResult, Diagnostic, DiagnosticAction,
    Editor, EditorEvent, EditorState, EditorTheme, EditorView, FoldAll, FoldField, LintField,
    OpenSearch, Text, ThemeOverride, ToggleLintPanel, TransactionSpec, UnfoldAll, auto_indent,
    autocomplete_ext, basic_setup, bracket_matching, close_brackets, code_folding,
    completion_source_fn, highlight_selection_matches, lint_ext, linter_fn, placeholder,
    rust_language, scroll_past_end, search_ext, theme_override, typst_language,
};
use gpui::{
    App, AppContext, Bounds, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Render, Styled, Window, WindowBounds, WindowOptions, div, px, rgb,
    size,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DemoLanguage {
    Rust,
    Typst,
}

const RUST_SAMPLE: &str = r#"//! damirror-language IDE Demo — Rust Mode
//! Try:
//!  • Click `▾` in the gutter (or press Mod+Shift+[) to fold functions & structs
//!  • Click the `⋯ N lines` pill (or `▸` in the gutter) to expand
//!  • Place your cursor next to any `(`, `[`, or `{` to highlight its partner
//!  • Type `(`, `[`, `{`, or `"` to auto-close — Backspace deletes empty pairs
//!  • Hover wavy squiggles for Quick-Fix cards, or press Mod+Shift+M / F8 for Diagnostics
//!  • Press Mod+F to search/replace, Mod+D for multi-cursor, Ctrl+Space for completions

use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct TokenMetrics {
    pub total_tokens: usize,
    pub keywords: usize,
    pub comments: usize,
    pub folded_blocks: usize,
}

impl TokenMetrics {
    pub fn summarize(source: &str) -> Self {
        // TODO: add parallel tokenizer benchmark
        let mut counts = HashMap::new();
        for line in source.lines() {
            if line.trim_start().starts_with("//") {
                *counts.entry("comment").or_insert(0usize) += 1;
            } else if line.contains("pub fn") || line.contains("struct") {
                *counts.entry("keyword").or_insert(0usize) += 1;
            }
        }
        Self {
            total_tokens: source.split_whitespace().count(),
            keywords: counts.get("keyword").copied().unwrap_or(0),
            comments: counts.get("comment").copied().unwrap_or(0),
            folded_blocks: 0,
        }
    }

    pub fn format_badge(&self) -> String {
        let first_word = "tokens".split_whitespace().next().unwrap();
        format!(
            "{}={} keywords={} comments={}",
            first_word, self.total_tokens, self.keywords, self.comments
        )
    }
}

pub fn main() {
    let report = TokenMetrics::summarize("pub fn hello() { println!(\"hi\"); }");
    println!("Ready: {}", report.format_badge());
}
"#;

const TYPST_SAMPLE: &str = r##"// damirror-language IDE Demo — Typst Mode
// Switch between Rust & Typst anytime with the toolbar button!

= Modular Editor Architecture <arch>
#set page(margin: 24pt)
#let accent = rgb("#89b4fa")

See @arch for the *four-layer* extension pipeline built in pure Rust.
Inline math like $sum_(i=1)^n x_i^2 = 42$ and `raw spans` stay sharp at any size.

#flashcard(
  q: "How does damirror-language keep core GPUI rendering clean?",
  a: "Syntax tokens live in SyntaxField, bracket matches run in a ViewPlugin, and code folds emit Decoration::replace_block + Gutter::on_click!",
)

#callout(title: "Try Folding This Block")[
  Click the `▾` chevron in the gutter to collapse `#callout(...)` or `#flashcard(...)`,
  then click the `⋯ N lines` badge to unfold it again.
]

```rust
pub fn custom_plugin() -> &'static str {
    "100% public damirror-state + damirror-view APIs"
}
```
"##;

fn demo_linter(doc: &Text) -> Vec<Diagnostic> {
    let src = doc.to_string();
    let mut diags = Vec::new();

    let mut pos = 0;
    while let Some(rel) = src[pos..].find(".unwrap()") {
        let from = pos + rel;
        let to = from + ".unwrap()".len();
        diags.push(
            Diagnostic::warning(from..to, "Avoid `.unwrap()` — prefer `.expect(...)` or `?`")
                .with_source("clippy")
                .with_action(DiagnosticAction::replace(
                    "Replace with .expect(\"non-empty\")",
                    ".expect(\"non-empty\")",
                )),
        );
        pos = to;
    }

    let mut pos = 0;
    while let Some(rel) = src[pos..].find("TODO") {
        let from = pos + rel;
        let to = from + "TODO".len();
        diags.push(
            Diagnostic::info(from..to, "Unresolved TODO comment")
                .with_source("lint")
                .with_action(DiagnosticAction::replace("Mark DONE", "DONE")),
        );
        pos = to;
    }

    let mut pos = 0;
    while let Some(rel) = src[pos..].find("todo!()") {
        let from = pos + rel;
        let to = from + "todo!()".len();
        diags.push(
            Diagnostic::error(from..to, "Unimplemented `todo!()` will panic at runtime")
                .with_source("rustc")
                .with_action(DiagnosticAction::replace("Replace with ()", "()")),
        );
        pos = to;
    }

    diags
}

fn code_completions() -> damirror::Extension {
    let items: &'static [(&'static str, &'static str, &'static str, CompletionKind)] = &[
        (
            "println!",
            "println!(\"{}\", )",
            "Macro",
            CompletionKind::Snippet,
        ),
        (
            "pub fn",
            "pub fn name() {\n    \n}",
            "Function",
            CompletionKind::Snippet,
        ),
        (
            "pub struct",
            "pub struct Name {\n    \n}",
            "Struct",
            CompletionKind::Snippet,
        ),
        (
            "#flashcard",
            "#flashcard(\n  q: \"\",\n  a: \"\",\n)",
            "Typst card",
            CompletionKind::Snippet,
        ),
        (
            "#let",
            "#let name = ",
            "Typst binding",
            CompletionKind::Keyword,
        ),
        ("#set", "#set ", "Typst set rule", CompletionKind::Keyword),
        (
            "EditorState",
            "EditorState",
            "damirror-state",
            CompletionKind::Type,
        ),
        (
            "TransactionSpec",
            "TransactionSpec::new()",
            "damirror-state",
            CompletionKind::Type,
        ),
        (
            "ViewPlugin",
            "ViewPlugin",
            "damirror-view",
            CompletionKind::Type,
        ),
    ];

    completion_source_fn(move |ctx| {
        let info = ctx.doc.line_info_at(ctx.pos);
        let line = ctx.doc.line_text(info.index);
        let local = (ctx.pos - info.from).min(line.len());
        let before = &line[..local];

        let word_start = before
            .rfind(|c: char| !c.is_alphanumeric() && c != '_' && c != '#' && c != '!')
            .map(|i| i + 1)
            .unwrap_or(0);
        let prefix = &before[word_start..];
        if prefix.is_empty() && !ctx.explicit {
            return None;
        }
        if prefix.len() < 2 && !ctx.explicit && !prefix.starts_with('#') {
            return None;
        }

        let lower = prefix.to_ascii_lowercase();
        let options: Vec<CompletionOption> = items
            .iter()
            .filter(|(label, _, _, _)| label.to_ascii_lowercase().starts_with(&lower))
            .map(|(label, apply, detail, kind)| {
                CompletionOption::new(*label)
                    .with_apply(*apply)
                    .with_detail(*detail)
                    .with_kind(*kind)
            })
            .collect();

        if options.is_empty() {
            return None;
        }
        Some(CompletionResult {
            from: info.from + word_start,
            to: ctx.pos,
            options,
        })
    })
}

pub(crate) struct CodeIdeApp {
    pub(crate) editor: Entity<EditorView>,
    pub(crate) lang_compartment: Compartment,
    pub(crate) theme_compartment: Compartment,
    pub(crate) current_lang: DemoLanguage,
    pub(crate) is_dark: bool,
}

impl CodeIdeApp {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let lang_compartment = Compartment::new();
        let theme_compartment = Compartment::new();

        let state = EditorState::create(
            RUST_SAMPLE,
            (
                basic_setup(),
                theme_compartment.of(theme_override(ThemeOverride {
                    font_family: Some("Menlo".into()),
                    font_size: Some(px(14.5)),
                    line_height: Some(px(23.0)),
                    ..Default::default()
                })),
                lang_compartment.of(rust_language()),
                bracket_matching(),
                close_brackets(),
                auto_indent(),
                code_folding(),
                lint_ext(),
                linter_fn(demo_linter),
                autocomplete_ext(),
                code_completions(),
                search_ext(),
                highlight_selection_matches(),
                scroll_past_end(),
                placeholder("Start typing Rust or Typst code…"),
            ),
        );

        let editor = cx.new(|cx| {
            let view = EditorView::new(state, window, cx);
            view.focus(window, cx);
            view
        });

        cx.subscribe(&editor, |_this, _ed, _ev: &EditorEvent, cx| {
            cx.notify();
        })
        .detach();

        Self {
            editor,
            lang_compartment,
            theme_compartment,
            current_lang: DemoLanguage::Rust,
            is_dark: true,
        }
    }

    pub(crate) fn switch_language(
        &mut self,
        lang: DemoLanguage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.current_lang == lang {
            return;
        }
        self.current_lang = lang;
        let (ext, sample) = match lang {
            DemoLanguage::Rust => (rust_language(), RUST_SAMPLE),
            DemoLanguage::Typst => (typst_language(), TYPST_SAMPLE),
        };
        let effect = self.lang_compartment.reconfigure(ext);
        self.editor.update(cx, |ed, cx| {
            let len = ed.state().doc().len_bytes();
            let _ = ed.dispatch(
                TransactionSpec::new()
                    .replace(0..len, sample)
                    .cursor(0)
                    .effect(UnfoldAll)
                    .raw_effect(effect),
                cx,
            );
            ed.focus(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_dark = !self.is_dark;
        let base = if self.is_dark {
            EditorTheme::dark()
        } else {
            EditorTheme::light()
        };
        let ext = (
            damirror::theme(base),
            theme_override(ThemeOverride {
                font_family: Some("Menlo".into()),
                font_size: Some(px(14.5)),
                line_height: Some(px(23.0)),
                ..Default::default()
            }),
        );
        let effect = self.theme_compartment.reconfigure(ext);
        self.editor.update(cx, |ed, cx| {
            let _ = ed.dispatch(TransactionSpec::new().raw_effect(effect), cx);
            ed.focus(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn toggle_fold_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_folds = !self
            .editor
            .read(cx)
            .state()
            .field::<FoldField>()
            .spans()
            .is_empty();
        self.editor.update(cx, |ed, cx| {
            let spec = if has_folds {
                TransactionSpec::new().effect(UnfoldAll)
            } else {
                TransactionSpec::new().effect(FoldAll)
            };
            let _ = ed.dispatch(spec, cx);
            ed.focus(window, cx);
        });
        cx.notify();
    }
}

impl Render for CodeIdeApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.editor.read(cx).state().clone();
        let doc = state.doc();
        let main = state.selection().main();
        let line_idx = doc.line_of_byte(main.head);
        let col = main.head - doc.line_info(line_idx).from + 1;
        let fold_count = state.field::<FoldField>().spans().len();
        let lint_counts = state.field::<LintField>().counts();
        let tokens_count = state
            .try_field::<damirror::SyntaxField>()
            .map(|t| t.len())
            .unwrap_or(0);

        let (chrome_bg, chrome_border, fg, muted, pill_bg, active_bg, active_fg) = if self.is_dark {
            (
                rgb(0x181825),
                rgb(0x313244),
                rgb(0xcdd6f4),
                rgb(0x9399b2),
                rgb(0x262637),
                rgb(0x89b4fa),
                rgb(0x11111b),
            )
        } else {
            (
                rgb(0xf6f8fa),
                rgb(0xd0d7de),
                rgb(0x24292f),
                rgb(0x57606a),
                rgb(0xeaeef2),
                rgb(0x0969da),
                rgb(0xffffff),
            )
        };

        let rust_active = self.current_lang == DemoLanguage::Rust;

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(chrome_bg)
            .text_color(fg)
            // Top IDE toolbar
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(14.0))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(chrome_border)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::BOLD)
                                    .child("damirror-language IDE"),
                            )
                            .child(
                                div()
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .bg(if rust_active { active_bg } else { pill_bg })
                                    .text_color(if rust_active { active_fg } else { fg })
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.switch_language(DemoLanguage::Rust, window, cx);
                                        }),
                                    )
                                    .child("Rust"),
                            )
                            .child(
                                div()
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .bg(if !rust_active { active_bg } else { pill_bg })
                                    .text_color(if !rust_active { active_fg } else { fg })
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.switch_language(DemoLanguage::Typst, window, cx);
                                        }),
                                    )
                                    .child("Typst"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .px(px(9.0))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .bg(pill_bg)
                                    .text_size(px(12.0))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.toggle_fold_all(window, cx);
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
                                    .rounded(px(5.0))
                                    .bg(pill_bg)
                                    .text_size(px(12.0))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _window, cx| {
                                            this.editor.update(cx, |ed, cx| {
                                                let _ = ed.dispatch(
                                                    TransactionSpec::new()
                                                        .effect(ToggleLintPanel),
                                                    cx,
                                                );
                                            });
                                        }),
                                    )
                                    .child(format!("Diagnostics ({})", lint_counts.total())),
                            )
                            .child(
                                div()
                                    .px(px(9.0))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .bg(pill_bg)
                                    .text_size(px(12.0))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _window, cx| {
                                            this.editor.update(cx, |ed, cx| {
                                                let _ = ed.dispatch(
                                                    TransactionSpec::new()
                                                        .effect(OpenSearch(None)),
                                                    cx,
                                                );
                                            });
                                        }),
                                    )
                                    .child("Find (Mod+F)"),
                            )
                            .child(
                                div()
                                    .px(px(9.0))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .bg(pill_bg)
                                    .text_size(px(12.0))
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.toggle_theme(window, cx);
                                        }),
                                    )
                                    .child(if self.is_dark { "Light" } else { "Dark" }),
                            ),
                    ),
            )
            // Main editor
            .child(div().flex_1().w_full().min_h(px(0.0)).child(Editor::new(&self.editor)))
            // Status bar
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(14.0))
                    .py(px(5.0))
                    .border_t_1()
                    .border_color(chrome_border)
                    .text_size(px(11.5))
                    .text_color(muted)
                    .child(format!(
                        "Ln {}, Col {}  •  {} lines  •  {} tokens  •  {} folded  •  {} diagnostics",
                        line_idx + 1,
                        col,
                        doc.len_lines(),
                        tokens_count,
                        fold_count,
                        lint_counts.total()
                    ))
                    .child("Mod+Shift+M Diagnostics  •  F8 Next Issue  •  Mod+Shift+[/] Fold  •  Mod+F Search"),
            )
    }
}

#[allow(dead_code)]
fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1020.0), px(720.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| CodeIdeApp::new(window, cx)),
        )
        .detach();
    });
}
