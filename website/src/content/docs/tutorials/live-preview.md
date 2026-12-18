---
title: "2. Live Preview & Mixed Font Sizes"
description: Write a ViewPlugin that hides syntax markers when unfocused and renders mixed inline font sizes on stock GPUI.
---

In Obsidian-style live preview, plain-text syntax (like `= Heading`, `*bold*`, or `++large++`) hides itself when your cursor is outside the span and immediately reveals the raw source when your cursor enters — while the underlying document stays 100% lossless plain text.

## Writing a Live-Preview `ViewPlugin`

A `ViewPlugin` can emit view-scoped `Decoration`s during `EditorElement::prepaint`:
- `Decoration::Line(LineStyle { ... })` styles an entire logical line (e.g., 28px H1 heading).
- `Decoration::replace(None)` hides syntax characters (`LineProjection` maps offsets bidirectionally while keeping uniform lines on the fast `WrappedLine` path).
- `Decoration::Mark(MarkStyle::default().with_font_size(px(24.0)))` automatically triggers `LaidOutLine::Rich`, aligning mixed inline font sizes on a shared typographic baseline!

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

        // Only inspect visible lines (falls back to all lines on initial frame)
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

            // Hide `= ` heading prefix unless cursor is on this line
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

            // Mixed inline font size: `++big++` renders at 24px inline!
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
                // Always advance by UTF-8 char length so slicing stays char-boundary-safe!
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

:::tip[Wrap in a Compartment for Live Toggle!]
Wrap `mini_live_preview()` inside `preview_slot.of(mini_live_preview())` so users can switch between **Live Preview** and **Raw Source** instantly via `preview_slot.reconfigure(Extension::empty())` without losing cursor position or undo history.
:::
