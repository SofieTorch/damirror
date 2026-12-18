---
title: Decorations, Widgets & Overlays
description: Style text, hide markup, embed live GPUI widgets inline or between lines, and mount panels, gutters, and floating tooltips.
---

`damirror` lets plugins layer text styling and GPUI elements over plain text without modifying the underlying UTF-8 document on disk.

## Four Ways to Decorate Text

Every visual change inside the document area comes from one of four `Decoration` variants:

1. **Style a span (`Decoration::Mark`)** — Change foreground color, font weight, italics, background tint, font family, inline font size, underline (solid or wavy), or strikethrough over a byte range.
2. **Style a whole line (`Decoration::Line`)** — Set a line's base font size, line height, vertical padding, background tint, or left accent border (great for headings, blockquotes, and fenced code blocks).
3. **Insert a widget (`Decoration::widget` / `Decoration::block_widget`)** — Place a live GPUI `Widget` at a point without hiding any text — either inline inside a sentence or as a full-width block above or below a line.
4. **Hide or replace a range (`Decoration::replace` / `Decoration::replace_block`)** — Hide a span of raw text, optionally rendering a GPUI `Widget` in its place.
   - Pass `None` to hide raw markup like `= ` or `**` until the cursor touches it.
   - Pass `Some(widget)` inline to turn `- [ ]` into a clickable checkbox.
   - Use `Decoration::replace_block(Some(widget))` to collapse multiple lines into a full-width card or a clickable `⋯ 12 lines` code-fold pill.

## Where Plugins Can Mount GPUI Elements

Beyond styling text, plugins have five dedicated UI slots around and inside the editor:

| Slot | How it flows | Best for |
| :--- | :--- | :--- |
| **Inline widget** | Flows horizontally inside a text row | Checkboxes, inline pills, color swatches, compact badges |
| **Block widget** | Takes full width above, below, or replacing lines | Flashcards, code-fold summaries, rendered tables, callouts |
| **Gutter marker** | Sits in a column left of the text | Line numbers, clickable fold arrows, severity icons, custom breakpoint widgets (`GutterMarker::widget`) |
| **Docked panel** | Resizes the editor viewport from top or bottom | Find & Replace bars, status strips, docked diagnostics drawers |
| **Floating tooltip** | Anchors to a document offset above or below text | Autocomplete menus, `/` slash commands, hover diagnostic cards |

## Interactive Widgets Without Borrow Conflicts

Every widget, panel, and tooltip builder receives two arguments: the current immutable `state: &EditorState` and a handle `view: &Entity<EditorView>`.

- Read document text, selections, and plugin fields straight from `state` while constructing your GPUI elements.
- Clone `view` into `.on_mouse_down(...)` callbacks whenever a button needs to dispatch a transaction back into the editor.
- Click targets inside widgets and floating tooltips are tracked automatically, so clicking a button inside a card or a quick-fix tooltip never moves the text cursor behind it.
