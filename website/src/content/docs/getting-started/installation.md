---
title: Installation
description: Add damirror to your GPUI Rust project and configure optional official plugin features.
---

## Prerequisites

- **Rust:** Stable toolchain **1.100+** (Rust edition `2024`).
- **macOS (`gpui 0.3.0`):** Apple's Metal Toolchain is required to compile GPUI's Metal shaders:

```sh
xcodebuild -downloadComponent MetalToolchain
```

## Adding `damirror`

The `damirror` facade crate re-exports the core engine (`damirror-state` + `damirror-view`) alongside feature-gated official plugins:

```toml
[dependencies]
damirror = "0.1.0-alpha.1"
gpui = "0.3.0"
```

### Feature Flags

By default, `damirror` enables `commands`, `autocomplete`, `search`, `language`, and `lint`:

| Feature | Default | Crate Included | What It Provides |
| :--- | :---: | :--- | :--- |
| `commands` | Yes | `damirror-commands` | Editing commands, `default_keymap()`, coalescing `history()`, `basic_setup()` |
| `autocomplete` | Yes | `damirror-autocomplete` | `CompletionSourceFacet`, `CompletionField`, floating dropdown + `Up`/`Down`/`Enter`/`Tab`/`Esc` |
| `search` | Yes | `damirror-search` | Find & Replace bar (`Mod-f`), match highlights, `Replace All`, multi-cursor `Mod-d` |
| `language` | Yes | `damirror-language` | Syntax highlighting (`rust_language`, `typst_language`, `SyntaxProvider`), `bracket_matching()`, `close_brackets()`, clickable `code_folding()` |
| `lint` | Yes | `damirror-lint` | Wavy diagnostic squiggles, hover cards with quick fixes, severity gutter, `F8` navigation, docked Diagnostics Panel (`Mod-Shift-m`) |

If you want the **bare editor engine** with zero default keybindings or plugins (just like `@codemirror/state` + `@codemirror/view` alone):

```toml
[dependencies]
damirror = { version = "0.1.0-alpha.1", default-features = false }
```

Or depend directly on individual crates in a workspace:
- `damirror-state` — pure Rust, zero GPUI dependency (ideal for headless syntax/state plugin crates and fast unit tests).
- `damirror-view` — GPUI `EditorView`, `Editor`, layout engine, and view extension points.
