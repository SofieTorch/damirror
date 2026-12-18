# `damirror`

[![Crates.io](https://img.shields.io/crates/v/damirror.svg?include_prereleases)](https://crates.io/crates/damirror)
[![Docs.rs](https://img.shields.io/docsrs/damirror/latest)](https://docs.rs/damirror)
[![Guides & Tutorials](https://img.shields.io/badge/docs-Starlight-89b4fa)](https://sofietorch.github.io/damirror/)
[![CI](https://github.com/SofieTorch/damirror/actions/workflows/ci.yml/badge.svg)](https://github.com/SofieTorch/damirror/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg)](LICENSE-MIT)

An extensible, CodeMirror 6–inspired text & rich-document editor component in Rust for **stock `gpui 0.3.0`** (no GPUI forks).

Supports both code editing (syntax highlighting, gutters, keymaps, coalescing undo/redo) and Obsidian-like live-preview editing (Typst/Markdown syntax hiding, mixed inline font sizes, clickable inline GPUI widgets, interactive block cards, docked panels, and anchored floating tooltips) while keeping plain-text files 100% lossless on disk.

---

## Workspace Crates

### Core (`crates/`)
| Crate | Purpose |
| :--- | :--- |
| [`crates/damirror-state`](crates/damirror-state) | Headless document (`ropey`), `ChangeSet`, `EditorSelection`, `RangeSet`, `StateField`, `Facet`, `StateEffect`, `Compartment`, `Extension` (zero GPUI deps) |
| [`crates/damirror-view`](crates/damirror-view) | GPUI `EditorView` entity, `Editor` styled wrapper, `HeightMap`, `VisualRow` cursor engine, `LaidOutLine` (`Uniform` + `Rich`), `LineProjection`, `BlockPlan`, `ViewPlugin`, `GutterFacet`, `PanelFacet`, `TooltipFacet`, `KeymapFacet`, `ClickAddsSelectionFacet`, IME |
| [`crates/damirror`](crates/damirror) | Facade crate re-exporting core + feature-gated official plugins (`commands`, `autocomplete`, `search`, `language`, `lint` on by default) + `basic_setup()` |

### Official Plugins (`plugins/`)
| Plugin Crate | Purpose |
| :--- | :--- |
| [`plugins/damirror-commands`](plugins/damirror-commands) | Standard editing & navigation commands, `default_keymap()`, and coalescing `history()` Undo/Redo (built strictly on public APIs) |
| [`plugins/damirror-autocomplete`](plugins/damirror-autocomplete) | Pluggable completion & slash-command engine (`CompletionSourceFacet`, `CompletionField`, floating `TooltipFacet` menu, `Up`/`Down`/`Enter`/`Tab`/`Esc`) |
| [`plugins/damirror-search`](plugins/damirror-search) | Find & Replace bar (dogfooding single-line `EditorView`s), match highlights, `Replace All`, and multi-cursor `Mod+D` Select Next Occurrence |
| [`plugins/damirror-language`](plugins/damirror-language) | Parser-agnostic syntax highlighting (`HighlightTag`, `HighlightStyle`, `SyntaxProvider`, built-in Rust & Typst tokenizers), `bracket_matching()`, `close_brackets()`, and clickable `code_folding()` |
| [`plugins/damirror-lint`](plugins/damirror-lint) | Inline diagnostics (`Severity`, `Diagnostic`, `DiagnosticAction` quick fixes), wavy squiggles, hover tooltip cards, clickable severity gutter, `F8` navigation, and docked Diagnostics Panel (`Mod+Shift+M`) |

---

## Prerequisites

- **Rust:** Stable toolchain (`1.100+`, Rust edition `2024`).
- **macOS (`gpui 0.3.0`):** Xcode Metal Toolchain installed for compiling GPUI's Metal shaders:
  ```sh
  xcodebuild -downloadComponent MetalToolchain
  ```

---

## Key Commands

### Run Examples
```sh
# Obsidian-like Typst live preview, mixed font sizes, checkboxes, flashcards, panel & `/` slash menu
cargo run -p damirror --example typst_studio

# Code IDE demo: Rust & Typst syntax highlighting, bracket matching, auto-closing brackets, clickable code folding, live linting/quick-fixes, search & completions
cargo run -p damirror --example code_ide

# Minimal Phase 3 plugin demo (compartments for gutter, fonts, dark/light, Undo/Redo, Mod+B bold)
cargo run -p damirror --example basic
```

### Run Tests
```sh
# Run the full workspace test suite (unit, property stress, CoreText & headless GPUI app tests)
cargo test

# Fast pure-Rust & view unit/property tests only (no GPU window needed)
cargo test -p damirror-state -p damirror-view -p damirror-commands -p damirror-autocomplete -p damirror-search -p damirror-language -p damirror-lint

# Multi-font CoreText cursor/wrap/Rich-layout stress tests (headless GPUI)
cargo test -p damirror --test cursor_navigation

# End-to-end headless GPUI boot & interaction tests for both examples
cargo test -p damirror --test examples_smoke

# Named regression suite locking down every historical bug
cargo test -p damirror --test regressions
```

### Build, Lint & Docs Checks
```sh
# Format & Clippy (matches CI)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings

# Compile-check all crates and examples
cargo check --workspace --examples

# Verify the bare facade builds without default features
cargo check -p damirror --no-default-features --lib

# Generate and open local Rust API documentation
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --open
```

### Publishing (`crates.io` — `0.1.0-alpha.1`)
```sh
# Dry-run workspace packaging
cargo publish --workspace --dry-run

# Authenticate once, then publish all 8 crates in dependency order
cargo login
cargo publish --workspace

# Or trigger automated GitHub Actions release (requires CARGO_REGISTRY_TOKEN secret):
git tag v0.1.0-alpha.1 && git push --tags
```

### Docs Website (Astro + Starlight)
```sh
# Install web dependencies (once)
npm --prefix website install

# Start live local docs server
npm --prefix website run dev

# Build static docs site into website/dist/
npm --prefix website run build
```

---

## Documentation

- [Architecture Overview](docs/ARCHITECTURE.md)
- [Plugin System & Host API](docs/PLUGIN_SYSTEM.md)
- [Rendering, Layout & Cursor Engine](docs/RENDERING_AND_CURSOR.md)
- [Implementation Roadmap](docs/ROADMAP.md)
