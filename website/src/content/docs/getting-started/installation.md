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
damirror = "0.1.0-alpha.3"
gpui = "0.3.0"
```

The `damirror` crate bundles the core editor engine together with the five official plugins behind Cargo feature flags, all enabled by default.

### Choosing Feature Flags

| Feature | Default | What you get |
| :--- | :---: | :--- |
| `commands` | On | Everyday editing and movement shortcuts, line moving and commenting, coalescing undo/redo, and the `basic_setup()` starter preset. |
| `language` | On | Syntax highlighting, structured syntax trees, built-in Rust and Typst support, bracket matching, auto-closing, smart indentation, and clickable code folding. |
| `lint` | On | Inline wavy underlines for errors and warnings, hover cards with one-click quick fixes, a clickable gutter, and a docked problems drawer. |
| `autocomplete` | On | Pluggable completion and `/` slash-command popups with full keyboard navigation. |
| `search` | On | Docked Find & Replace bar, match highlights, selection-match highlights, and multi-cursor "Select Next Occurrence". |

If you want to start from a completely blank slate — no default keybindings, no bundled plugins — turn off default features:

```toml
[dependencies]
damirror = { version = "0.1.0-alpha.3", default-features = false }
```

## Using the Core Crates Directly

If you are building a library or a third-party plugin, you can depend directly on the lower-level crates instead of the facade:

- **`damirror-state`** — pure Rust with **zero GPUI dependency**. Ideal for syntax parsers, linters, history engines, or any logic you want to unit-test in milliseconds without opening a window.
- **`damirror-view`** — the GPUI editor element, layout engine, and view extension points (decorations, widgets, gutters, keymaps, pointer hooks, panels, and tooltips).
