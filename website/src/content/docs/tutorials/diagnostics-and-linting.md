---
title: "6. Diagnostics & Quick Fixes"
description: Show wavy underlines, hover quick-fix cards, clickable gutter badges, and a docked problems drawer from sync linters or async LSP servers.
---

`damirror-lint` surfaces compiler errors, style warnings, and one-click fixes right inside the editor. It works equally well for fast in-process linters and asynchronous external tools like `rust-analyzer` or a background compiler thread.

## Running a Synchronous Linter With Quick Fixes

Add `lint_ext()` for the UI and plug in a linter closure with `linter_fn`. Attaching a `DiagnosticAction` automatically adds a clickable quick-fix button inside both the hover card and the bottom problems panel:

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

## Pushing Async Diagnostics (LSP / Background Threads)

When diagnostics arrive asynchronously from a language server or worker thread, dispatch `set_diagnostics_spec(...)` into the editor:

```rust
use damirror::{Diagnostic, set_diagnostics_spec};

let spec = set_diagnostics_spec([
    Diagnostic::error(10..15, "mismatched types: expected `u32`, found `&str`")
        .with_source("rustc"),
]);
// view.dispatch(spec, cx);
```

If the user keeps typing before the next language-server update arrives, `damirror-lint` automatically shifts every pushed diagnostic's byte range along with their edits so squiggles stay attached to the right tokens.

## What `lint_ext()` Includes

`lint_ext()` bundles five pieces (each also usable on its own if you want to customize the UI):

- **Wavy underlines** (`lint_decorations()`) — viewport-sliced squiggles and subtle highlights adapted to your dark or light theme.
- **Hover quick-fix cards** (`lint_tooltip()`) — hover over any squiggle to read the message and click a fix button without leaving the editor.
- **Clickable severity gutter** (`lint_gutter()`) — shows the highest severity on each line (`●` error, `▲` warning, `○` info, `◆` hint); clicking jumps straight to the diagnostic and opens the panel.
- **Docked Diagnostics Panel** — lists active issues with line/column numbers and inline fix buttons.
- **Shortcuts** (`lint_keymap()`) — `Mod+Shift+M` toggles the Diagnostics Panel, `F8` jumps to the next issue, and `Shift+F8` jumps to the previous one.
