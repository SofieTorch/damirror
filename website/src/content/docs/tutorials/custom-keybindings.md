---
title: "1. Custom Keybindings & Commands"
description: Add a multi-cursor Mod+B bold-wrap command using KeymapFacet and Precedence.
---

Every keyboard shortcut in `damirror` — including arrows, Enter, Backspace, and Undo/Redo — runs through `KeymapFacet` ordered by `Precedence`.

Because `default_keymap()` registers at `Precedence::Low`, any custom `keymap([...])` you register at `Precedence::Default` or `Precedence::High` overrides it cleanly. Returning `false` from a handler falls through to the next matching binding.

## Building a Multi-Cursor `Mod+B` Bold Command

This plugin wraps **every active selection** in `*...*` (supporting multi-cursor edits and keeping each inner word selected so typing or undoing feels natural):

```rust
use damirror::{
    ChangeSpec, EditorSelection, Extension, KeyBinding, SelectionRange,
    TransactionSpec, UserEvent, keymap,
};

pub fn bold_shortcut_plugin() -> Extension {
    keymap([KeyBinding::new("Mod-b", |view, _window, cx| {
        let state = view.state();
        let mut changes = Vec::new();
        let mut new_ranges = Vec::new();
        let mut delta: isize = 0;

        for r in state.selection().ranges() {
            let from = r.from();
            let to = r.to();
            let inner = state.doc().slice_str(from..to).into_owned();
            let wrapped = format!("*{inner}*");
            changes.push(ChangeSpec::replace(from..to, wrapped));

            let new_start = (from as isize + delta + 1) as usize;
            let new_end = new_start + inner.len();
            new_ranges.push(SelectionRange::range(new_start, new_end));
            delta += 2;
        }

        let spec = TransactionSpec::new()
            .changes(changes)
            .selection(EditorSelection::create(
                new_ranges,
                state.selection().main_index(),
            ))
            .user_event(UserEvent::input_type())
            .scroll_into_view(true);

        let _ = view.dispatch(spec, cx);
        true // handled; stop propagation
    })])
}
```

## Key Pattern Syntax

`KeyPattern::parse` supports platform-aware modifiers:
- `Mod` — `Cmd` on macOS, `Ctrl` on Windows/Linux (e.g., `"Mod-b"`, `"Mod-Shift-z"`).
- Explicit modifiers: `Cmd`, `Ctrl`, `Alt`, `Shift`.
- Named keys: `Enter`, `Tab`, `Escape`, `Backspace`, `Delete`, `Space`, `Left`, `Right`, `Up`, `Down`, `Home`, `End`, `PageUp`, `PageDown`.

## Conditional Fallthrough (`return false`)

Notice how `damirror-autocomplete` binds `Enter`, `Up`, `Down`, and `Escape` at `Precedence::High`, but returns `false` whenever the completion dropdown is closed so `default_keymap()` handles normal typing and navigation automatically!
