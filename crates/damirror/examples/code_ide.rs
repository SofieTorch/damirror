//! `damirror-language` & `damirror-lint` Code IDE Showcase
//!
//! Demonstrates all five official plugin crates working together on top of `damirror`:
//! - `damirror-commands`: `basic_setup()` (editing, navigation, coalescing Undo/Redo)
//! - `damirror-language`:
//!   - Live-swappable `rust_language()` / `typst_language()` syntax highlighting via `Compartment`
//!   - `bracket_matching()` highlighting matched `()` / `[]` / `{}` pairs (and red unmatched brackets)
//!   - `close_brackets()` auto-closing delimiters, skipping over closers, and paired Backspace
//!   - `code_folding()` clickable `▾`/`▸` gutter chevrons, clickable `⋯ N lines` fold pills, and `Mod+Shift+[` / `]`
//! - `damirror-lint`:
//!   - Live wavy squiggles, hover diagnostic cards with 1-click Quick Fixes, clickable severity gutter,
//!     `F8` / `Shift+F8` navigation, and docked bottom Diagnostics Panel (`Mod+Shift+M`)
//! - `damirror-autocomplete`: keyword & snippet autocomplete (`Ctrl+Space` or typing identifiers)
//! - `damirror-search`: docked Find & Replace bar (`Mod+F`) and multi-cursor Select Next (`Mod+D`)
//!
//! Native window chrome and toolbar styling live separately in `examples/ui/mod.rs`.

#[path = "ui/mod.rs"]
mod ui;

use std::time::Duration;

use damirror::{
    Compartment, CompletionKind, CompletionOption, CompletionResult, Diagnostic, DiagnosticAction,
    Editor, EditorEvent, EditorState, EditorView, FoldAll, FoldField, ForceLint, IntoExtension,
    LintField, OpenSearch, Text, ThemeOverride, ToggleLintPanel, TransactionSpec, UnfoldAll,
    async_linter_fn, auto_indent, autocomplete_ext, basic_setup, bracket_matching, close_brackets,
    code_folding, completion_source_fn, highlight_selection_matches, lint_ext, placeholder,
    rust_language, scroll_past_end, search_ext, theme, theme_override, typst_language,
};
use gpui::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div, px,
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
// Switch between Rust & Typst anytime with the segmented control!

= Modular Editor Architecture <arch>
#set page(margin: 24pt)
#let accent = rgb("#0a84ff")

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

const MAX_DEMO_DIAGNOSTICS: usize = 500;
const LINT_SCAN_WINDOW_BYTES: usize = 64 * 1024;
const LINT_SCAN_OVERLAP_BYTES: usize = 16;

fn demo_linter(doc: &Text) -> Vec<Diagnostic> {
    let doc_len = doc.len_bytes();
    if doc_len == 0 {
        return Vec::new();
    }

    let mut diags = Vec::new();
    let mut win_start = 0usize;
    let mut min_unwrap = 0usize;
    let mut min_todo = 0usize;
    let mut min_todo_macro = 0usize;

    while win_start < doc_len && diags.len() < MAX_DEMO_DIAGNOSTICS {
        let raw_end = win_start
            .saturating_add(LINT_SCAN_WINDOW_BYTES)
            .saturating_add(LINT_SCAN_OVERLAP_BYTES)
            .min(doc_len);
        let win_end = if raw_end >= doc_len {
            doc_len
        } else {
            doc.floor_char_boundary(raw_end)
        };
        if win_end <= win_start {
            break;
        }
        let chunk = doc.slice_str(win_start..win_end);

        let mut pos = 0usize;
        while diags.len() < MAX_DEMO_DIAGNOSTICS
            && let Some(rel) = chunk[pos..].find(".unwrap()")
        {
            let from = win_start + pos + rel;
            let to = from + ".unwrap()".len();
            if from >= min_unwrap {
                diags.push(
                    Diagnostic::warning(
                        from..to,
                        "Avoid `.unwrap()` — prefer `.expect(...)` or `?`",
                    )
                    .with_source("clippy")
                    .with_action(DiagnosticAction::replace(
                        "Replace with .expect(\"non-empty\")",
                        ".expect(\"non-empty\")",
                    )),
                );
                min_unwrap = to;
            }
            pos += rel + ".unwrap()".len();
        }

        let mut pos = 0usize;
        while diags.len() < MAX_DEMO_DIAGNOSTICS
            && let Some(rel) = chunk[pos..].find("TODO")
        {
            let from = win_start + pos + rel;
            let to = from + "TODO".len();
            if from >= min_todo {
                diags.push(
                    Diagnostic::info(from..to, "Unresolved TODO comment")
                        .with_source("lint")
                        .with_action(DiagnosticAction::replace("Mark DONE", "DONE")),
                );
                min_todo = to;
            }
            pos += rel + "TODO".len();
        }

        let mut pos = 0usize;
        while diags.len() < MAX_DEMO_DIAGNOSTICS
            && let Some(rel) = chunk[pos..].find("todo!()")
        {
            let from = win_start + pos + rel;
            let to = from + "todo!()".len();
            if from >= min_todo_macro {
                diags.push(
                    Diagnostic::error(from..to, "Unimplemented `todo!()` will panic at runtime")
                        .with_source("rustc")
                        .with_action(DiagnosticAction::replace("Replace with ()", "()")),
                );
                min_todo_macro = to;
            }
            pos += rel + "todo!()".len();
        }

        if win_end >= doc_len {
            break;
        }
        let next = doc.floor_char_boundary(win_start.saturating_add(LINT_SCAN_WINDOW_BYTES));
        if next <= win_start {
            break;
        }
        win_start = next;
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
        let (from, prefix) = match ctx
            .match_before(|c: char| c.is_alphanumeric() || c == '_' || c == '#' || c == '!')
        {
            Some(r) => (r.start, ctx.doc.slice_str(r).into_owned()),
            None => (ctx.pos, String::new()),
        };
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
            from,
            to: ctx.pos,
            options,
        })
    })
}

