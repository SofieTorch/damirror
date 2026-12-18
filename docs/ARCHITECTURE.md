# `damirror` Architecture

`damirror` is an extensible, CodeMirror 6–inspired text and rich-content editor component for **GPUI** (`gpui 0.3.0+`), written in Rust.

Its goal is to serve as a drop-in GPUI component that can power anything from a plain-text or source-code editor to an Obsidian-style live-preview Typst/Markdown editor with interactive embedded GPUI components (e.g., generated flashcards, math previews, callouts, tables)—without hardcoding any of those features into the core editor.

---

## 1. Core Design Decisions

### Decision 1: CodeMirror 6 Document Model (Flat Rope + Decorations)
Rather than using a ProseMirror-style schema-enforced node tree, `damirror` uses **CodeMirror 6’s architecture**:
- **Source of truth:** A flat, immutable plain-text `Rope` (`ropey::Rope`), indexed by `usize` UTF-8 byte offsets.
- **Richness & structure:** Layered purely via plugins emitting syntax trees and **Decorations** (`Mark`, `Line`, `Widget`, `Replace`) plus `AtomicRanges`.
- **Why:**
  - Plain-text files (Typst, Markdown, Rust, JSON) remain 100% lossless and git-friendly on disk.
  - Multi-cursor editing, undo/redo, diffs, and position mapping across edits are dramatically simpler and faster on a flat `ChangeSet` than on structural tree steps.
  - Obsidian-style live preview (e.g., hiding `= ` on unfocused Typst headings, or replacing a `#flashcard(...)` syntax block with an interactive GPUI `FlashcardView` when the cursor leaves it) works naturally while seamlessly revealing raw source when the cursor enters.

### Decision 2: Stock GPUI Compatibility (No Forked/Vendored GPUI)
Unlike standalone apps such as `quiet-md` (which vendor and patch GPUI for mixed-height wrapped rows and font edge cases), `damirror` is a **reusable library crate** that must plug cleanly into any application using stock `gpui`.
- See [RENDERING_AND_CURSOR.md](./RENDERING_AND_CURSOR.md) for how `damirror-view` achieves variable line heights, mixed inline font sizes, and interactive inline/block GPUI widgets using only stock `gpui 0.3.0` primitives.

### Decision 3: Strict Separation of Headless State and GPUI View
Following both CodeMirror 6 (`@codemirror/state` vs `@codemirror/view`) and `quiet-md` (`crates/core` vs UI), the core state/plugin engine has **zero dependency on GPUI**:
- Headless unit tests compile and run in sub-seconds without building GPUI.
- Pure plugins (undo/redo history, commands, keymaps, syntax parsers, linters, search state) only depend on `damirror-state`.
- `EditorState` is cheaply cloneable (`Arc`-backed) and `Send + Sync`, allowing async background tasks (Tree-sitter, `typst-syntax`, LSP) to work off the UI thread and dispatch transactions back safely.

### Decision 4: CodeMirror 6–Style GPUI Host API
The host application owns a long-lived `Entity<EditorView>` (the direct counterpart to CodeMirror’s `EditorView` instance), interacts with it via `view.dispatch(tr, cx)` / `view.state()`, and mounts it declaratively inside `Render::render` either directly (`.child(self.editor.clone())`) or via a thin `Styled` wrapper (`Editor::new(&self.editor).size_full()`).

---

## 2. Workspace Crate Layout

`damirror` follows CodeMirror 6’s modular `@codemirror/*` split:

```text
damirror/
├── Cargo.toml                     # Workspace root
├── docs/                          # Architecture & design documentation
├── website/                       # Astro + Starlight developer docs & tutorials site
├── crates/                        # Core editor crates
│   ├── damirror-state/            # Pure Rust (NO gpui) — @codemirror/state counterpart:
│   │                              # Text/Rope, ChangeSet, EditorSelection (with goal_x),
│   │                              # RangeSet, Facet, StateField, StateEffect, Compartment,
│   │                              # Extension, Transaction, EditorState
│   ├── damirror-view/             # GPUI 0.3 engine & extension points — @codemirror/view:
│   │                              # EditorView (Entity), Editor (Styled wrapper), EditorElement,
│   │                              # HeightMap, VisualRow, LaidOutLine (Uniform + Rich),
│   │                              # LineProjection, BlockPlan, Decoration/Widget -> AnyElement,
│   │                              # ThemeFacet/ThemeOverride, KeymapFacet, ViewPlugin,
│   │                              # GutterFacet, PanelFacet, TooltipFacet, ClickAddsSelectionFacet
│   └── damirror/                  # Facade crate: re-exports core + feature-gated official
│                                  # plugins (`commands`, `autocomplete`, `search`) + `basic_setup()`,
│                                  # runnable `examples/`, and headless CoreText/GPUI `tests/`
└── plugins/                       # Official plugin crates (strictly public core APIs only)
    ├── damirror-commands/         # Standard commands, default_keymap(), coalescing history()
    ├── damirror-autocomplete/     # CompletionSourceFacet, CompletionField, TooltipFacet dropdown
    ├── damirror-search/           # Find & Replace bar, match highlights, Mod+D multi-cursor
    └── damirror-language/         # (Planned) Parser-agnostic syntax StateField & code folding
```

