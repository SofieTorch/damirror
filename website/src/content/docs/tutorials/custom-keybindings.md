---
title: "1. Custom Keybindings & Commands"
description: Add single-stroke shortcuts, multi-stroke key chords, and multi-cursor editing commands to your editor.
---

Every keyboard shortcut in `damirror` — even arrow keys, Enter, Backspace, and Undo — is registered through the same composable `keymap` extension, ordered by priority.

Because the built-in editing shortcuts (`default_keymap()`) register at `Precedence::Low`, any custom binding you add at the default priority overrides them automatically. And if your handler decides a shortcut shouldn't apply right now, simply return `false` to let the next binding handle it.

## Wrapping Every Selection in `*bold*` (`Mod+B`)

Let's write a small plugin that wraps **every active selection** in `*...*` when the user presses `Cmd+B` (macOS) or `Ctrl+B` (Windows/Linux). Because we loop over all selection ranges, it works seamlessly with multi-cursor editing and keeps the inner text selected afterward:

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
        true // Handled — stop checking lower-priority bindings
    })])
}
```

## Multi-Stroke Key Chords

Need two-step shortcuts like `Ctrl+K Ctrl+S` or `Mod+K Mod+0`? Separate the strokes with a space in the binding string:

```rust
KeyBinding::new("Ctrl-k Ctrl-s", |view, _window, cx| {
    // Runs only after Ctrl+K followed by Ctrl+S
    true
})
```

When the first stroke matches a chord prefix, `EditorView` buffers it and waits for the second stroke. Pressing `Escape`, clicking elsewhere, blurring the editor, or hitting an unbound key cancels the chord cleanly without leaking stray text into the document.

## Shortcut Syntax Cheat Sheet

- **Platform-aware modifier:** `Mod` maps to `Cmd` on macOS, `Ctrl` on Windows/Linux, and accepts either in WebAssembly builds (`"Mod-b"`, `"Mod-Shift-z"`).
- **Explicit modifiers:** `Cmd`, `Ctrl`, `Alt`, `Shift`.
- **Named keys:** `Enter`, `Tab`, `Escape`, `Backspace`, `Delete`, `Space`, `Left`, `Right`, `Up`, `Down`, `Home`, `End`, `PageUp`, `PageDown`, `F1`..`F12`.

## Letting Keys Fall Through (`return false`)

Returning `false` from a key handler is one of the cleanest patterns in `damirror`. For example, `damirror-autocomplete` binds `Enter`, `Up`, `Down`, and `Escape` at high priority — but whenever the completion menu is closed, those handlers simply return `false` so normal typing and arrow navigation keep working untouched.
