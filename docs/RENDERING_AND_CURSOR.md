# Rendering, Layout, Cursor Positioning & IME (`gpui 0.3.0`)

Cursor positioning and rich text rendering are the hardest engineering problems in a native editor. This document captures our design for solving them cleanly on **stock `gpui 0.3.0`** without forking GPUI.

---

## 1. GPUI `0.3.0` Primitives & Constraints (Lessons from `quiet-md`)

What stock `gpui 0.3.0` gives us out of the box:
- `WindowTextSystem::shape_line(text, font_size, runs, force_width) -> ShapedLine`
  - Single-line shaping with `width()`, `split_at(byte_idx)`, `x_for_index(byte_idx)`, `closest_index_for_x(x)`, `paint()`, `paint_background()`.
- `WindowTextSystem::shape_text(text, font_size, runs, wrap_width, line_clamp) -> WrappedLine`s
  - Multi-row soft-wrapping with `position_for_index(byte_idx, line_height)`, `closest_index_for_position(point, line_height)`, `paint()`.
- `TextRun` carries `len`, `font: Font` (family, weight, style), `color`, `background_color`, `underline`, `strikethrough`.
- `AnyElement` supports manual layout/prepaint/paint inside a custom `Element` (`layout_as_root`, `prepaint_at`, `paint`).
- `EntityInputHandler` + `ElementInputHandler` integrate natively with macOS/Windows/Linux keyboard input and IME.

**The constraint `quiet-md` hit:**
- `TextRun` does **not** carry a `font_size` field—`font_size` is a single argument to `shape_line` / `shape_text`.
- `WrappedLine` assumes a **uniform `line_height`** across every wrapped visual row of a paragraph. `quiet-md` worked around this by vendoring and patching GPUI (`WrappedLine::paint_rows`).

**How `damirror` solves this on stock GPUI:** A two-level layout engine (`HeightMap` + `LaidOutLine` dual path) described below.

---

## 2. Two-Level Rich Layout Engine

### Level 1: Vertical Document Virtualization (`HeightMap` + `BlockPlan`)
Large files (100k+ lines) cannot be shaped upfront. Document heights are tracked 1-to-1 with logical lines in an `O(log N)` Fenwick tree (`HeightMap`), combined with a `BlockPlan` built from `block: true` decorations (`crates/damirror-view/src/display_map.rs`):
- **Normal logical lines:** Each line can specify its **own** base `font_size`, `line_height`, top/bottom padding, background, and border via `Decoration::Line`, plus optional attached block widgets above (`side < 0`) or below (`side >= 0`) via `Decoration::Widget { block: true }`.
- **Multi-line block replacements (`BlockReplacement`):** `Decoration::Replace { block: true }` collapses `start_line..=end_line` into a single interactive GPUI `AnyElement` (or fold). `start_line` records the widget's measured height in `HeightMap`, while continuation lines `(start_line + 1)..=end_line` record `0.0` height so `HeightMap` stays 1-to-1 with logical lines while preserving exact `y_of_line` and `total_height`.

Unmeasured lines use an estimated default height; as lines scroll into view and are shaped, their exact measured heights update `HeightMap` incrementally, and document edits splice line heights via `HeightMap::apply_changes` without resetting measured lines. Only the visible viewport (plus overscan) is shaped or laid out each frame.

### Level 2: Per-Line Layout (`LaidOutLine` Dual Path + `LineProjection`)
Every visible logical line first builds a `LineProjection` (mapping `local_doc` bytes ↔ `display_text` bytes across inline `Decoration::Replace` / `Decoration::Widget` spans), then `shape_line_auto` selects the optimal `LaidOutLine` variant:

```rust
pub enum LaidOutLine {
    /// Fast path (~95% of lines: code, plain text, headings with one font size,
    /// and live-preview lines with hidden markers via `LineProjection`).
    /// Delegates directly to GPUI's `WindowTextSystem::shape_text`.
    Uniform {
        wrapped: Arc<WrappedLine>,
        projection: LineProjection,
        rows: Vec<LineVisualRow>,
        line_height: Pixels,
        padding_top: Pixels,
        padding_bottom: Pixels,
        text_len: usize,
        display_len: usize,
    },

    /// Rich inline path (used automatically when a line has mixed inline font sizes
    /// OR inline widgets such as checkboxes, badges, inline math, superscripts).
    /// Shapes uniform-size text chunks with `shape_line`, measures inline `AnyElement`
    /// widgets with `layout_as_root`, and packs segments into variable-height
    /// `RichVisualRow`s with shared typographic baseline alignment (`baseline_offset`).
    Rich {
        rows: Vec<LineVisualRow>,
        rich_rows: Vec<RichVisualRow>,
        padding_top: Pixels,
        padding_bottom: Pixels,
        text_len: usize,
    },
}
```

