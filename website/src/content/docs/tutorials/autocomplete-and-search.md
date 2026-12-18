---
title: "4. Autocomplete & Search"
description: Plug custom slash commands and language completions into damirror-autocomplete, and enable Find & Replace + Mod+D multi-cursor with damirror-search.
---

Both `damirror-autocomplete` and `damirror-search` are official standalone plugin crates built strictly on public `damirror-state` + `damirror-view` APIs.

## Adding Autocomplete & Slash Commands (`damirror-autocomplete`)

Mount `autocomplete_ext()` once, then register as many independent `completion_source_fn` / `CompletionSource` extensions as you like. `damirror-autocomplete` handles filtering, sorting by `boost`, rendering the floating `TooltipFacet` dropdown, and `Up` / `Down` / `Enter` / `Tab` / `Escape` / `Ctrl-Space` keybindings automatically:

```rust
use damirror::{
    CompletionKind, CompletionOption, CompletionResult, Extension,
    autocomplete_ext, completion_source_fn,
};

pub fn slash_commands() -> Extension {
    completion_source_fn(|ctx| {
        let range = ctx.match_before(|c| c == '/' || c.is_ascii_alphanumeric())?;
        let typed = ctx.doc.slice_str(range.clone());
        let query = typed.strip_prefix('/')?.to_lowercase();

        let all = vec![
            CompletionOption::new("Insert Flashcard")
                .with_detail("#flashcard(q, a)")
                .with_kind(CompletionKind::Command)
                .with_apply("#flashcard(\n  q: \"\",\n  a: \"\"\n)")
                .with_cursor_offset(18) // land cursor inside `q: "|"`!
                .with_boost(10),
            CompletionOption::new("Insert Task")
                .with_detail("- [ ] checkbox")
                .with_kind(CompletionKind::Command)
                .with_apply("- [ ] "),
        ];

        let options: Vec<_> = all
            .into_iter()
            .filter(|o| query.is_empty() || o.label.to_lowercase().contains(&query))
            .collect();

        (!options.is_empty()).then_some(CompletionResult {
            from: range.start,
            to: range.end,
            options,
        })
    })
}

// Compose inside EditorState::create:
// (basic_setup(), autocomplete_ext(), slash_commands())
```

## Adding Find & Replace + Multi-Cursor `Mod+D` (`damirror-search`)

Drop `search_ext()` into your extension list to get:
- **`Mod+F`** — Opens the docked Find & Replace bar (whose Find and Replace inputs are single-line `EditorView`s with full native IME, copy/paste, and undo!).
- **`Enter` / `Shift+Enter`** (or `Mod+G` / `Mod+Shift+G`) — Jumps to the next / previous match with live `Decoration::Mark` highlights across the document.
- **`Aa` / `W`** — Case-sensitive and whole-word toggles, plus **Replace** and atomic undoable **Replace All**.
- **`Mod+D`** — Multi-cursor **Select Next Occurrence** (press `Escape` to collapse back to a single cursor!).

```rust
use damirror::{EditorState, basic_setup, search_ext};

let state = EditorState::create(doc, (basic_setup(), search_ext()));
```