fn ide_theme_ext(is_dark: bool) -> damirror::Extension {
    (
        theme(ui::native_editor_theme(is_dark)),
        theme_override(ThemeOverride {
            font_family: Some("Menlo".into()),
            font_size: Some(px(14.0)),
            line_height: Some(px(22.5)),
            ..Default::default()
        }),
    )
        .into_extension()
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
        let is_dark = ui::is_system_dark(window);

        let state = EditorState::create(
            RUST_SAMPLE,
            (
                basic_setup(),
                theme_compartment.of(ide_theme_ext(is_dark)),
                lang_compartment.of(rust_language()),
                bracket_matching(),
                close_brackets(),
                auto_indent(),
                code_folding(),
                lint_ext(),
                async_linter_fn(Duration::from_millis(250), demo_linter),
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

        cx.subscribe(&editor, |_this, _ed, ev: &EditorEvent, cx| {
            if !matches!(ev, EditorEvent::Hover(_)) {
                cx.notify();
            }
        })
        .detach();

        Self {
            editor,
            lang_compartment,
            theme_compartment,
            current_lang: DemoLanguage::Rust,
            is_dark,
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
                    .effect(ForceLint)
                    .raw_effect(effect),
                cx,
            );
            ed.focus(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_dark = !self.is_dark;
        let effect = self
            .theme_compartment
            .reconfigure(ide_theme_ext(self.is_dark));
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

        let p = ui::NativePalette::for_mode(self.is_dark);
        let rust_active = self.current_lang == DemoLanguage::Rust;
        let diag_tone = if lint_counts.errors > 0 {
            ui::Tone::Danger
        } else if lint_counts.warnings > 0 {
            ui::Tone::Warning
        } else if lint_counts.total() > 0 {
            ui::Tone::Accent
        } else {
            ui::Tone::Success
        };

        let lang_switcher = ui::segmented_control(
            p,
            [
                ui::segment_item(
                    "lang-rust",
                    p,
                    "Rust",
                    rust_active,
                    cx.listener(|this, _, w, cx| this.switch_language(DemoLanguage::Rust, w, cx)),
                ),
                ui::segment_item(
                    "lang-typst",
                    p,
                    "Typst",
                    !rust_active,
                    cx.listener(|this, _, w, cx| this.switch_language(DemoLanguage::Typst, w, cx)),
                ),
            ],
        );

        let titlebar = ui::unified_titlebar(
            p,
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(ui::window_title(p, "damirror IDE", None))
                .child(lang_switcher),
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(ui::toolbar_button(
                    "toggle-fold",
                    p,
                    if fold_count > 0 {
                        "Expand All"
                    } else {
                        "Fold All"
                    },
                    cx.listener(|this, _, w, cx| this.toggle_fold_all(w, cx)),
                ))
                .child(ui::toolbar_status_button(
                    "toggle-lint",
                    p,
                    "Diagnostics",
                    lint_counts.total(),
                    diag_tone,
                    cx.listener(|this, _, _, cx| {
                        this.editor.update(cx, |ed, cx| {
                            let _ = ed.dispatch(TransactionSpec::new().effect(ToggleLintPanel), cx);
                        });
                    }),
                ))
                .child(ui::toolbar_button(
                    "open-search",
                    p,
                    "Find",
                    cx.listener(|this, _, _, cx| {
                        this.editor.update(cx, |ed, cx| {
                            let _ =
                                ed.dispatch(TransactionSpec::new().effect(OpenSearch(None)), cx);
                        });
                    }),
                ))
                .child(ui::toolbar_divider(p))
                .child(ui::toolbar_button(
                    "toggle-theme",
                    p,
                    if self.is_dark { "Light" } else { "Dark" },
                    cx.listener(|this, _, w, cx| this.toggle_theme(w, cx)),
                )),
        );

        let tokens_label = if tokens_count == 0 && doc.len_bytes() > 256 * 1024 {
            "viewport syntax".to_owned()
        } else {
            format!("{tokens_count} tokens")
        };

        let status = ui::status_bar(
            p,
            [
                format!("Ln {}, Col {}", line_idx + 1, col),
                format!("{} lines", doc.len_lines()),
                tokens_label,
                format!("{fold_count} folded"),
                format!("{} diagnostics", lint_counts.total()),
            ],
            [
                ui::shortcut("⌘⇧M Diagnostics", "Ctrl+Shift+M Diagnostics"),
                "F8 Next Issue",
                ui::shortcut("⌘⇧[/] Fold", "Ctrl+Shift+[/] Fold"),
                ui::shortcut("⌘F Find", "Ctrl+F Find"),
            ],
        );

        ui::window_shell(
            p,
            titlebar,
            Editor::new(&self.editor).size_full(),
            Some(status),
        )
    }
}

#[allow(dead_code)]
fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        let options = ui::window_options("damirror IDE", 1020.0, 720.0, cx);
        cx.open_window(options, |window, cx| {
            cx.new(|cx| CodeIdeApp::new(window, cx))
        })
        .detach();
        cx.activate(true);
    });
}