Both variants expose the exact same `VisualRow` geometry interface (`rows()`, `height()`, `sub_row_for_local_offset`, `x_for_local_offset_in_row`, `local_offset_for_x_in_row`, `caret_for_offset`, `sub_row_for_local_y`), so cursor navigation, selection rectangles, mouse hit-testing, and IME bounds work identically across both paths.

---

## 3. First-Class `VisualRow` Model & Cursor Motion Architecture

Serious text engines—**CodeMirror 6** (`view/src/cursor.ts` + `SelectionRange.goalColumn`), **Zed** (`WrapMap` + `DisplayPoint` + `SelectionGoal`), and **Chromium Blink LayoutNG** (`InlineCursor` + `LineBoxFragment`)—never navigate vertically by probing arbitrary screen pixels (e.g., `caret.y ± 2px`), because line padding, margins, borders, block widgets, and variable heights break pixel probing.

Instead, `damirror` treats **soft-wrapped visual rows (`VisualRow`)** as the fundamental geometric unit:

### 3.1 The Coordinate Pipeline
```text
Document Space (usize UTF-8 byte offset in Rope)
       │
       │  DisplayMap (Phase 4+: folds, tabs, Decoration::Replace, inline widgets)
       ▼
Logical Line (`LineInfo` + `LaidOutLine`)
       │
       │  Explicit `VisualRow` sequence (extracted from GPUI `LineLayout` + `wrap_boundaries`)
       ▼
1D Row Horizontal Space (`content_x: Pixels` <-> `local_byte` via `LineLayout::x_for_index` / `closest_index_for_x`)
```

### 3.2 `VisualRow`
Each `LaidOutLine` materializes one or more `VisualRow`s representing its exact wrapped glyph boxes (strictly excluding `padding_top` / `padding_bottom`):
- `(line_index, sub_row)` — logical line & wrapped sub-row index.
- `local_range` / `doc_range` — UTF-8 byte span covered by this visual row (excluding `\n`).
- `ends_with_soft_wrap` / `is_last_in_line` — distinguishes soft-wrap breaks from hard newlines.
- `unwrapped_start_x` / `width` — 1D horizontal window into GPUI’s `LineLayout`, so `x_for_offset` and `offset_for_x` are exact mathematical inverses on each individual row (zero 2D Y-rounding drift).
- `(x_origin, y_top, height)` — screen-space glyph box bounds.

### 3.3 Unified Operations Over `VisualRow`
Every cursor and selection operation queries the exact same `VisualRow` abstraction (`crates/damirror-view/src/cursor.rs`):
1. **Vertical motion (`Up`/`Down`/`PageUp`/`PageDown`):**
   - Each `SelectionRange` stores its own content-local `goal_x: Option<f32>` (matching CodeMirror 6’s `SelectionRange.goalColumn` so multi-cursor vertical motion preserves independent goals per cursor).
   - Steps structurally by **`VisualRow` index** (`row_idx - 1` / `row_idx + 1`), completely bypassing padding, borders, and block widgets.
   - When stepping past the top/bottom edge of currently visible lines, shapes the target off-screen line on demand via `Window` so `goal_x` projection stays pixel-exact across wrapped paragraphs and headings.
   - Clamps cleanly on short or empty lines while preserving `goal_x` across consecutive vertical moves; clears `goal_x` on any horizontal move, click, or edit.
2. **Visual line boundaries (`Cmd+Left`/`Cmd+Right`, `Home`/`End`):**
   - Jumps to `row.doc_range.start` (`Affinity::Downstream`) or `row.doc_range.end` (`Affinity::Upstream` when `ends_with_soft_wrap`, so the caret stays visually at the end of the wrapped row).
3. **Mouse hit-testing & multi-click selection:**
   - Resolves the owning `VisibleLine` and clamps clicks inside `padding_top`/`padding_bottom` to its first/last `VisualRow`, then projects `window_x - row.x_origin` horizontally in 1D.
   - **Double-click:** Word range (`word_range_at`).
   - **Triple-click:** Configurable via `TripleClickBehavior` facet — defaults to **visual line** (`visual_row.doc_range`, dragging extends visual-row by visual-row).
   - **Quadruple-click:** Full logical line / paragraph (`line_info.range_with_newline()`).
