---
title: "2. Live Preview & Mixed Font Sizes"
description: Hide raw markup when unfocused and mix inline font sizes cleanly on a shared baseline while keeping files plain UTF-8 text.
---

In an Obsidian-style live-preview editor, raw markup like `= Heading` or `++large++` disappears into clean typography the moment your cursor moves away — and pops right back into plain source the moment your cursor enters it. On disk, nothing changes: the document is still ordinary UTF-8 text.

## Building a Live-Preview Plugin

A `ViewPlugin` inspects the visible lines on each render and returns decorations for them:
- **`Decoration::Line`** styles an entire line (like turning `= Title` into a 28px bold heading).
- **`Decoration::replace(None)`** hides markup characters when the cursor isn't touching them.
- **`Decoration::Mark`** with `.with_font_size(...)` mixes inline font sizes inside a single sentence — `damirror-view` automatically aligns every run along a shared typographic baseline.

```rust
use damirror::{
    Decoration, EditorState, Extension, LineStyle, MarkStyle, RangeEntry,
    RangeSet, ViewPlugin, Viewport, view_plugin,
};
use gpui::{FontWeight, px, rgb};

struct MiniLivePreview;

impl ViewPlugin for MiniLivePreview {
    fn decorations(
        &self,
        state: &EditorState,
        viewport: Viewport,
        _is_focused: bool,
    ) -> Option<RangeSet<Decoration>> {
        let doc = state.doc();
        let cursor = state.selection().main();
        let cursor_line = doc.line_of_byte(cursor.head);
        let mut entries = Vec::new();

        // Only scan the lines currently in view
        let first = viewport.first_line;
        let last = if viewport.last_line_excl > first {
            viewport.last_line_excl.min(doc.len_lines())
        } else {
            doc.len_lines()
        };

        for line_idx in first..last {
            let info = doc.line_info(line_idx);
            let text = doc.line_text(line_idx);
            let on_line = cursor_line == line_idx;

            // Style `= ` headings and hide the `= ` prefix while the cursor is elsewhere
            if text.starts_with("= ") {
                entries.push(RangeEntry::point(
                    info.from,
                    0,
                    Decoration::Line(LineStyle {
                        font_size: Some(px(28.0)),
                        line_height: Some(px(38.0)),
                        font_weight: Some(FontWeight::BOLD),
                        color: Some(rgb(0x89b4fa).into()),
                        padding_top: px(10.0),
                        padding_bottom: px(4.0),
                        ..Default::default()
                    }),
                ));
                if !on_line {
                    entries.push(RangeEntry::new(
                        info.from,
                        info.from + 2,
                        Decoration::replace(None),
                    ));
                }
            }

            // Render `++big++` at 24px right inside normal prose
            let mut i = 0;
            while i < text.len() {
                if text[i..].starts_with("++")
                    && let Some(rel_end) = text[i + 2..].find("++")
                    && rel_end > 0
                {
                    let start = info.from + i;
                    let c_start = start + 2;
                    let c_end = c_start + rel_end;
                    let end = c_end + 2;
                    let focused = cursor.from() <= end && cursor.to() >= start;

                    entries.push(RangeEntry::new(
                        c_start,
                        c_end,
                        Decoration::Mark(
                            MarkStyle::color(rgb(0xf38ba8).into())
                                .with_weight(FontWeight::BOLD)
                                .with_font_size(px(24.0)),
                        ),
                    ));
                    if !focused {
                        entries.push(RangeEntry::new(start, c_start, Decoration::replace(None)));
                        entries.push(RangeEntry::new(c_end, end, Decoration::replace(None)));
                    }
                    i += 2 + rel_end + 2;
                    continue;
                }
                // Step by UTF-8 character width so slicing stays boundary-safe
                i += text[i..].chars().next().map_or(1, char::len_utf8);
            }
        }

        Some(RangeSet::of(entries))
    }
}

pub fn mini_live_preview() -> Extension {
    view_plugin(|_, _| MiniLivePreview)
}
```

:::tip[Toggle Live Preview vs. Raw Source Anytime]
Wrap `mini_live_preview()` inside a `Compartment` (`preview_slot.of(mini_live_preview())`). Swapping it to `Extension::empty()` switches immediately to raw source without moving the cursor or clearing undo history.
:::
