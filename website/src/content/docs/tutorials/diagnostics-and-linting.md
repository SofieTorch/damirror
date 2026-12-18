---
title: "6. Diagnostics & Quick Fixes"
description: Add wavy diagnostic squiggles, hover tooltip cards with clickable quick fixes, severity gutters, and a docked diagnostics panel using damirror-lint.
---

`damirror-lint` is `damirror`'s counterpart to `@codemirror/lint`. It supports both **pull-based** synchronous linters (`LintSource` / `linter_fn`) and **push-based** external/async diagnostics (`SetDiagnostics` — ideal for LSP servers, `rust-analyzer`, or background Typst compilers).

## Adding a Synchronous Linter with Quick Fixes

```rust
use damirror::{
    Diagnostic, DiagnosticAction, EditorState, Text, basic_setup, lint_ext, linter_fn,
};

let state = EditorState::create(
    "let v = items.first().unwrap();\n",
    (
        basic_setup(),
        lint_ext(),
        linter_fn(|doc: &Text| {
            let src = doc.to_string();
            let mut diags = Vec::new();
            let mut pos = 0;
            while let Some(rel) = src[pos..].find(".unwrap()") {
                let from = pos + rel;
                let to = from + ".unwrap()".len();
                diags.push(
                    Diagnostic::warning(from..to, "Avoid `.unwrap()` — prefer `.expect(...)`")
                        .with_source("clippy")
                        .with_action(DiagnosticAction::replace(
                            "Replace with .expect(\"non-empty\")",
                            ".expect(\"non-empty\")",
                        )),
                );
                pos = to;
            }
            diags
        }),
    ),
);
```

## Pushing External / Async Diagnostics (LSP)

When diagnostics arrive asynchronously from a language server or background thread, dispatch `set_diagnostics_spec(...)` (or `SetDiagnostics`):

```rust
use damirror::{Diagnostic, set_diagnostics_spec};

let spec = set_diagnostics_spec([
    Diagnostic::error(10..15, "mismatched types: expected `u32`, found `&str`")
        .with_source("rustc"),
]);
// view.dispatch(spec, cx);
```

`LintField` automatically maps pushed diagnostic ranges across subsequent user edits via `ChangeDesc` until your next `SetDiagnostics` update arrives (or `ClearDiagnostics` clears them).

## Included UI & Shortcuts

`lint_ext()` composes five building blocks (each also usable standalone):

- **`lint_field()`** — `LintField` tracking pull + push diagnostics and dynamically toggling the docked bottom Diagnostics Panel via `PanelFacet`.
- **`lint_decorations()`** — `ViewPlugin` rendering viewport-sliced wavy underlines & subtle tints in theme-adaptive Dark/Light colors.
- **`lint_tooltip()`** — `hover_tooltip(...)` card showing severity, message, source tag, and clickable quick-fix buttons when hovering over a squiggle.
- **`lint_gutter()`** — clickable gutter column (`●` error, `▲` warning, `○` info, `◆` hint) that jumps to the diagnostic and opens the panel.
- **`lint_keymap()`** — `Mod-Shift-m` (toggle Diagnostics Panel), `F8` / `Alt-F8` (next diagnostic), and `Shift-F8` (previous diagnostic).