> **Boundary rules:**
> 1. `damirror-state` has **zero GPUI dependency** — it only owns immutable text, changes, selections, generic `RangeSet<T>`, and the typed `Facet` / `StateField` / `Extension` / `Transaction` system.
> 2. `damirror-view` owns the GPUI rendering engine and **extension points** (`DecorationsFacet`, `KeymapFacet`, `GutterFacet`, `ViewPlugin`, `ThemeFacet`, `EditorView` cursor methods) — never hardcoded keybindings or syntax rules.
> 3. `damirror-commands` (and all future plugin crates) depends **only** on the public APIs of `damirror-state` and `damirror-view`, proving at compile time that third-party plugins need zero internal backdoors.

---

## 3. Unidirectional Data Flow

Every change in `damirror`—typing, IME composition, mouse selection, undo, theme switching, or background syntax parsing—follows one unidirectional cycle:

```text
User Input / Keymap / Host App / Async Task
                    │
                    ▼
           TransactionSpec
   (changes, selection, effects, annotations)
                    │
                    ▼
    EditorState::update(spec) -> Transaction
     1. Run TransactionFilter facets (may drop/modify)
     2. Run TransactionExtender facets (may append specs)
     3. Apply ChangeSet to Rope & map Selection
     4. Reconfigure Compartments (if reconfigure effect)
     5. Update StateFields in topological dependency order
     6. Recompute affected Facet outputs
                    │
                    ▼
        EditorView::dispatch(tr, cx)
     1. Swap `self.state = tr.new_state`
     2. Notify ViewPlugins (`ViewPlugin::update(&ViewUpdate, window, cx)`)
     3. Notify UpdateListener facets & emit GPUI `EditorEvent`
     4. Invalidate affected lines in Layout / HeightMap cache
     5. `cx.notify()` -> GPUI render cycle
                    │
                    ▼
    EditorElement (request_layout -> prepaint -> paint)
     1. Query DecorationsFacet for visible viewport range
     2. Shape visible lines & lay out visible AnyElement widgets in `prepaint`
     3. Cache exact line/widget bounds on EditorView for hit-testing & IME
     4. Paint backgrounds -> selections -> text -> widgets -> carets in `paint`
```

---

## 4. How an Obsidian-Like Typst Editor Builds on Top

To validate that core stays completely generic, here is how a downstream Typst + Flashcard + Code app is composed strictly as plugins:

| Feature | Plugin Mechanism Used |
| :--- | :--- |
| Typst AST (`typst-syntax`) | `StateField` updating syntax tree on `tr.doc_changed()` |
| Heading sizes & block spacing | `Decoration::Line` (`font_size`, `line_height`, padding) |
| Hide `= ` / `*` when unfocused | `ViewPlugin` checking `state.selection` + emitting `Decoration::Replace { widget: None }` + `AtomicRangesFacet` |
| Embedded code block highlighting | `StateField` (Tree-sitter on fenced code spans) -> `Decoration::Mark` |
| Interactive Flashcards from syntax | `Decoration::Widget { block: true }` or `Decoration::Replace { block: true }` returning an interactive GPUI `Entity<FlashcardView>` as `AnyElement` |
| Inline math / chips | `Decoration::Replace` with inline `Widget` -> rendered via `LaidOutLine::Rich` |
| Slash command / autocomplete menu | `ViewPlugin` + `TooltipFacet` anchored to caret coordinates |

---

## 5. Related Documents

- [PLUGIN_SYSTEM.md](./PLUGIN_SYSTEM.md) — Core Rust traits (`StateField`, `Facet`, `Extension`, `Compartment`, `Decoration`, `ViewPlugin`) and GPUI host API
- [RENDERING_AND_CURSOR.md](./RENDERING_AND_CURSOR.md) — Coordinate spaces, `HeightMap`, `LaidOutLine` dual-path layout on GPUI 0.3, cursor edge cases, and IME
- [ROADMAP.md](./ROADMAP.md) — Phased implementation plan and exit criteria
