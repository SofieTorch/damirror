---
title: "4. Autocomplete & Search"
description: Add custom `/` slash commands, code completions, Find & Replace, and multi-cursor word selection.
---

Autocomplete and search are both standalone plugins you can turn on in one line — and extend with your own completion sources whenever you need custom commands or snippets.

## Building a `/` Slash-Command Menu

Enable `autocomplete_ext()` once, then add as many completion sources as you like with `completion_source_fn`. The plugin takes care of anchoring the floating popup, filtering, sorting by boost, and handling `Up`, `Down`, `Enter`, `Tab`, `Escape`, and `Ctrl+Space`:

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
                .with_cursor_offset(18) // Place the cursor inside `q: "|"`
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

// Plug it into your editor:
// EditorState::create(doc, (basic_setup(), autocomplete_ext(), slash_commands()))
```

## Adding Find & Replace and Multi-Cursor Selection

Add `search_ext()` (and optionally `highlight_selection_matches()`) to your extensions:

```rust
use damirror::{EditorState, basic_setup, highlight_selection_matches, search_ext};

let state = EditorState::create(
    doc,
    (basic_setup(), search_ext(), highlight_selection_matches()),
);
```

That enables:
- **`Mod+F`** — Opens a docked Find & Replace bar (built out of single-line `EditorView` inputs, so the search inputs themselves support native IME, copy/paste, and undo).
- **`Enter` / `Shift+Enter`** (or `Mod+G` / `Mod+Shift+G`) — Jumps between highlighted matches across the document.
- **Case-sensitive (`Aa`) & whole-word (`W`) toggles**, single Replace, and atomic undoable **Replace All**.
- **`Mod+D`** — Selects the next matching occurrence with a new cursor (press `Escape` to collapse back to one cursor).
- **Selection match highlights** — Selecting any word gently highlights every other visible occurrence in the viewport.
