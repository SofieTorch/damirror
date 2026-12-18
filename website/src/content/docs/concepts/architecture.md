---
title: Architecture & Rendering
description: How damirror combines CodeMirror 6's modular crate architecture with stock GPUI 0.3 rendering.
---

## Workspace Crates & Dependency Direction

`damirror` enforces strict one-way crate boundaries so every official and third-party plugin uses the exact same public APIs (zero `pub(crate)` backdoors):

```text
                  ┌──────────────────────────────────────┐
                  │         damirror (facade)            │
                  │  re-exports + basic_setup() preset   │
                  └──────┬──────────┬──────────┬─────────┘
                         │          │          │
        ┌────────────────┘          │          └────────────────┐
        ▼                           ▼                           ▼
┌───────────────────┐    ┌──────────────────────┐    ┌──────────────────────┐
│ damirror-commands │    │damirror-autocomplete │    │   damirror-search    │
│ keymap + history  │    │ CompletionSource     │    │ Find/Replace + Mod-d │
└────────┬──────────┘    └──────────┬───────────┘    └──────────┬───────────┘
         └──────────────────────────┼───────────────────────────┘
                                    ▼
                         ┌─────────────────────┐
                         │    damirror-view    │
                         │ GPUI Element/Layout │
                         └──────────┬──────────┘
                                    ▼
                         ┌─────────────────────┐
                         │   damirror-state    │
                         │ Pure Rust (no GPUI) │
                         └─────────────────────┘
```

## Why Stock GPUI 0.3 Works Without Forking

In stock `gpui 0.3.0`:
- `TextRun` carries font family, weight, style, color, background, underline, and strikethrough — **not** `font_size`.
- `WrappedLine` assumes a single uniform `line_height` across every wrapped visual row of a paragraph.

`damirror-view` solves this cleanly with a **two-level layout engine**:

### Level 1: Virtualized `HeightMap` + `BlockPlan`
- `HeightMap` tracks estimated and exact measured line heights in an `O(log N)` Fenwick tree (handling 100k+ lines smoothly).
- `HeightMap::apply_changes` incrementally splices line heights across edits without discarding measured heading or wrapped-paragraph heights.
- `BlockPlan` handles multi-line `Decoration::Replace { block: true }` widgets (such as flashcards or folds): `start_line` stores the widget's measured height, while continuation lines `(start_line + 1)..=end_line` store `0.0` height so `HeightMap` stays 1-to-1 with logical lines.

### Level 2: Dual-Path `LaidOutLine` (`Uniform` + `Rich`)
Every visible line builds a `LineProjection` (`local_doc ↔ display_text`), and `shape_line_auto` automatically chooses:
- **`LaidOutLine::Uniform`** *(fast path, ~95% of lines)*: Uses GPUI's `WindowTextSystem::shape_text` (`WrappedLine`), including per-line heading sizes (`Decoration::Line`) and hidden live-preview markers (`LineProjection`).
- **`LaidOutLine::Rich`** *(automatic when a line has mixed inline font sizes or inline GPUI widgets)*: Shapes uniform-size text slices with `shape_line`, measures inline `AnyElement` widgets with `layout_as_root`, and packs them into variable-height `RichVisualRow`s with **shared typographic baseline alignment** (`baseline_offset`) and vertically centered inline widgets.

## The `VisualRow` Cursor Engine & Prepaint Invariant

Instead of brittle pixel-probing (`caret.y ± 2px`), `damirror-view` treats soft-wrapped **`VisualRow`** boxes as its first-class geometric unit:
- Vertical movement (`Up`/`Down`/`PageUp`/`PageDown`) steps structurally by `VisualRow` index, preserving independent per-cursor `goal_x` across headings, empty lines, wrapped paragraphs, and rich lines.
- `EditorElement::prepaint` saves an immutable `LayoutSnapshot` on `EditorView` containing every visible `VisualRow` and `InteractiveRegion`. `paint`, mouse hit-testing, selection rectangles (strict half-open intersections), and IME `bounds_for_range` all read that **exact same snapshot** — guaranteeing zero cursor drift.
