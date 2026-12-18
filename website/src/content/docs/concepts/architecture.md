---
title: Architecture & Rendering
description: How damirror separates headless state from GPUI rendering and stays fast on stock GPUI 0.3.
---

Most text editors grow from the inside out: a single widget accumulates syntax highlighting, folding, search bars, and custom overlays until changing anything risks breaking everything else.

`damirror` flips that model around (taking architectural inspiration from CodeMirror 6, built from scratch in Rust). The core does only two things really well — manage immutable document state and render lines cleanly on GPUI — while every higher-level feature lives outside the core as an ordinary plugin.

## Clean Crate Boundaries

Dependencies flow strictly downward, and official plugins only ever call public APIs. There are no internal backdoors, which means any plugin you write can go just as deep as the ones shipped in this repo.

```text
                       ┌──────────────────────────────────┐
                       │         damirror (facade)        │
                       │  re-exports + basic_setup()      │
                       └────────────────┬─────────────────┘
                                        │
        ┌───────────────┬───────────────┼───────────────┬───────────────┐
        ▼               ▼               ▼               ▼               ▼
┌──────────────┐ ┌──────────────┐ ┌───────────┐ ┌──────────────┐ ┌──────────────┐
│   commands   │ │   language   │ │   lint    │ │ autocomplete │ │    search    │
│ keys & undo  │ │ syntax/fold  │ │ squiggles │ │  slash menu  │ │ find/replace │
└──────┬───────┘ └──────┬───────┘ └─────┬─────┘ └──────┬───────┘ └──────┬───────┘
       └────────────────┴───────────────┼──────────────┴────────────────┘
                                        ▼
                             ┌─────────────────────┐
                             │    damirror-view    │
                             │ GPUI layout & input │
                             └──────────┬──────────┘
                                        ▼
                             ┌─────────────────────┐
                             │   damirror-state    │
                             │ Pure Rust (no GPUI) │
                             └─────────────────────┘
```

## How It Works on Stock GPUI 0.3

Stock GPUI shapes uniform text runs quickly, but it assumes every wrapped row of a paragraph shares one font size and one line height. That works well for plain code, but breaks down when a single line needs mixed inline font sizes or an embedded widget.

Instead of forking GPUI, `damirror-view` uses a two-level layout engine that gives you the fast path by default and rich layout automatically when a line needs it:

### 1. Virtualized Line Heights & Folded Blocks
Only the lines visible in the viewport (plus a small buffer) are shaped and painted on each frame. Off-screen line heights live in a Fenwick-tree `HeightMap`, so jumping to line 80,000 or editing the middle of a huge file stays `O(log N)` and smooth.

When a plugin collapses multiple lines into a folded pill or a block widget (like a flashcard), `BlockPlan` assigns the widget's measured height to the first line and `0px` to the hidden continuation lines — keeping the height map aligned with logical line numbers at all times.

### 2. Automatic Fast Path vs. Rich Line Layout
For each visible line, `damirror-view` maps between raw document bytes and visible display characters (skipping any hidden markup) and automatically picks the cheapest layout strategy:

- **Uniform fast path** *(~95% of lines)*: Uses GPUI's native wrapped text layout directly, supporting colors, weights, italics, backgrounds, wavy underlines, hidden syntax markers, and whole-line heading sizes.
- **Rich line path** *(used automatically when a line mixes inline font sizes or embeds inline GPUI widgets)*: Shapes each same-size run separately, measures inline GPUI elements, and aligns everything onto a **shared typographic baseline** with vertically centered inline widgets.

## Cursor & Hit-Testing Geometry

Cursor bugs usually happen when rendering, mouse hit-testing, and keyboard navigation compute layout slightly differently.

`damirror-view` avoids this by enforcing a single source of truth: during GPUI's `prepaint` phase, it builds an immutable `LayoutSnapshot` containing every visible soft-wrapped visual row, gutter column, and interactive widget region. Painting, click/drag selection, selection highlight rectangles, vertical `Up`/`Down` arrow movement (preserving each cursor's horizontal `goal_x`), and native OS/CJK IME positioning all read from that **exact same snapshot**.
