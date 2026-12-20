---
title: "7. Tree-sitter Languages"
description: Add incremental Tree-sitter highlighting, syntax trees, folding, and indentation for Rust, JSON, Python, Markdown, or any custom grammar.
---

`damirror-tree-sitter` connects [Tree-sitter](https://tree-sitter.github.io/tree-sitter/) grammars to `damirror-language`. It provides incremental parsing, real syntax trees, query-based highlighting, syntax-aware folding, and syntax-aware indentation.

Because Tree-sitter compiles C parser code via `cc`, `damirror-tree-sitter` is an opt-in crate and is **not** enabled in `damirror`'s default features. That keeps default builds and WebAssembly targets pure Rust while letting native desktop apps opt in when they need full language grammars.

## Using Built-in Language Presets

Enable `damirror-tree-sitter` (with whichever grammar features you want) through the `damirror` facade:

```toml
[dependencies]
damirror = { version = "0.1.0-alpha.3", features = ["tree-sitter-rust", "tree-sitter-python"] }
gpui = "0.3.0"
```

Or depend on `damirror-tree-sitter` directly:

```toml
[dependencies]
damirror-tree-sitter = { version = "0.1.0-alpha.3", features = ["rust", "json", "python", "markdown"] }
```

Available presets:

| Crate feature | Facade feature | Function | Notes |
| :--- | :--- | :--- | :--- |
| `rust` | `tree-sitter-rust` | `rust()` | Highlights, AST folding, and block/argument indentation. |
| `json` | `tree-sitter-json` | `json()` | Distinguishes object keys from string values; folds and indents objects/arrays. |
| `python` | `tree-sitter-python` | `python()` | Folds `def`/`class`/control blocks without braces; indents after `:` and dedents `elif`/`else`/`except`/`finally`. |
| `markdown` | `tree-sitter-markdown` | `markdown()` | Combines the block grammar with an inline injection for emphasis, bold, inline code, and links. |
| `all-languages` | — | all of the above | Enables all four bundled grammars. |

Attach a preset like any other extension — wrap it in a `Compartment` to switch languages live:

```rust
use damirror::{
    Compartment, EditorState, auto_indent, basic_setup, bracket_matching,
    close_brackets, code_folding,
};

let lang_slot = Compartment::new();

let state = EditorState::create(
    "def greet(name):\n    return f\"hello {name}\"\n",
    (
        basic_setup(),
        lang_slot.of(damirror::tree_sitter::python()),
        bracket_matching(),
        close_brackets(),
        auto_indent(),
        code_folding(),
    ),
);
```

## Using Any Other Tree-sitter Grammar

You are not limited to the bundled presets. Pass any `tree_sitter::Language` and its `highlights.scm` query to `TreeSitterConfig::new`:

```rust
use damirror::{EditorState, HighlightTag, TreeSitterConfig, tree_sitter_language};

let config = TreeSitterConfig::new(
    my_grammar::LANGUAGE.into(),
    my_grammar::HIGHLIGHTS_QUERY,
)?
// Syntax-aware folding via AST node kinds or a folds.scm query
.with_fold_node_kinds(["function_declaration", "class_body", "block"])
// Or: .with_folds_query(my_grammar::FOLDS_QUERY)?
// Syntax-aware indentation
.with_indent_node_kinds(["block", "arguments", "array"])
// Optional inline injection (used for Markdown block + inline grammars)
// .with_inline_injection("inline", inline_lang, inline_query)?
// Optional custom capture mapping
.with_capture_mapper(|capture| {
    if capture == "function.macro" {
        Some(HighlightTag::custom("rust.macro"))
    } else {
        damirror::tree_sitter::map_capture_name(capture)
    }
});

let state = EditorState::create(source, tree_sitter_language(config));
```

Standard capture names from official Tree-sitter, Helix, Zed, and Neovim `highlights.scm` queries are mapped automatically by `map_capture_name`. Unknown dotted captures (such as `"function.method.async"`) become `HighlightTag::Custom(...)` and fall back hierarchically when resolved against a `HighlightStyle`.

## How Incremental Parsing Works

On every edit, `damirror-tree-sitter` converts the transaction's `ChangeSet` into `tree_sitter::InputEdit`s (handling multi-line, multi-cursor, and multi-byte UTF-8 edits), updates the existing Tree-sitter tree, and feeds slices straight from `ropey::Rope` with no full-document `String` copy.

Instead of re-running highlight queries across the entire file, it reads Tree-sitter's `changed_ranges` and queries only the affected top-level nodes via `QueryCursor::set_byte_range`, splicing the updated tokens into the remapped token list. Fold ranges are computed lazily and cached by document version so typing does no fold work until folding is queried.

## Running Parsing Off the UI Thread

For very large files or expensive grammars, run `TreeSitterSession` on a background thread and push its `ParseOutput` into an editor using `async_language()` and `set_syntax_spec`:

```rust
use std::sync::Arc;
use damirror::{EditorState, TreeSitterSession, async_language, set_syntax_spec};

// Editor starts immediately without blocking on the first parse
let state = EditorState::create(source, async_language());

// On a background worker:
let mut session = TreeSitterSession::new(Arc::new(config));
let output = session.parse(state.doc());

// Dispatch back to the EditorView when ready (subsequent edits remap tokens automatically)
let spec = set_syntax_spec(output.tokens, Some(output.tree));
```

On later edits, call `session.parse_incremental(&old_doc, &new_doc, &changes)` on the worker to reuse the previous tree incrementally.
