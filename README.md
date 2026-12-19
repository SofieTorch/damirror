# `damirror`

[![Crates.io](https://img.shields.io/crates/v/damirror.svg?include_prereleases)](https://crates.io/crates/damirror)
[![Docs.rs](https://img.shields.io/docsrs/damirror/latest)](https://docs.rs/damirror)
[![Documentation](https://img.shields.io/badge/docs-online-89b4fa)](https://sofietorch.github.io/damirror/)
[![CI](https://github.com/SofieTorch/damirror/actions/workflows/ci.yml/badge.svg)](https://github.com/SofieTorch/damirror/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg)](LICENSE-MIT)

A modular text and rich-document editor component in pure Rust for stock [GPUI](https://www.gpui.rs/) (`0.3.0`).

`damirror` separates document state from GPUI rendering so you can compose only the editor features your application needs — from a single-line input or a code editor with syntax highlighting, folding, and diagnostics, to a live-preview notebook with mixed inline font sizes and embedded GPUI widgets. Documents remain plain UTF-8 text on disk regardless of how they are styled on screen.

A live WebAssembly build of the editor is available on the [documentation site](https://sofietorch.github.io/damirror/).

---

## Getting Started

Add `damirror` and `gpui` to `Cargo.toml`:

```toml
[dependencies]
damirror = "0.1.0-alpha.3"
gpui = "0.3.0"
```

Create an `EditorState` with the extensions you want, hold an `Entity<EditorView>` in your GPUI view, and render it with `Editor::new`:

```rust
use damirror::{
    Editor, EditorState, EditorTheme, EditorView,
    auto_indent, basic_setup, bracket_matching, close_brackets,
    code_folding, lint_ext, rust_language, search_ext, theme,
};
use gpui::{AppContext, Context, Entity, IntoElement, Render, Styled, Window};

struct CodePane {
    editor: Entity<EditorView>,
}

impl CodePane {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = EditorState::create(
            "fn main() {\n    println!(\"hello damirror\");\n}\n",
            (
                basic_setup(),      // editing, navigation, undo/redo, line numbers, multi-cursor
                rust_language(),    // Rust highlighting & syntax tree
                bracket_matching(), // matching delimiter highlights
                close_brackets(),   // auto-closing pairs
                auto_indent(),      // indentation on Enter & closing braces
                code_folding(),     // foldable blocks & gutter arrows
                lint_ext(),         // underlines, hover quick fixes & diagnostics panel
                search_ext(),       // Find & Replace, Select Next Occurrence
                theme(EditorTheme::dark()),
            ),
        );

        let editor = cx.new(|cx| EditorView::new(state, window, cx));
        Self { editor }
    }
}

impl Render for CodePane {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        Editor::new(&self.editor).size_full()
    }
}
```

For a minimal single-line input, omit the code plugins and add `placeholder("Find…")` — the same `EditorView` works for both.

---

## Examples

Clone the repository and run the desktop examples locally:

```sh
# Code IDE: Rust & Typst syntax highlighting, folding, diagnostics with quick fixes,
# autocomplete, and Find & Replace
cargo run -p damirror --example code_ide

# Typst Studio: live preview, mixed inline font sizes, clickable checkboxes,
# flippable flashcard widgets, and `/` slash commands
cargo run -p damirror --example typst_studio

# Minimal example showing live theme, font, gutter, and keybinding changes
cargo run -p damirror --example basic
```

On macOS, `gpui 0.3` requires Apple's Metal Toolchain to compile shaders:

```sh
xcodebuild -downloadComponent MetalToolchain
```

---

## Design Overview

`damirror` splits state, rendering, and features into separate layers (an architecture inspired by CodeMirror 6, written from scratch in Rust):

- **Headless state.** Document text (backed by `ropey`), selections, transactions, undo history, and custom plugin state live in `damirror-state` with zero GPUI dependencies, so state logic can be unit-tested without a window.
- **Public plugin boundary.** Default keybindings, undo/redo, search, autocomplete, language support, and linting all live in separate crates that depend only on public APIs. Third-party plugins have the same access as the official ones.
- **Live reconfiguration.** Any extension wrapped in a `Compartment` can be swapped at runtime (switching themes, toggling read-only mode, changing languages) while keeping cursor position, scroll offset, and undo history intact.
- **Mixed plain text and GPUI widgets.** Plugins can style ranges, hide markup when unfocused, embed interactive GPUI elements inline or as full-width blocks, render text or widgets in gutter columns, dock panels above or below the editor, and anchor floating tooltips.
- **Desktop and WebAssembly.** Core crates and default plugins are pure Rust with no web or JavaScript dependencies and compile to `wasm32-unknown-unknown`. Optional C-backed Tree-sitter grammars live in a separate opt-in crate (`damirror-tree-sitter`).

---

## Crates

Most applications only need the top-level `damirror` crate, which enables the official plugins via default Cargo features. Individual crates are also published separately:

### Core
| Crate | Description |
| :--- | :--- |
| [`damirror`](crates/damirror) | Facade crate re-exporting core APIs, `basic_setup()`, and feature-gated plugins. |
| [`damirror-state`](crates/damirror-state) | Headless document, atomic change sets, multi-cursor selections, typed plugin state, and composable configuration. |
| [`damirror-view`](crates/damirror-view) | GPUI editor element, virtualized line layout, soft-wrap cursor navigation, mixed inline font sizes, widgets, gutters, keymaps, pointer hooks, and IME. |

### Official Plugins
| Crate | Description |
| :--- | :--- |
| [`damirror-commands`](plugins/damirror-commands) | Default editing and navigation shortcuts, line moving and commenting, and coalescing undo/redo history. |
| [`damirror-language`](plugins/damirror-language) | Parser-agnostic syntax highlighting and syntax trees, built-in pure-Rust Rust & Typst tokenizers, bracket matching, auto-closing, pluggable indentation, and code folding. |
| [`damirror-tree-sitter`](plugins/damirror-tree-sitter) | Opt-in incremental Tree-sitter support for any grammar, with feature-gated Rust, JSON, Python, and Markdown presets, AST folding, and syntax-aware indentation. |
| [`damirror-lint`](plugins/damirror-lint) | Synchronous and async/LSP diagnostics, wavy underlines, hover quick fixes, severity gutter, and docked problems panel. |
| [`damirror-autocomplete`](plugins/damirror-autocomplete) | Pluggable completion and slash-command popup with keyboard navigation. |
| [`damirror-search`](plugins/damirror-search) | Docked Find & Replace bar, match highlights, selection-match highlights, and multi-cursor Select Next Occurrence. |

---

## Documentation

- [Guides & Tutorials](https://sofietorch.github.io/damirror/)
- [API Reference (docs.rs)](https://docs.rs/damirror/latest)
- [Roadmap](docs/ROADMAP.md)

---

## Development

Requires **Rust 1.100+** (edition 2024).

```sh
# Full test suite (unit, property, and headless GPUI tests)
cargo test

# Headless crate tests only (no GPU window)
cargo test -p damirror-state -p damirror-view -p damirror-commands \
  -p damirror-autocomplete -p damirror-search -p damirror-language -p damirror-lint
cargo test -p damirror-tree-sitter --all-features

# Checks matching CI
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo check --target wasm32-unknown-unknown -p damirror-state -p damirror-view \
  -p damirror-commands -p damirror-autocomplete -p damirror-search \
  -p damirror-language -p damirror-lint -p damirror --lib
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps

# Local documentation site
npm --prefix website install
npm --prefix website run dev
```

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.
