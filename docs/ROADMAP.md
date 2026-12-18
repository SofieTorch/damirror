# `damirror` Implementation Roadmap

This roadmap uses thin vertical slices so we reach a real, typable GPUI editor quickly and prove the plugin architecture before layering on rich inline layout and widgets.

---

## Phase 1: Headless State & Plugin Engine (`damirror-state`) — Completed
**Goal:** Build the entire CodeMirror 6–inspired state/extension engine in pure Rust (zero GPUI dependency) with fast, comprehensive unit tests.

- [x] Convert root `Cargo.toml` into a Cargo workspace (`crates/damirror-state`, `crates/damirror-view`, `crates/damirror`).
- [x] `Text`: `ropey::Rope` wrapper with line lookups, grapheme stepping, and UTF-8 ↔ UTF-16 conversion.
- [x] `ChangeSet` & `ChangeDesc`: normalize, `apply`, `invert`, `compose`, `map_pos`.
- [x] `SelectionRange` (with `Affinity`) & `EditorSelection` (multi-cursor, normalization, mapping).
- [x] `RangeSet<T>`: sorted range storage with viewport range query (`iter_between`) and `map(&ChangeDesc)`.
- [x] `StateEffect`, `StateField`, `Facet` (with `Precedence` and dynamic field providers), `Compartment`, `Extension`.
- [x] `TransactionSpec`, `Transaction`, `TransactionFilterFacet`, `TransactionExtenderFacet`, `EditorState`.
- [x] Pure-Rust proof-of-concept **History (Undo/Redo)** plugin written solely against the public `damirror-state` API.

**Exit criterion:** `cargo test -p damirror-state` passes full test coverage for edits, position mapping, facet precedence, dynamic field→facet providers, transaction filters, compartment reconfiguration, and undo/redo.

---

## Phase 2: Working GPUI Text Editor (`damirror-view` MVP) — Completed
**Goal:** Embed a smooth, native, typable `damirror` component inside a GPUI `0.3.0` window.

- [x] `EditorView` (`Entity`) + `Editor` (`Styled` wrapper) + `EventEmitter<EditorEvent>` + `FocusHandle`.
- [x] `EditorElement` custom GPUI `Element` (`request_layout` → `prepaint` → `paint`) with `LayoutSnapshot` cache.
- [x] `HeightMap` + virtualized vertical scrolling (handles 100k+ lines smoothly).
- [x] `LaidOutLine::Uniform` via GPUI `WindowTextSystem::shape_text` (`WrappedLine`), supporting per-line `font_size` / `line_height`.
- [x] Selection rendering, blinking caret, mouse click / double-click / triple-click / drag selection.
- [x] `EntityInputHandler` + `ElementInputHandler` (typing, backspace/delete, UTF-16 conversion, IME marked text + `bounds_for_range`).
- [x] Built-in navigation & editing commands (grapheme arrows, `goal_x` Up/Down, word jump, Home/End with wrap affinity, Shift-select, clipboard Copy/Cut/Paste).
- [x] Runnable `crates/damirror/examples/basic.rs` GPUI app.

**Exit criterion:** Open `examples/basic.rs`, type with native OS/CJK IME, drag-select, move cursors cleanly across wrapped lines and emojis, and scroll a large file smoothly.

---

## Phase 3: Prove the Plugin Pipeline — Completed
**Goal:** Wire the GPUI view extension points, extract `damirror-commands`, and build real plugins **strictly through the public API** (zero special-casing inside `EditorView`).

- [x] `DecorationsFacet` (`Decoration::Mark` → `TextRun` styling, `Decoration::Line` → per-line `font_size` / `line_height` / padding / background / border).
- [x] Layered `ThemeOverride` / `ThemeFacet` merging, `KeymapFacet`, `UpdateListenerFacet`, `ViewPlugin` lifecycle (`Viewport` + dynamic `Compartment` reconciliation), and `GutterFacet`.
- [x] Extracted standalone **`plugins/damirror-commands`** crate (`editing`, `default_keymap()`, coalescing `history()` Undo/Redo) depending strictly on public `damirror-state` + `damirror-view` APIs, and wired `basic_setup()` into the `damirror` facade crate (`commands` feature enabled by default).
- [x] Built real showcase plugins using **only** the public API:
  1. **Undo / Redo (`damirror_commands::history`)** (`StateField` + `ChangeSet::invert` + typing coalescing via `ChangeSet::compose` + `KeymapFacet`)
  2. **Line Numbers (`damirror_view::line_numbers`)** (`GutterFacet`, live-toggleable via `Compartment`)
  3. **Active-Line Highlight (`damirror_view::highlight_active_line`)** (`ViewPlugin` emitting `Decoration::Line`)
  4. **Typst/Markdown Demo Plugin** (`StateField` → `DecorationsFacet` + custom `Mod-b` keybinding via `KeymapFacet`)
