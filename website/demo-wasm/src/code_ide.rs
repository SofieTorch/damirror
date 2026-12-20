//! Code IDE tab for the live GPUI WebAssembly playground.
//!
//! Showcases all five official `damirror` plugin crates working together:
//! - `damirror-commands`: `basic_setup()`, line move/copy, indent, toggle comment, rectangular select
//! - `damirror-language`: `rust_language()`, `bracket_matching()`, `close_brackets()`, `auto_indent()`, `code_folding()`
//! - `damirror-lint`: live wavy squiggles, hover Quick-Fix cards, clickable severity gutter, docked Diagnostics panel
//! - `damirror-autocomplete`: keyword & snippet completions (`Ctrl+Space` or typing identifiers)
//! - `damirror-search`: docked Find & Replace (`Mod+F`), multi-cursor (`Mod+D`), `highlight_selection_matches()`

use std::time::Duration;

use damirror::{
    Compartment, CompletionKind, CompletionOption, CompletionResult, Diagnostic, DiagnosticAction,
    EditorState, EditorView, Extension, FoldAll, FoldField, OpenSearch, Precedence, Text,
    ThemeOverride, ToggleLintPanel, TransactionSpec, UnfoldAll, async_linter_fn, auto_indent,
    autocomplete_ext, basic_setup, bracket_matching, close_brackets, code_folding,
    completion_source_fn, highlight_selection_matches, lint_ext, placeholder, rust_language,
    scroll_past_end, search_ext, theme_override,
};
use gpui::{AppContext, Context, Entity, Window, px};

use crate::{MONO_FONT, ui};

const CODE_IDE_SAMPLE: &str = r#"//! damirror Code IDE — All 5 Official Plugins Live in Rust + GPUI WebGPU
//! Try: click `▾` to fold • hover squiggles for 1-click Quick Fixes • Mod+F find
//!      Alt+↑/↓ move line • Mod+/ comment • Alt+Drag column select • Ctrl+Space complete

pub struct EditorPipeline {
    pub plugins: usize,
    pub zero_forks: bool,
}

impl EditorPipeline {
    pub fn summary(&self) -> String {
        // TODO: add streaming tree-sitter adapter
        let badge = "damirror ready".split_whitespace().next().unwrap();
        format!("{} ({} plugins, stock GPUI={})", badge, self.plugins, self.zero_forks)
    }

    pub fn verify_strict_boundary(&self) {
        if !self.zero_forks {
            todo!();
        }
    }
}

pub fn main() {
    let ide = EditorPipeline {
        plugins: 5,
        zero_forks: true,
    };
    ide.verify_strict_boundary();
    println!("{}", ide.summary());
}
"#;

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

fn code_completions() -> Extension {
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
            "EditorState",
            "EditorState::create(doc, basic_setup())",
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
        (
            "Diagnostic",
            "Diagnostic::warning(range, \"message\")",
            "damirror-lint",
            CompletionKind::Type,
        ),
    ];

    completion_source_fn(move |ctx| {
        let (from, prefix) =
            match ctx.match_before(|c: char| c.is_alphanumeric() || c == '_' || c == '!') {
                Some(r) => (r.start, ctx.doc.slice_str(r).into_owned()),
                None => (ctx.pos, String::new()),
            };
        if prefix.is_empty() && !ctx.explicit {
            return None;
        }
        if prefix.len() < 2 && !ctx.explicit {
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

pub(crate) struct CodeIdeTab {
    pub editor: Entity<EditorView>,
    palette_slot: Compartment,
}

impl CodeIdeTab {
    pub(crate) fn new<V>(window: &mut Window, cx: &mut Context<V>) -> Self {
        let palette_slot = Compartment::new();

        let state = EditorState::create(
            CODE_IDE_SAMPLE,
            (
                basic_setup(),
                rust_language(),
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
                placeholder("Start typing Rust code…"),
                palette_slot.of(theme_override(ThemeOverride::colors_from(
                    &ui::native_editor_theme(true),
                ))),
                theme_override(
                    ThemeOverride::new()
                        .font_family(MONO_FONT)
                        .font_size(px(14.0))
                        .line_height(px(22.0)),
                )
                .with_precedence(Precedence::High),
            ),
        );

        let editor = cx.new(|cx| EditorView::new(state, window, cx));
        Self {
            editor,
            palette_slot,
        }
    }

    pub(crate) fn set_dark<V>(&self, is_dark: bool, cx: &mut Context<V>) {
        let base = ui::native_editor_theme(is_dark);
        let eff = self
            .palette_slot
            .reconfigure(theme_override(ThemeOverride::colors_from(&base)));
        self.editor.update(cx, |v, cx| {
            let _ = v.dispatch(TransactionSpec::new().raw_effect(eff), cx);
        });
    }

    pub(crate) fn toggle_fold_all<V>(&self, window: &mut Window, cx: &mut Context<V>) {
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
    }

    pub(crate) fn toggle_lint_panel<V>(&self, cx: &mut Context<V>) {
        self.editor.update(cx, |ed, cx| {
            let _ = ed.dispatch(TransactionSpec::new().effect(ToggleLintPanel), cx);
        });
    }

    pub(crate) fn open_search<V>(&self, cx: &mut Context<V>) {
        self.editor.update(cx, |ed, cx| {
            let _ = ed.dispatch(TransactionSpec::new().effect(OpenSearch(None)), cx);
        });
    }
}
