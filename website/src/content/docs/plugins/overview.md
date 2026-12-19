---
title: Official Plugin Crates
description: What each official plugin crate gives your editor, and how to structure your own third-party plugins.
---

Every official plugin lives in its own crate under `plugins/` and depends strictly on the public APIs of `damirror-state` and `damirror-view`. The five pure-Rust plugins are enabled by default through the top-level `damirror` crate; `damirror-tree-sitter` is opt-in so default builds and WebAssembly stay free of C dependencies.

## `damirror-commands`

The everyday editing behavior users expect in any text editor:
- **Standard navigation & editing** (`default_keymap()`) — Arrow keys, word jumping, visual-line `Home`/`End`, `PageUp`/`PageDown`, `Shift`-selection, `Backspace`/`Delete`, clipboard Cut/Copy/Paste, and `Mod+A` Select All.
- **Line & block productivity** — Move lines up/down (`Alt+Up`/`Down`), duplicate lines (`Shift+Alt+Up`/`Down`), indent/dedent selections (`Mod+]` / `Mod+[` / `Shift+Tab`), and toggle line comments (`Mod+/`, customizable per language with `comment_tokens(...)`).
- **Coalescing Undo & Redo** (`history()`) — Groups continuous typing into smooth undo steps while breaking cleanly on pauses, newlines, and deletions (`Mod+Z` / `Mod+Shift+Z`).
- **Headless command builders** — Pure functions returning `TransactionSpec`s so you can reuse or test editing commands without opening a GPUI window.

## `damirror-language`

Language-aware editing that works with any parser and compiles cleanly to WebAssembly:
- **Syntax highlighting & structured syntax trees** — Plug in any tokenizer or parser (`tree-sitter`, `typst-syntax`, or your own lexer) to populate both semantic highlight tokens and an arena-backed `SyntaxTree` (`syntax_tree(&state)`). Includes built-in pure-Rust `rust_language()` and `typst_language()` with automatic Dark/Light color palettes.
- **Brackets & smart indentation** — `bracket_matching()` highlights matching `()`/`[]`/`{}` pairs (and flags unmatched ones), `close_brackets()` auto-closes pairs and skips over closers, and `auto_indent()` pairs with a pluggable `IndentService` (`get_indentation`, `indent_line_spec`).
- **Clickable code folding** — `code_folding()` adds clickable `▾`/`▸` gutter arrows, clickable `⋯ N lines` fold pills, automatic cursor skipping over folded regions, and folding shortcuts (`Mod+Shift+[/]`).

## `damirror-tree-sitter` *(opt-in)*

Incremental Tree-sitter language support for native desktop builds (compiles C grammars via `cc`, so it is off by default in `damirror`):
- **Any grammar** — Connect any `tree_sitter::Language` and `highlights.scm` via `TreeSitterConfig`, with optional `folds.scm` / AST fold node kinds, indent node kinds, inline injections, and custom capture mappers.
- **Bundled presets** — Feature-gated `rust()`, `json()`, `python()`, and `markdown()` (block + inline injection) extensions.
- **Incremental & async-ready** — Updates the Tree-sitter tree from `ChangeSet`s, re-queries only changed byte ranges, and exposes `TreeSitterSession` for off-UI-thread parsing with `async_language()`.

## `damirror-lint`

Inline feedback for compilers, linters, and language servers:
- **Synchronous or async diagnostics** — Run a fast in-process linter via `linter_fn(...)` or push async diagnostics from an LSP server like `rust-analyzer` via `set_diagnostics_spec(...)` (positions stay aligned across edits automatically).
- **Wavy squiggles & hover quick fixes** — Highlights errors, warnings, info, and hints with wavy underlines; hovering shows a diagnostic card with one-click quick-fix buttons.
- **Severity gutter & problems drawer** — Clickable gutter icons jump straight to the issue, `F8` / `Shift+F8` cycles through diagnostics, and `Mod+Shift+M` toggles a docked bottom Diagnostics Panel.

## `damirror-autocomplete`

Drop-in completion menus and `/` slash commands:
- Register as many independent `completion_source_fn` providers as you like.
- Handles filtering, priority boosting, custom cursor landing offsets, floating dropdown placement, and `Up`/`Down`/`Enter`/`Tab`/`Escape`/`Ctrl+Space` navigation automatically.

## `damirror-search`

Find, replace, and multi-cursor selection:
- **`Mod+F`** opens a docked Find & Replace bar (built with single-line `EditorView` inputs so the search box itself has full IME, copy/paste, and undo).
- Supports case-sensitive and whole-word matching, live match highlights, atomic undoable **Replace All**, and **`Mod+D`** multi-cursor "Select Next Occurrence".
- Includes `highlight_selection_matches()` to subtly highlight every other visible occurrence of the word you currently have selected.

## Writing Your Own Plugin Crate

1. **Pure state or parser plugins** only need `damirror-state` — zero GPUI compile time and instant unit tests.
2. **Visual or interactive plugins** add `damirror-view` and `gpui` for decorations, inline/block widgets, text or widget gutters (`GutterMarker::widget`), single-stroke or chord keymaps (`"Ctrl-k Ctrl-s"`), hover tooltips, and pointer/drop hooks (`on_editor_mouse_down`, `on_editor_drop`).
3. **Keep state inside the editor:** store document-synced data in a `StateField` (or `StateFieldKey<T>` when multiple instances can coexist), communicate with typed `StateEffect`s, and let callers wrap your extension in a `Compartment` so it can be toggled live.
