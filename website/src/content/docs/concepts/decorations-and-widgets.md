---
title: Decorations, Widgets & Overlays
description: Understand the four decoration variants and four GPUI widget mounting slots in damirror-view.
---

`damirror-view` renders custom syntax styling and interactive GPUI components purely through **four decoration variants** and **four GPUI mounting slots**.

## The Four `Decoration` Variants

```rust
pub enum Decoration {
    /// Inline style override (color, weight, italic, background, font_family,
    /// font_size, underline, strikethrough).
    Mark(MarkStyle),

    /// Whole-line styling (base font_size, line_height, padding, background, left border).
    Line(LineStyle),

    /// Inserts an interactive GPUI Widget at a point without consuming text.
    /// `block: false` = inline inside a row; `block: true` = above (`side < 0`) or below (`side >= 0`) a line.
    Widget { widget: Arc<dyn Widget>, side: i32, block: bool },

    /// Hides a range of text, optionally displaying a Widget in its place.
    /// Used for live-preview syntax hiding, inline checkboxes, folds, or block cards.
    Replace { widget: Option<Arc<dyn Widget>>, inclusive: bool, block: bool },
}
```

Convenience constructors:
- `Decoration::replace(None)` — hide an inline range (e.g., `= ` or `**`).
- `Decoration::replace(Some(widget))` — replace an inline range with an interactive GPUI widget (e.g., `- [ ]` → checkbox).
- `Decoration::replace_block(Some(widget))` — collapse one or more whole lines into a full-width GPUI block widget (e.g., `#flashcard(...)` → card).
- `Decoration::widget(widget, side)` / `Decoration::block_widget(widget, side)` — insert without hiding text.

## The Four GPUI Mounting Slots

| Slot | How Plugins Contribute | Reflows Text? | Typical Use Cases |
| :--- | :--- | :---: | :--- |
| **Inline Widget** | `Decoration::Widget` / `Replace` (`block: false`) | Horizontally | Clickable checkboxes, inline math, pills, color swatches |
| **Block Widget** | `Decoration::Widget` / `Replace` (`block: true`) | Vertically | Flashcards, rendered tables, callouts, embedded charts |
| **Docked Panel** | `PanelFacet` (stateless) or `ViewPlugin::panel` (stateful `Entity`) | Resizes viewport | Find & Replace bar, status/study deck strip, lint drawer |
| **Floating Overlay** | `TooltipFacet` (`TooltipSpec::below` / `above`) | No (floats on top) | Autocomplete dropdown, `/` slash commands, hover docs |

## GPUI Entity Safety

`Panel::to_element`, `Widget::to_element`, and `TooltipSpec::build` all receive the current immutable `state: &EditorState` directly alongside `view: &Entity<EditorView>`:
- Read document/facet/field data from `state` inside `to_element`.
- Clone `view` into `.on_mouse_down(...)` callbacks to dispatch transactions back into the editor.
- All inline widgets, block widgets, and tooltips are automatically registered in `LayoutSnapshot::interactive_regions`, so clicking interactive controls never hijacks the editor cursor behind them.
