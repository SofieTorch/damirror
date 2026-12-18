---
title: "3. Interactive GPUI Widgets"
description: Embed clickable inline checkboxes and flippable block flashcard widgets directly inside damirror documents.
---

Because `Widget::to_element` returns any GPUI `AnyElement`, you can embed buttons, checkboxes, cards, charts, or interactive forms directly inline or between lines — while clicking them mutates plain text (undoable with `Cmd/Ctrl+Z`) or dispatches typed `StateEffect`s.

## Part A: Clickable Inline Checkbox Widget

This inline widget replaces `- [ ]` / `- [x]` via `Decoration::replace(Some(widget))`. `damirror-view` automatically centers it vertically inside the visual row and registers its bounds in `interactive_regions` so clicks toggle the checkbox without dragging text:

```rust
use std::ops::Range;
use std::sync::Arc;
use damirror::{EditorState, EditorView, TransactionSpec, UserEvent, Widget};
use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Styled, Window, div, px, rgb,
};

struct CheckboxWidget {
    checked: bool,
    doc_range: Range<usize>,
}

impl Widget for CheckboxWidget {
    fn eq_key(&self) -> u64 {
        (self.doc_range.start as u64) << 1 | (self.checked as u64)
    }

    fn to_element(
        &self,
        _state: &EditorState,
        view: &Entity<EditorView>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> AnyElement {
        let checked = self.checked;
        let range = self.doc_range.clone();
        let editor = view.clone();

        div()
            .flex()
            .items_center()
            .justify_center()
            .w(px(18.0))
            .h(px(18.0))
            .mr(px(6.0))
            .rounded(px(4.0))
            .bg(if checked { rgb(0xa6e3a1) } else { rgb(0x313244) })
            .border_1()
            .border_color(rgb(0x6c7086))
            .text_size(px(12.0))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(0x1e1e2e))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, move |_, _window, cx| {
                cx.stop_propagation();
                let replacement = if checked { "- [ ]" } else { "- [x]" };
                let r = range.clone();
                editor.update(cx, |v, cx| {
                    let _ = v.dispatch(
                        TransactionSpec::new()
                            .replace(r, replacement)
                            .user_event(UserEvent::input_type()),
                        cx,
                    );
                });
            })
            .child(if checked { "✓" } else { " " })
            .into_any_element()
    }
}
```

## Part B: Interactive Block Widget (`Decoration::replace_block`)

To replace a multi-line syntax block (like `#flashcard(q: "...", a: "...")`) with a full-width interactive card:

1. **Parse blocks & track UI state in a `StateField`** (e.g., `StudyDocField` holding parsed flashcards + a `HashSet<u64>` of flipped card IDs updated by a typed `ToggleFlashcardFlip(u64)` `StateEffect`).
2. **Emit `Decoration::replace_block(Some(card_widget))`** from your `ViewPlugin` whenever the cursor is outside `fc.start_line..=fc.end_line`:
   - `BlockPlan` collapses `start_line..=end_line` into the card's measured height (storing `0.0` in `HeightMap` for hidden continuation lines).
   - Inside the card's **Flip Card** button, dispatch `TransactionSpec::new().effect(ToggleFlashcardFlip(card_id))`.
   - Inside the card's **Edit Source** button, focus the editor and dispatch `TransactionSpec::new().cursor(fc.doc_range.start)` — your `ViewPlugin` immediately sees the cursor inside the block and reveals the raw `#flashcard(...)` source!

See the complete working implementation in `crates/damirror/examples/typst_studio.rs`.