4. **Carets, selection rectangles, and IME `bounds_for_range`:**
   - All read directly from `VisualRow` geometry, guaranteeing zero drift between glyphs, clicks, carets, selections, and IME popups.

---

## 4. The Prepaint-Cache Rendering Invariant (Zero Cursor Drift)

`EditorElement` implements GPUI’s 3-phase `Element` trait (`request_layout` → `prepaint` → `paint`):

1. **`request_layout`**: Claim the editor’s layout bounds.
2. **`prepaint`**:
   - Determine the visible vertical range from `scroll_offset` and viewport height via `HeightMap`.
   - Query `DecorationsFacet` for only the visible document range.
   - Fetch or build `LaidOutLine` entries from the line layout cache (keyed by `(line_content_hash, wrap_width, decoration_hash)`).
   - For visible block/inline `Widget`s and anchored `TooltipFacet` overlays, call `to_element(...)` / `build(...)`, `layout_as_root(...)`, and `prepaint_at(origin, window, cx)`, recording their screen bounds in `LayoutSnapshot::interactive_regions` so editor mouse handlers never hijack clicks inside interactive GPUI widgets.
   - Save an immutable **`LayoutSnapshot`** (visible line bounds, `VisualRow` table, `LaidOutLine` handles, and `interactive_regions`) on `EditorView`.
3. **`paint`**:
   - Register platform text input via `window.handle_input(&focus_handle, ElementInputHandler::new(bounds, entity), cx)`.
   - Paint in strict z-order using the exact `LayoutSnapshot` computed in `prepaint`:
     1. Gutters (`GutterFacet`)
     2. Line backgrounds & left borders
     3. Selection highlight rectangles (strict half-open `VisualRow` intersections)
     4. Text runs (`WrappedLine::paint` on `Uniform`, baseline-aligned `ShapedLine::paint` on `Rich`, including IME marked-text underlines)
     5. Inline & block widget `AnyElement`s (`element.paint(window, cx)`)
     6. Caret(s) (respecting blink state)
     7. Vertical scrollbar thumb
     8. Floating anchored tooltips (`TooltipFacet`), while docked `PanelFacet` bars wrap `EditorElement` inside `EditorView::render`.

Mouse clicks/drags (`on_mouse_down` / `on_mouse_move`) and `EntityInputHandler::bounds_for_range` query **that same `LayoutSnapshot`**, guaranteeing that rendered glyphs, hit-testing, carets, and IME popups stay pixel-aligned.

---

## 5. Cursor & IME Edge Cases (Designed From Day 1)

| Edge Case | Strategy |
| :--- | :--- |
| **Grapheme clusters** (emojis, accents, ZWJ sequences) | Horizontal cursor stepping & Backspace/Delete step by extended grapheme clusters via `unicode-segmentation`, never raw UTF-8 bytes or Rust `char`s. |
| **UTF-8 vs. UTF-16 (IME)** | Internal state is UTF-8 byte offsets. `EntityInputHandler` converts at the boundary using `ropey`’s `O(log N)` `byte_to_utf16_cu` / `utf16_cu_to_byte`. |
| **Sticky horizontal goal (`goal_x`)** | Vertical cursor motion (Up/Down/PageUp/PageDown) preserves `goal_x: Option<Pixels>` (pixel X, not column index—essential for proportional fonts, CJK, and mixed heading sizes). Cleared on horizontal movement or edits. |
| **Soft-wrap affinity** | Each `SelectionRange` stores `Affinity::Upstream | Downstream` so `End`/`Home` and clicking at the end of a wrapped visual row place the caret on the right visual row. |
| **IME composition (marked text)** | `replace_and_mark_text_in_range` stores an active `marked_range: Option<Range<usize>>` on `EditorView`, renders an underline, and returns the exact screen `Bounds<Pixels>` in `bounds_for_range` so macOS/Windows candidate popups anchor directly beneath the caret. |
| **Hidden / replaced syntax (`AtomicRanges`)** | When plugins hide syntax (e.g. `= ` or `**`) or replace text with a widget, they contribute those spans to `AtomicRangesFacet` so arrow keys skip cleanly across hidden spans instead of getting stuck inside invisible characters. |
| **Double / triple click & word motion** | Categorize characters (word, punctuation, whitespace) using Unicode properties; drag-selection extends cleanly by word or line granularity. |
