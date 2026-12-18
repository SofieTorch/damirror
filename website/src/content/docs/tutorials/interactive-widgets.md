---
title: "3. Interactive GPUI Widgets"
description: Drop clickable checkboxes, flippable flashcards, and custom GPUI elements directly into your documents.
---

Because every `damirror` widget returns an ordinary GPUI `AnyElement`, you can place real buttons, checkboxes, cards, or charts right inside a document. Clicking a widget can rewrite the underlying plain text (so `Cmd/Ctrl+Z` undoes it naturally) or fire a typed `StateEffect` to update UI state like flipping a card.

## Part 1: A Clickable Inline Checkbox

Replacing `- [ ]` or `- [x]` with `Decoration::replace(Some(widget))` swaps those five plain-text characters for a clickable checkbox. `damirror-view` centers it vertically in the line and protects its click area so toggling the box never drags a text selection:

```rust
use std::ops::Range;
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

## Part 2: Full-Width Block Widgets

Multi-line syntax blocks — like a `#flashcard(q: "...", a: "...")` note, a Mermaid diagram, or a rendered table — work the same way using `Decoration::replace_block(Some(card_widget))`:

1. **Track parsed blocks and UI state in a `StateField`** — for example, a `StudyDocField` holding parsed flashcards alongside a set of flipped card IDs updated via a typed `ToggleFlashcardFlip(u64)` effect.
2. **Swap source for a card when the cursor is outside the block** — your `ViewPlugin` emits `Decoration::replace_block(Some(card_widget))` spanning the block's byte range.
3. **Wire up interactive buttons inside the card:**
   - **Flip Card** dispatches `TransactionSpec::new().effect(ToggleFlashcardFlip(card_id))`.
   - **Edit Source** focuses the editor and moves the cursor to the start of the block — the `ViewPlugin` immediately reveals the raw `#flashcard(...)` text for editing.

You can also render custom GPUI widgets in gutter columns (such as breakpoint dots or git-diff indicators) using `GutterMarker::widget(...)`, or intercept clicks directly on text with `on_editor_mouse_down(...)`.

To see a complete working notebook with checkboxes, flashcards, and a docked study bar, run `cargo run -p damirror --example typst_studio` or inspect `crates/damirror/examples/typst_studio.rs`.
