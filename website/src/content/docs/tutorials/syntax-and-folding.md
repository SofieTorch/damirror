---
title: "5. Syntax Highlighting, Indentation & Folding"
description: Add Rust or Typst highlighting, connect your own parser or syntax tree, customize indentation, and enable clickable code folding.
---

`damirror-language` provides syntax highlighting, a structured syntax tree, bracket matching, auto-closing delimiters, pluggable indentation, and code folding in pure Rust (compatible with WebAssembly).

## Basic Setup

Combine `rust_language()` (or `typst_language()`) with brackets, auto-indent, and folding:

```rust
use damirror::{
    Compartment, EditorState, auto_indent, basic_setup, bracket_matching,
    close_brackets, code_folding, rust_language,
};

let lang_slot = Compartment::new();

let state = EditorState::create(
    "pub fn hello() {\n    println!(\"hi\");\n}\n",
    (
        basic_setup(),
        lang_slot.of(rust_language()),
        bracket_matching(),
        close_brackets(),
        auto_indent(),
        code_folding(),
    ),
);
```

Because `rust_language()` sits inside a `Compartment`, you can swap it to `typst_language()` (or your own language) at any time — highlighting and the syntax tree refresh automatically.

### Automatic Dark & Light Syntax Colors

Out of the box, `damirror-language` checks your active editor theme and picks a dark palette (`HighlightStyle::catppuccin_mocha()`) or light palette (`HighlightStyle::github_light()`) automatically. Override individual token styles whenever you want:

```rust
use damirror::{HighlightStyle, HighlightTag, MarkStyle, highlight_style};
use gpui::{FontWeight, rgb};

let palette = HighlightStyle::catppuccin_mocha().with(
    HighlightTag::Keyword,
    MarkStyle::color(rgb(0xff79c6).into()).with_weight(FontWeight::BOLD),
);

let ext = highlight_style(palette);
```

## Connecting Your Own Parser or Syntax Tree

For lightweight languages, pass a tokenizer closure to `language_fn`:

```rust
use damirror::{HighlightTag, Text, Token, language_fn};

let ini_language = language_fn(|doc: &Text| {
    let mut tokens = Vec::new();
    for line_idx in 0..doc.len_lines() {
        let info = doc.line_info(line_idx);
        let text = doc.line_text(line_idx);
        let trimmed = text.trim_start();
        if trimmed.starts_with('#') || trimmed.starts_with(';') {
            tokens.push(Token::new(info.from..info.to, HighlightTag::Comment));
        } else if trimmed.starts_with('[') && trimmed.ends_with(']') {
            tokens.push(Token::new(info.from..info.to, HighlightTag::Heading));
        }
    }
    tokens
});
```

Every language automatically populates a structured **`SyntaxTree`** queryable via `syntax_tree(&state)` (`node_at(pos)`, `ancestors(pos)`, `enclosing_of_kind(pos, "BraceBlock")`). To connect an incremental parser, implement `SyntaxProvider` and override `parse_incremental(...)` (or use `async_language()` with `set_syntax_spec(...)` to push results from a background worker). Custom dotted tags via `HighlightTag::custom("function.method.async")` fall back progressively when matched against a `HighlightStyle`.

For Tree-sitter grammars specifically, use the official [`damirror-tree-sitter`](../tree-sitter/) plugin rather than writing the bridge by hand.

## Brackets, Smart Indentation & Folding

- **`bracket_matching()`** highlights matching `()`, `[]`, and `{}` pairs next to the cursor and flags unmatched brackets in red.
- **`close_brackets()`** auto-closes delimiters (`(`, `[`, `{`, `"`, `` ` ``), skips over existing closing characters when re-typed, and deletes empty pairs together on Backspace.
- **`auto_indent()` & `IndentService`** preserve indentation on `Enter`, indent after block openers, split `{|}` cleanly across three lines, and dedent closing braces. By default `get_indentation(&state, pos)` consults `syntax_tree(&state)`, and any language can override it via `indent_service_fn(...)`.
- **`code_folding()`** adds clickable `▾`/`▸` arrows in the gutter, clickable `⋯ N lines` fold pills, automatic cursor skipping over folded regions, and keyboard shortcuts (`Mod+Shift+[` / `]`, `Alt+Mod+[` / `]`). Plug in language-specific fold rules with `fold_service(...)`.

Try everything together on desktop:

```sh
cargo run -p damirror --example code_ide
```
