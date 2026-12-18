---
title: "5. Syntax Highlighting, Brackets & Folding"
description: Plug in custom language tokenizers, automatic dark/light syntax themes, bracket intelligence, and clickable code folding using damirror-language.
---

`damirror-language` is `damirror`'s counterpart to `@codemirror/language`. Like every official plugin, it is built strictly on the public `damirror-state` and `damirror-view` APIs with zero web dependencies and full `wasm32-unknown-unknown` compatibility.

## Enabling Built-In Language Features

Combine `rust_language()` (or `typst_language()`), `bracket_matching()`, `close_brackets()`, and `code_folding()` inside your editor extensions:

```rust
use damirror::{
    Compartment, EditorState, basic_setup, bracket_matching, close_brackets,
    code_folding, rust_language,
};

let lang_compartment = Compartment::new();

let state = EditorState::create(
    "pub fn hello() {\n    println!(\"hi\");\n}\n",
    (
        basic_setup(),
        lang_compartment.of(rust_language()),
        bracket_matching(),
        close_brackets(),
        code_folding(),
    ),
);
```

Wrapping the language extension in a `Compartment` lets you switch languages live (e.g., `rust_language()` ↔ `typst_language()`): `SyntaxField` automatically re-tokenizes on compartment reconfiguration.

### Automatic Dark & Light Palettes

By default, `damirror-language` inspects `ThemeFacet::background` luminance and selects `HighlightStyle::catppuccin_mocha()` on dark themes or `HighlightStyle::github_light()` on light themes. To supply a custom palette, register `highlight_style(...)`:

```rust
use damirror::{HighlightStyle, HighlightTag, MarkStyle, highlight_style};
use gpui::{FontWeight, rgb};

let custom_palette = HighlightStyle::catppuccin_mocha().with(
    HighlightTag::Keyword,
    MarkStyle::color(rgb(0xff79c6).into()).with_weight(FontWeight::BOLD),
);

let ext = highlight_style(custom_palette);
```

## Connecting Your Own Parser (`SyntaxProvider`)

`SyntaxProvider` is parser-agnostic—you can wire `tree-sitter`, `typst-syntax`, or a lightweight custom tokenizer:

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

## Bracket Matching, Auto-Closing & Smart Indentation

- **`bracket_matching()`** (`ViewPlugin`): highlights matching `()`, `[]`, and `{}` pairs next to the cursor with subtle background + underline, and flags unmatched brackets in wavy red.
- **`close_brackets()`** (`TransactionExtender`): auto-closes `(`, `[`, `{`, `"`, and `` ` ``, skips over existing closing delimiters when re-typed, and deletes empty pairs together on Backspace.
- **`auto_indent()`** (`TransactionExtender`): preserves leading indentation on `Enter`, adds one `TabSize` indent level after `{`/`(`/`[`, splits `{|}` cleanly across 3 lines, and dedents `}`/`]`/`)` typed on an indented line.

## Clickable Code Folding

`code_folding()` bundles four composable pieces:

1. **`fold_field()`**: `FoldField` storing disjoint folded ranges, remapping them cleanly across document edits, and dynamically providing both `Decoration::replace_block` (rendering a clickable `⋯ N lines` pill) and `AtomicRanges` (so horizontal cursor movement skips folded blocks atomically).
2. **`default_fold_service()`**: detects fenced code blocks (```` ``` ````), multi-line `{}`/`()`/`[]` blocks, and indented blocks. Add your own grammar-aware strategy via `fold_service(impl FoldService)`.
3. **`fold_gutter()`**: clickable `Gutter` column displaying `▾` on foldable lines and `▸` on folded blocks via `Gutter::on_click`.
4. **`fold_keymap()`**: `Mod-Shift-[` (fold at cursor), `Mod-Shift-]` (unfold), `Alt-Mod-[` (fold all), and `Alt-Mod-]` (unfold all).

Run the complete interactive showcase locally:

```sh
cargo run -p damirror --example code_ide
```
