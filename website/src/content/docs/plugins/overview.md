---
title: Official Plugin Crates
description: Overview of the official plugin crates shipped in the damirror workspace and guidelines for building third-party crates.
---

Every official plugin crate lives in its own Cargo package under `plugins/` (cleanly separated from core crates under `crates/`) and depends strictly on public `damirror-state` / `damirror-view` APIs — proving that third-party crates can achieve the exact same depth of integration.

## `damirror-commands`

Standard text editing, navigation, and coalescing undo/redo:
- `default_keymap()` — character/word/visual-line/page/doc movement, Shift-select, Backspace/Delete/word-delete, clipboard Copy/Cut/Paste, `Mod-a` Select All, `Alt-Up`/`Alt-Down` Move Line, `Shift-Alt-Up`/`Down` Copy Line, `Mod-]`/`Mod-[`/`Shift-Tab` Indent/Dedent, `Mod-/` Toggle Line Comment (configurable via `comment_tokens`), and `Escape` multi-cursor collapse (registered at `Precedence::Low`).
- `history()` / `history_with_config(HistoryConfig)` — `ChangeSet::invert` + 500ms typing coalescing via `ChangeSet::compose` + `Mod-z` / `Mod-Shift-z`.
- Pure command builders (`insert_text_spec`, `delete_backward_spec`, `move_line_up_spec`, `indent_more_spec`, `toggle_line_comment_spec`, `undo_spec`, `redo_spec`, etc.) that work headlessly in unit tests.

## `damirror-autocomplete`

Generic completion and slash-command engine:
- `CompletionSource` trait & `CompletionSourceFacet` — compose multiple independent completion providers.
- `CompletionField` — tracks open menu, anchor range, filtered options, and selected index.
- Dynamic `TooltipFacet` dropdown + `Precedence::High` `autocomplete_keymap()` (`Up`, `Down`, `Enter`, `Tab`, `Escape`, `Ctrl-Space`).

## `damirror-search`

Find & Replace and multi-cursor occurrence selection:
- `SearchField` + `DecorationsFacet` match & active-match highlights.
- Stateful docked Find & Replace bar via `ViewPlugin::panel` (dogfooding single-line `EditorView` inputs with `placeholder(...)`).
- `highlight_selection_matches()` — highlights all other visible occurrences of the currently selected word/text.
- `search_keymap()` (`Mod-f`, `Mod-g`, `Mod-Shift-g`, `Mod-d` Select Next Occurrence, `Escape`).

## `damirror-language`

Parser-agnostic language intelligence (`@codemirror/language` counterpart), 100% pure Rust & WASM-safe:
- `SyntaxProvider`, `HighlightTag`, `HighlightStyle` (built-in Catppuccin Mocha dark & GitHub Light palettes with automatic `ThemeFacet` switching), `SyntaxField`, structured `SyntaxTree` / `SyntaxTreeField` (`syntax_tree(&state)`, `SyntaxTreeBuilder`), and `language_ext()` / `language_fn()`.
- Built-in pure-Rust tokenizers: `rust_language()` and `typst_language()` (live-swappable inside a `Compartment`).
- `bracket_matching()` (`ViewPlugin` highlighting matched `()`/`[]`/`{}` pairs and red unmatched brackets), `close_brackets()` (`TransactionExtender` for auto-close, closer skip-over, and paired Backspace), pluggable `IndentService` / `IndentServiceFacet` (`get_indentation`, `indent_line_spec`), and `auto_indent()` (indentation preservation, block opener indent, `{|}` split, and closing-brace dedent).
- `code_folding()` (`FoldServiceFacet`, `FoldField`, clickable `▾`/`▸` `fold_gutter()`, clickable `⋯ N lines` fold pills via `Decoration::replace_block`, `AtomicRanges` cursor skipping, and `fold_keymap()`).

## `damirror-lint`

Diagnostics, squiggles, hover cards, quick fixes, and docked problem list (`@codemirror/lint` counterpart):
- `Diagnostic`, `Severity` (`Error`, `Warning`, `Info`, `Hint`), and clickable `DiagnosticAction` quick fixes (`DiagnosticAction::replace`, `DiagnosticAction::delete`, or custom transaction builders).
- Dual pull & push architecture: synchronous `LintSource` / `linter_fn(...)` plus external/async `SetDiagnostics` (automatically mapped across edits via `ChangeDesc`, ideal for LSP / `rust-analyzer`).
- Viewport-sliced wavy squiggles (`lint_decorations()`), pointer-hover tooltip cards (`lint_tooltip()` via `HoverTooltipFacet`), clickable severity gutter (`lint_gutter()`), docked bottom Diagnostics Panel (`Mod-Shift-m`), and `F8` / `Shift-F8` navigation.

## Writing Your Own Third-Party Plugin Crate

1. **Pure state / parser plugins:** Depend only on `damirror-state` (zero GPUI compile time, lightning-fast headless tests).
2. **Styling, keymap, gutter, widget, or panel plugins:** Depend on `damirror-state`, `damirror-view`, and `gpui`.
3. **Never hardcode global state:** Store state in a `StateField` (or runtime-keyed `StateFieldKey<T>` for multi-instance fields) or a `ViewPlugin` (for viewport-scoped or persistent GPUI `Entity` state), communicate via typed `StateEffect`s, bind single strokes or multi-stroke key chords (`"Ctrl-k Ctrl-s"`) via `keymap`, intercept clicks/hovers/drops via `on_editor_mouse_down` / `hover_tooltip` / `on_editor_drop`, render text or GPUI `Widget` markers in gutters (`GutterMarker::widget`), and let callers wrap your extension in a `Compartment` for live reconfiguration!
