---
title: Installation
description: Add damirror to your GPUI Rust project and pick the features you need.
---

## Requirements

- **Rust 1.100+** (edition `2024`).
- **macOS:** `gpui 0.3` compiles Metal shaders at build time, so make sure Apple's Metal Toolchain is installed once:

```sh
xcodebuild -downloadComponent MetalToolchain
```

## Add `damirror` to Your Project

For most apps, add the main `damirror` crate alongside `gpui`:

```toml
[dependencies]
damirror = "0.1.0-alpha.4"
gpui = "0.3.0"
```

The `damirror` crate bundles the core editor engine together with the pure-Rust official plugins enabled by default, plus an opt-in Tree-sitter integration for native targets.

### Choosing Feature Flags

| Feature | Default | What you get |
| :--- | :---: | :--- |
| `commands` | On | Everyday editing and movement shortcuts, line moving and commenting, coalescing undo/redo, and the `basic_setup()` starter preset. |
| `language` | On | Parser-agnostic syntax highlighting, structured syntax trees, built-in pure-Rust Rust and Typst tokenizers, bracket matching, auto-closing, smart indentation, and clickable code folding. |
| `lint` | On | Inline wavy underlines for errors and warnings, hover cards with one-click quick fixes, a clickable gutter, and a docked problems drawer. |
| `autocomplete` | On | Pluggable completion and `/` slash-command popups with full keyboard navigation. |
| `search` | On | Docked Find & Replace bar, match highlights, selection-match highlights, and multi-cursor "Select Next Occurrence". |
| `tree-sitter` | Off | Incremental Tree-sitter integration (`damirror-tree-sitter`) for any `tree_sitter::Language` + queries. Opt-in because Tree-sitter compiles C grammar code via `cc`. |
| `tree-sitter-rust` / `tree-sitter-json` / `tree-sitter-python` / `tree-sitter-markdown` | Off | Enable `tree-sitter` along with the corresponding bundled grammar preset. |

If you want to start from a completely blank slate — no default keybindings, no bundled plugins — turn off default features:

```toml
[dependencies]
damirror = { version = "0.1.0-alpha.4", default-features = false }
```

## Using the Core Crates Directly

If you are building a library or a third-party plugin, you can depend directly on the lower-level crates instead of the facade:

- **`damirror-state`** — pure Rust with **zero GPUI dependency**. Ideal for syntax parsers, linters, history engines, or any logic you want to unit-test in milliseconds without opening a window.
- **`damirror-view`** — the GPUI editor element, layout engine, and view extension points (decorations, widgets, gutters, keymaps, pointer hooks, panels, and tooltips).