- [x] Automated stress-test suite (500-round `ChangeSet` property fuzzing, 100k-line `HeightMap` splicing, multi-font CoreText geometry invariants across 4 fonts × 2 widths, and scroll-on-Enter regression test).

**Exit criterion:** All 3 plugins compile cleanly as external extensions with zero backdoors into `damirror-view`, and `Compartment` reconfiguration swaps themes/languages live without losing editor state.

---

## Phase 4: Rich Content, Display Projection & Interactive GPUI Widgets — Completed
**Goal:** Unlock Obsidian-style live preview (Typst/Markdown) and interactive embedded GPUI components (e.g., flashcards).

- [x] `display_map` (`LineProjection` for inline `DocumentOffset ↔ DisplayOffset`, `BlockPlan` for multi-line replacements & attached block widgets, and `skip_atomic_ranges` over `AtomicRanges` + `Decoration::Replace`).
- [x] `Decoration::Replace` (inline syntax hiding + multi-line block folding/replacement with `HeightMap` zero-height folded continuation lines).
- [x] `Decoration::Widget` (`Widget` trait returning GPUI `AnyElement`, supporting both `block: true` and `block: false` interactive GPUI components with `InteractiveRegion` click isolation).
- [x] `LaidOutLine::Rich` (mixed inline font sizes with shared typographic baseline alignment & vertically centered inline `AnyElement` widgets packed into variable-height `RichVisualRow`s using stock GPUI `shape_line`).
- [x] `PanelFacet` (top/bottom docked GPUI panels) and `TooltipFacet` (cursor/offset-anchored floating GPUI popups clamped to editor bounds).
- [x] Showcase example [`crates/damirror/examples/typst_studio.rs`](../crates/damirror/examples/typst_studio.rs): Obsidian-like Typst live preview with headings, mixed inline font sizes (`11px`/`17px`/`24px`), clickable inline task checkboxes, flippable interactive `#flashcard(...)` block cards (`StateField` + `StateEffect`), Rust syntax highlighting, bottom `StudyDeckPanel`, and `/` slash-command `TooltipFacet` menu—all on stock `gpui 0.3.0`.

**Exit criterion:** A single document simultaneously renders styled headings, syntax-highlighted code blocks, hidden live-preview markers with clean cursor skipping, inline widgets, and an interactive GPUI block widget—all on stock `gpui 0.3.0`.

---

## Phase 5: Ecosystem & Polish — In Progress
- [x] `damirror` facade crate with feature flags (`commands`, `autocomplete`, `search`, `language`, default enabled) and `basic_setup()` preset.
- [x] Multi-cursor polish (`ClickAddsSelectionFacet` / `Alt+Click` opt-in, `Escape` collapse in `damirror-commands`, `Mod+D` Select Next Occurrence in `damirror-search`).
- [x] Official plugin crates: `damirror-autocomplete` (`CompletionSourceFacet`, floating `TooltipFacet` dropdown, `Up`/`Down`/`Enter`/`Tab`/`Esc`), `damirror-search` (Find & Replace bar dogfooding single-line `EditorView`s, match highlights, `Replace All`, `Mod+D`), and `damirror-language` (parser-agnostic syntax highlighting + built-in Rust/Typst tokenizers, `bracket_matching()`, `close_brackets()`, and clickable `code_folding()`).
- [x] Zero-warning `cargo doc --workspace --no-deps` API docs + Astro + Starlight documentation website ([`website/`](../website/)) with live GPUI WebAssembly homepage demo ([`website/demo-wasm/`](../website/demo-wasm/)).
- [ ] Optional `tree-sitter` / `typst-syntax` grammar adapters on top of `damirror_language::SyntaxProvider`.
- [ ] Per-line `LaidOutLine` cache & `Widget::eq_key` entity caching inside `EditorElement::prepaint`.
