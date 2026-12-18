//! Virtualized vertical [`HeightMap`] (Fenwick tree), dual-path per-line [`LaidOutLine`]
//! (`Uniform` via GPUI `WrappedLine` + `Rich` via GPUI `ShapedLine` for mixed inline font
//! sizes & inline GPUI `AnyElement` widgets), explicit [`LineVisualRow`] / [`VisualRow`]
//! boxes, and [`LayoutSnapshot`] caching.

use std::ops::Range;
use std::sync::Arc;

use damirror_state::{Affinity, Assoc, ChangeSet, EditorState, LineInfo, RangeSet, Text};
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Entity, Font, FontFeatures, FontStyle, FontWeight,
    Hsla, Pixels, Point, ShapedLine, SharedString, Size, TextRun, UnderlineStyle, Window,
    WrappedLine, point, px, size,
};

use crate::decoration::{Decoration, LineStyle, MarkStyle};
use crate::display_map::{LinePiece, LineProjection};
use crate::theme::EditorTheme;
use crate::view::EditorView;

// ---------------------------------------------------------------------------
// HeightMap — O(log N) Fenwick tree for variable-height virtualized lines
// ---------------------------------------------------------------------------

/// Tracks estimated and exact measured vertical heights for every logical line
/// in `O(log N)` query and update time via a Binary Indexed Tree (Fenwick tree).
///
/// Continuation lines hidden inside a multi-line `Decoration::Replace { block: true }`
/// store height `0.0` so `HeightMap` remains 1-to-1 with logical lines while preserving
/// exact `y_of_line` and `total_height`.
#[derive(Clone, Debug)]
pub struct HeightMap {
    heights: Vec<f32>,
    bit: Vec<f32>,
    default_height: f32,
}

impl HeightMap {
    /// Initializes a `HeightMap` for `line_count` lines using `default_height` as estimate.
    pub fn new(line_count: usize, default_height: Pixels) -> Self {
        let count = line_count.max(1);
        let h = f32::from(default_height).max(1.0);
        let mut map = Self {
            heights: vec![h; count],
            bit: vec![0.0; count + 1],
            default_height: h,
        };
        map.rebuild_bit();
        map
    }

    /// Resets the height map for a new line count or default line height.
    pub fn reset(&mut self, line_count: usize, default_height: Pixels) {
        let count = line_count.max(1);
        let h = f32::from(default_height).max(1.0);
        self.default_height = h;
        self.heights.clear();
        self.heights.resize(count, h);
        self.bit.clear();
        self.bit.resize(count + 1, 0.0);
        self.rebuild_bit();
    }

    /// Incrementally updates `HeightMap` in response to a document `ChangeSet`,
    /// preserving the exact measured heights of all untouched lines above and below
    /// each edited range (matching CodeMirror 6's `HeightMap::applyChanges`).
    pub fn apply_changes(
        &mut self,
        old_doc: &Text,
        new_doc: &Text,
        changes: &ChangeSet,
        default_height: Pixels,
    ) {
        let h = f32::from(default_height).max(1.0);
        self.default_height = h;
        let new_count = new_doc.len_lines().max(1);

        if self.heights.len() != old_doc.len_lines().max(1) {
            self.reset(new_count, default_height);
            return;
        }
        if changes.is_empty() {
            return;
        }

        let mut line_splices: Vec<(usize, usize, usize)> = Vec::new();
        changes.iter_changes(|from_a, to_a, from_b, to_b, _| {
            let old_start = old_doc.line_of_byte(from_a);
            let old_end = old_doc.line_of_byte(to_a);
            let new_start = new_doc.line_of_byte(from_b);
            let new_end = new_doc.line_of_byte(to_b);
            let new_line_span = new_end - new_start + 1;

            if let Some(last) = line_splices.last_mut()
                && old_start <= last.1
            {
                last.1 = old_end;
                last.2 = last.2 + new_line_span - 1;
            } else {
                line_splices.push((old_start, old_end, new_line_span));
            }
        });

        let mut line_count_changed = self.heights.len() != new_count;
        for &(old_start, old_end, new_span) in &line_splices {
            let old_span = old_end - old_start + 1;
            if old_span != new_span {
                line_count_changed = true;
                break;
            }
        }
        // Fast path for same-line edits (99% of typing): no line indices shifted and
        // measured heights remain valid, so skip the O(N) Fenwick tree rebuild completely.
        if !line_count_changed {
            return;
        }

        if line_splices.len() <= 2 {
            for (old_start, old_end, new_span) in line_splices.into_iter().rev() {
                let old_span = old_end - old_start + 1;
                if old_span == 1 && new_span == 1 {
                    continue;
                }
                if old_span == 1 && new_span > 1 {
                    let insert_at = (old_start + 1).min(self.heights.len());
                    self.heights
                        .splice(insert_at..insert_at, std::iter::repeat_n(h, new_span - 1));
                } else {
                    let end_excl = (old_end + 1).min(self.heights.len());
                    self.heights
                        .splice(old_start..end_excl, std::iter::repeat_n(h, new_span));
                }
            }
        } else {
            // Single-pass O(N) rebuild for large multi-cursor / batch line edits.
            let mut next_heights = Vec::with_capacity(new_count);
            let mut cursor = 0usize;
            for (old_start, old_end, new_span) in line_splices {
                let old_span = old_end - old_start + 1;
                if old_span == 1 && new_span == 1 {
                    continue;
                }
                if old_span == 1 && new_span > 1 {
                    let keep_end = (old_start + 1).min(self.heights.len());
                    if cursor < keep_end {
                        next_heights.extend_from_slice(&self.heights[cursor..keep_end]);
                        cursor = keep_end;
                    }
                    next_heights.extend(std::iter::repeat_n(h, new_span - 1));
                } else {
                    let prefix_end = old_start.min(self.heights.len());
                    if cursor < prefix_end {
                        next_heights.extend_from_slice(&self.heights[cursor..prefix_end]);
                    }
                    next_heights.extend(std::iter::repeat_n(h, new_span));
                    cursor = (old_end + 1).min(self.heights.len());
                }
            }
            if cursor < self.heights.len() {
                next_heights.extend_from_slice(&self.heights[cursor..]);
            }
            self.heights = next_heights;
        }

        if self.heights.len() != new_count {
            self.heights.resize(new_count, h);
        }
        self.bit.resize(self.heights.len() + 1, 0.0);
        self.rebuild_bit();
    }

    /// Ensures `len()` matches `line_count` (preserving existing heights if count didn't change).
    pub fn sync_line_count(&mut self, line_count: usize, default_height: Pixels) {
        let count = line_count.max(1);
        let h = f32::from(default_height).max(1.0);
        if self.heights.len() != count || (self.default_height - h).abs() > 0.01 {
            self.reset(count, default_height);
        }
    }

    fn rebuild_bit(&mut self) {
        let n = self.heights.len();
        self.bit.fill(0.0);
        for i in 1..=n {
            self.bit[i] += self.heights[i - 1];
            let parent = i + i.isolate_lowest_one();
            if parent <= n {
                self.bit[parent] += self.bit[i];
            }
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.heights.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.heights.is_empty()
    }

    /// Updates line `index`'s measured height in `O(log N)` time (allows `0.0` for folded lines).
    pub fn set_height(&mut self, index: usize, height: Pixels) -> bool {
        if index >= self.heights.len() {
            return false;
        }
        let h = f32::from(height).max(0.0);
        let delta = h - self.heights[index];
        if delta.abs() < 0.01 {
            return false;
        }
        self.heights[index] = h;
        let mut i = index + 1;
        let n = self.heights.len();
        while i <= n {
            self.bit[i] += delta;
            i += i.isolate_lowest_one();
        }
        true
    }

    #[inline]
    pub fn line_height(&self, index: usize) -> Pixels {
        px(self
            .heights
            .get(index)
            .copied()
            .unwrap_or(self.default_height))
    }

    /// Cumulative Y offset of the top of `line_index` in `O(log N)`.
    pub fn y_of_line(&self, line_index: usize) -> Pixels {
        let mut i = line_index.min(self.heights.len());
        let mut sum = 0.0f32;
        while i > 0 {
            sum += self.bit[i];
            i -= i.isolate_lowest_one();
        }
        px(sum)
    }

    /// Total document content height across all lines in `O(log N)`.
    #[inline]
    pub fn total_height(&self) -> Pixels {
        self.y_of_line(self.heights.len())
    }

    /// Finds `(line_index, line_top_y)` containing vertical coordinate `y` in `O(log N)`.
    pub fn line_at_y(&self, y: Pixels) -> (usize, Pixels) {
        let target = f32::from(y);
        if target <= 0.0 || self.heights.is_empty() {
            return (0, px(0.0));
        }

        let n = self.heights.len();
        let mut idx = 0usize;
        let mut acc = 0.0f32;
        let mut step = 1usize;
        while (step << 1) <= n {
            step <<= 1;
        }

        while step > 0 {
            let next = idx + step;
            if next <= n && acc + self.bit[next] <= target {
                idx = next;
                acc += self.bit[next];
            }
            step >>= 1;
        }

        if idx >= n {
            let last = n - 1;
            return (last, self.y_of_line(last));
        }
        (idx, px(acc))
    }
}

// ---------------------------------------------------------------------------
// First-Class VisualRow Model & Dual-Path LaidOutLine (Uniform + Rich)
// ---------------------------------------------------------------------------

/// Line-local geometry for one wrapped visual row inside a [`LaidOutLine`].
#[derive(Clone, Debug)]
pub struct LineVisualRow {
    /// 0-based wrapped sub-row index within its logical line.
    pub sub_row: usize,
    /// Document-local UTF-8 byte range `[from, to)` covered by this visual row (excluding `\n`).
    pub local_range: Range<usize>,
    /// Display-text byte range inside `WrappedLine` (used by `Uniform` path when syntax is hidden).
    pub disp_range: Range<usize>,
    /// True if this row terminates at a soft-wrap boundary (not a hard newline / EOF).
    pub ends_with_soft_wrap: bool,
    /// True if this is the last visual row of its logical line.
    pub is_last_in_line: bool,
    /// Starting X inside `WrappedLine::unwrapped_layout` (0 for `Rich` rows).
    pub unwrapped_start_x: Pixels,
    /// Rendered advance width of glyphs/widgets on this visual row.
    pub width: Pixels,
    /// Vertical top of this row's box relative to the logical line's outer top
    /// (already offset by `padding_top`).
    pub y_local_top: Pixels,
    /// Height of this visual row's box.
    pub height: Pixels,
}

/// Screen-positioned visual (soft-wrapped) row stored inside [`LayoutSnapshot`].
#[derive(Clone, Debug)]
pub struct VisualRow {
    pub visual_index: usize,
    pub visible_line_index: usize,
    pub line_index: usize,
    pub sub_row: usize,
    pub local_range: Range<usize>,
    pub doc_range: Range<usize>,
    pub ends_with_soft_wrap: bool,
    pub is_last_in_line: bool,
    pub width: Pixels,
    pub y_top: Pixels,
    pub height: Pixels,
    pub x_origin: Pixels,
}

/// One segment inside a [`RichVisualRow`] (`LaidOutLine::Rich`).
#[derive(Clone)]
pub enum RichSegment {
    /// Uniform-font-size text chunk shaped with GPUI [`ShapedLine`].
    Text {
        local_doc_range: Range<usize>,
        x_offset: Pixels,
        width: Pixels,
        line_height: Pixels,
        shaped: Arc<ShapedLine>,
    },
    /// Inline GPUI `AnyElement` widget (`Decoration::Widget` or `Decoration::Replace`).
    Widget {
        local_doc_range: Range<usize>,
        x_offset: Pixels,
        width: Pixels,
        height: Pixels,
    },
}

/// One variable-height visual row inside [`LaidOutLine::Rich`].
#[derive(Clone)]
pub struct RichVisualRow {
    pub y_local_top: Pixels,
    pub height: Pixels,
    pub width: Pixels,
    /// Shared typographic baseline relative to `y_local_top` (computed from the
    /// tallest `ShapedLine::ascent` / `descent` on this row) so mixed font sizes
    /// sit cleanly on the same baseline.
    pub baseline_offset: Pixels,
    pub segments: Vec<RichSegment>,
}

/// Pixel geometry for a caret relative to its logical line's outer top-left corner.
#[derive(Clone, Copy, Debug)]
pub struct CaretGeometry {
    pub origin: Point<Pixels>,
    pub height: Pixels,
    pub sub_row: usize,
}

/// Shaped, wrapped representation of a single logical source line.
#[derive(Clone)]
pub enum LaidOutLine {
    /// Fast path (~95% of lines: code, plain prose, headings with one font size,
    /// and live-preview lines with hidden markers via `LineProjection`).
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
    /// Rich inline path: mixed inline font sizes and/or interactive inline GPUI
    /// `AnyElement` widgets packed into variable-height visual rows on stock GPUI.
    Rich {
        rows: Vec<LineVisualRow>,
        rich_rows: Vec<RichVisualRow>,
        padding_top: Pixels,
        padding_bottom: Pixels,
        text_len: usize,
    },
}

impl LaidOutLine {
    /// Explicit visual (soft-wrapped) rows comprising this logical line (always `>= 1`).
    #[inline]
    pub fn rows(&self) -> &[LineVisualRow] {
        match self {
            Self::Uniform { rows, .. } | Self::Rich { rows, .. } => rows,
        }
    }

    #[inline]
    pub fn visual_row_count(&self) -> usize {
        self.rows().len()
    }

    /// Total vertical height of this line including `padding_top` and `padding_bottom`.
    pub fn height(&self) -> Pixels {
        match self {
            Self::Uniform {
                rows,
                line_height,
                padding_top,
                padding_bottom,
                ..
            } => *padding_top + *line_height * (rows.len() as f32) + *padding_bottom,
            Self::Rich {
                rich_rows,
                padding_top,
                padding_bottom,
                ..
            } => {
                let rows_h = rich_rows
                    .iter()
                    .map(|r| r.height)
                    .fold(px(0.0), |a, b| a + b);
                *padding_top + rows_h + *padding_bottom
            }
        }
    }

    /// Resolves which visual sub-row (`0..self.visual_row_count()`) contains `(local_byte, affinity)`.
    pub fn sub_row_for_local_offset(&self, local_byte: usize, affinity: Affinity) -> usize {
        let rows = self.rows();
        let text_len = match self {
            Self::Uniform { text_len, .. } | Self::Rich { text_len, .. } => *text_len,
        };
        let idx = local_byte.min(text_len);

        for row in rows {
            if idx < row.local_range.end {
                return row.sub_row;
            }
            if idx == row.local_range.end
                && (!row.ends_with_soft_wrap || affinity == Affinity::Upstream)
            {
                return row.sub_row;
            }
        }
        rows.len().saturating_sub(1)
    }

    /// Returns the content-local horizontal X (relative to text left edge) of `local_byte`
    /// within visual row `sub_row`.
    pub fn x_for_local_offset_in_row(&self, sub_row: usize, local_byte: usize) -> Pixels {
        match self {
            Self::Uniform {
                wrapped,
                projection,
                rows,
                ..
            } => {
                let row = &rows[sub_row.min(rows.len() - 1)];
                if local_byte <= row.local_range.start {
                    px(0.0)
                } else if local_byte >= row.local_range.end {
                    row.width
                } else {
                    let disp = projection.local_doc_to_display(local_byte, Assoc::After);
                    (wrapped.unwrapped_layout.x_for_index(disp) - row.unwrapped_start_x)
                        .clamp(px(0.0), row.width)
                }
            }
            Self::Rich {
                rows, rich_rows, ..
            } => {
                let idx = sub_row.min(rows.len() - 1);
                let row = &rows[idx];
                let rrow = &rich_rows[idx];
                if local_byte <= row.local_range.start {
                    return px(0.0);
                }
                if local_byte >= row.local_range.end {
                    return row.width;
                }
                for seg in &rrow.segments {
                    match seg {
                        RichSegment::Text {
                            local_doc_range,
                            x_offset,
                            width,
                            shaped,
                            ..
                        } => {
                            if local_byte < local_doc_range.start {
                                return *x_offset;
                            }
                            if local_byte <= local_doc_range.end {
                                let rel = local_byte - local_doc_range.start;
                                return (*x_offset + shaped.x_for_index(rel))
                                    .clamp(*x_offset, *x_offset + *width);
                            }
                        }
                        RichSegment::Widget {
                            local_doc_range,
                            x_offset,
                            width,
                            ..
                        } => {
                            if local_byte <= local_doc_range.start {
                                return *x_offset;
                            }
                            if local_byte <= local_doc_range.end {
                                return *x_offset + *width;
                            }
                        }
                    }
                }
                rrow.width
            }
        }
    }

    /// Projects a content-local horizontal coordinate `content_x` strictly onto visual row
    /// `sub_row`, returning `(local_byte, Affinity)` snapped to a valid grapheme boundary.
    pub fn local_offset_for_x_in_row(
        &self,
        sub_row: usize,
        content_x: Pixels,
        doc: &Text,
        line_from: usize,
    ) -> (usize, Affinity) {
        match self {
            Self::Uniform {
                wrapped,
                projection,
                rows,
                ..
            } => {
                let row = &rows[sub_row.min(rows.len() - 1)];
                if row.disp_range.is_empty() || content_x <= px(0.0) {
                    return (row.local_range.start, Affinity::Downstream);
                }
                if content_x >= row.width {
                    let affinity = if row.ends_with_soft_wrap {
                        Affinity::Upstream
                    } else {
                        Affinity::Downstream
                    };
                    return (row.local_range.end, affinity);
                }

                let raw_disp = wrapped
                    .unwrapped_layout
                    .closest_index_for_x(row.unwrapped_start_x + content_x)
                    .clamp(row.disp_range.start, row.disp_range.end);
                let doc_local = projection
                    .display_to_local_doc(raw_disp)
                    .clamp(row.local_range.start, row.local_range.end);
                let snapped = snap_local_to_grapheme(doc, line_from, doc_local, &row.local_range);

                let affinity = if snapped == row.local_range.end && row.ends_with_soft_wrap {
                    Affinity::Upstream
                } else {
                    Affinity::Downstream
                };
                (snapped, affinity)
            }
            Self::Rich {
                rows, rich_rows, ..
            } => {
                let idx = sub_row.min(rows.len() - 1);
                let row = &rows[idx];
                let rrow = &rich_rows[idx];
                if rrow.segments.is_empty() || content_x <= px(0.0) {
                    return (row.local_range.start, Affinity::Downstream);
                }
                if content_x >= row.width {
                    let affinity = if row.ends_with_soft_wrap {
                        Affinity::Upstream
                    } else {
                        Affinity::Downstream
                    };
                    return (row.local_range.end, affinity);
                }

                for seg in &rrow.segments {
                    match seg {
                        RichSegment::Text {
                            local_doc_range,
                            x_offset,
                            width,
                            shaped,
                            ..
                        } => {
                            if content_x <= *x_offset + *width {
                                let rel = shaped
                                    .closest_index_for_x((content_x - *x_offset).max(px(0.0)));
                                let doc_local = (local_doc_range.start + rel)
                                    .clamp(local_doc_range.start, local_doc_range.end);
                                let snapped = snap_local_to_grapheme(
                                    doc,
                                    line_from,
                                    doc_local,
                                    &row.local_range,
                                );
                                let aff =
                                    if snapped == row.local_range.end && row.ends_with_soft_wrap {
                                        Affinity::Upstream
                                    } else {
                                        Affinity::Downstream
                                    };
                                return (snapped, aff);
                            }
                        }
                        RichSegment::Widget {
                            local_doc_range,
                            x_offset,
                            width,
                            ..
                        } => {
                            if content_x <= *x_offset + *width {
                                let pos = if content_x < *x_offset + *width * 0.5 {
                                    local_doc_range.start
                                } else {
                                    local_doc_range.end
                                };
                                let aff = if pos == row.local_range.end && row.ends_with_soft_wrap {
                                    Affinity::Upstream
                                } else {
                                    Affinity::Downstream
                                };
                                return (pos, aff);
                            }
                        }
                    }
                }

                let aff = if row.ends_with_soft_wrap {
                    Affinity::Upstream
                } else {
                    Affinity::Downstream
                };
                (row.local_range.end, aff)
            }
        }
    }

    pub fn caret_for_offset(&self, local_byte: usize, affinity: Affinity) -> CaretGeometry {
        let sub_row = self.sub_row_for_local_offset(local_byte, affinity);
        let row = &self.rows()[sub_row];
        let x = self.x_for_local_offset_in_row(sub_row, local_byte);
        CaretGeometry {
            origin: point(x, row.y_local_top),
            height: row.height,
            sub_row,
        }
    }

    pub fn sub_row_for_local_y(&self, local_y: Pixels) -> usize {
        let rows = self.rows();
        for row in rows {
            if local_y < row.y_local_top + row.height {
                return row.sub_row;
            }
        }
        rows.len().saturating_sub(1)
    }
}

fn snap_local_to_grapheme(
    doc: &Text,
    line_from: usize,
    local_byte: usize,
    row_range: &Range<usize>,
) -> usize {
    if local_byte <= row_range.start {
        return row_range.start;
    }
    if local_byte >= row_range.end {
        return row_range.end;
    }
    let abs = line_from + local_byte;
    let floored = doc.floor_char_boundary(abs);
    let prev = doc.prev_grapheme(floored);
    let next = doc.next_grapheme(prev);
    if next == abs {
        return local_byte;
    }
    let prev_local = prev.saturating_sub(line_from).max(row_range.start);
    let next_local = next.saturating_sub(line_from).min(row_range.end);
    if local_byte.saturating_sub(prev_local) <= next_local.saturating_sub(local_byte) {
        prev_local
    } else {
        next_local
    }
}

fn build_uniform_visual_rows(
    wrapped: &WrappedLine,
    projection: &LineProjection,
    line_height: Pixels,
    padding_top: Pixels,
) -> Vec<LineVisualRow> {
    let layout = &wrapped.unwrapped_layout;
    let boundaries = wrapped.wrap_boundaries();
    let row_count = boundaries.len() + 1;
    let disp_len = if projection.is_identity {
        projection.doc_len
    } else {
        projection.display_text.len()
    };

    let mut boundary_pts: Vec<(usize, Pixels)> = Vec::with_capacity(boundaries.len());
    for b in boundaries {
        let (byte_idx, x) = layout
            .runs
            .get(b.run_ix)
            .and_then(|run| run.glyphs.get(b.glyph_ix))
            .map(|glyph| (glyph.index.min(disp_len), glyph.position.x))
            .unwrap_or((disp_len, layout.width));
        boundary_pts.push((byte_idx, x));
    }

    let mut rows = Vec::with_capacity(row_count);
    for sub_row in 0..row_count {
        let (disp_start, start_x) = if sub_row == 0 {
            (0usize, px(0.0))
        } else {
            boundary_pts[sub_row - 1]
        };
        let (disp_end, end_x) = if sub_row < boundary_pts.len() {
            boundary_pts[sub_row]
        } else {
            (disp_len, layout.width)
        };
        let disp_end = disp_end.max(disp_start);

        let local_start = if sub_row == 0 {
            0
        } else {
            projection.display_to_local_doc(disp_start)
        };
        let local_end = if sub_row + 1 == row_count {
            projection.doc_len
        } else {
            projection.display_to_local_doc(disp_end)
        };

        rows.push(LineVisualRow {
            sub_row,
            local_range: local_start..local_end.max(local_start),
            disp_range: disp_start..disp_end,
            ends_with_soft_wrap: sub_row < boundary_pts.len(),
            is_last_in_line: sub_row + 1 == row_count,
            unwrapped_start_x: start_x,
            width: (end_x - start_x).max(px(0.0)),
            y_local_top: padding_top + line_height * (sub_row as f32),
            height: line_height,
        });
    }

    rows
}

// ---------------------------------------------------------------------------
// Line Styling, TextRun Construction, Uniform & Rich Shaping
// ---------------------------------------------------------------------------

pub fn collect_line_decorations(
    decorations: &[RangeSet<Decoration>],
    line_info: LineInfo,
) -> (LineStyle, Vec<(Range<usize>, &MarkStyle)>) {
    let mut line_style = LineStyle::default();
    let mut marks = Vec::new();

    // Iterate in reverse so higher-precedence decoration sets (at the front of `decorations`)
    // are merged last and override lower-precedence styles.
    for set in decorations.iter().rev() {
        for entry in set.iter_between(line_info.from, line_info.to) {
            match &entry.value {
                Decoration::Line(ls) => {
                    if entry.from == line_info.from {
                        line_style.merge(ls);
                    }
                }
                Decoration::Mark(ms) => {
                    let start = entry.from.max(line_info.from);
                    let end = entry.to.min(line_info.to);
                    if start < end {
                        marks.push(((start - line_info.from)..(end - line_info.from), ms));
                    }
                }
                Decoration::Widget { .. } | Decoration::Replace { .. } => {}
            }
        }
    }

    (line_style, marks)
}

pub fn build_text_runs(
    line_text: &str,
    theme: &EditorTheme,
    line_style: &LineStyle,
    marks: &[(Range<usize>, &MarkStyle)],
    ime_local_range: Option<Range<usize>>,
) -> Vec<TextRun> {
    let len = line_text.len();
    if len == 0 {
        return Vec::new();
    }

    let base_family = line_style
        .font_family
        .clone()
        .unwrap_or_else(|| theme.font_family.clone());
    let base_weight = line_style.font_weight.unwrap_or(FontWeight::NORMAL);
    let base_style = line_style.font_style.unwrap_or(FontStyle::Normal);
    let base_color = line_style.color.unwrap_or(theme.foreground);

    let mut cuts = Vec::with_capacity(2 + marks.len() * 2 + 2);
    cuts.push(0);
    cuts.push(len);

    // Pre-clamp marks and sort start events by `(start, orig_idx)` for sweep-line evaluation.
    let mut clamped_marks: Vec<(usize, usize, usize)> = Vec::with_capacity(marks.len());
    for (idx, (range, _)) in marks.iter().enumerate() {
        let a = snap_to_char_boundary(line_text, range.start.min(len));
        let b = snap_to_char_boundary(line_text, range.end.min(len));
        if a < b {
            cuts.push(a);
            cuts.push(b);
            clamped_marks.push((a, b, idx));
        }
    }
    if let Some(ime) = &ime_local_range {
        let a = snap_to_char_boundary(line_text, ime.start.min(len));
        let b = snap_to_char_boundary(line_text, ime.end.min(len));
        if a < b {
            cuts.push(a);
            cuts.push(b);
        }
    }

    cuts.sort_unstable();
    cuts.dedup();
    clamped_marks.sort_unstable_by_key(|&(a, _, idx)| (a, idx));

    let mut runs = Vec::with_capacity(cuts.len().saturating_sub(1));
    let mut active: Vec<(usize, usize)> = Vec::new(); // `(orig_idx, end)` kept sorted by `orig_idx`
    let mut next_mark = 0usize;

    for win in cuts.windows(2) {
        let (a, b) = (win[0], win[1]);
        if a >= b {
            continue;
        }
        active.retain(|&(_, end)| end > a);
        while next_mark < clamped_marks.len() && clamped_marks[next_mark].0 <= a {
            let (_, end, orig_idx) = clamped_marks[next_mark];
            next_mark += 1;
            if end > a {
                let ins_at = active.partition_point(|&(oi, _)| oi < orig_idx);
                active.insert(ins_at, (orig_idx, end));
            }
        }

        let mut font = Font {
            family: base_family.clone(),
            features: FontFeatures::default(),
            fallbacks: None,
            weight: base_weight,
            style: base_style,
        };
        let mut color: Hsla = base_color;
        let mut background_color = None;
        let mut underline = None;
        let mut strikethrough = None;

        for &(orig_idx, _) in &active {
            let ms = marks[orig_idx].1;
            if let Some(c) = ms.color {
                color = c;
            }
            if let Some(bg) = ms.background_color {
                background_color = Some(bg);
            }
            if let Some(w) = ms.font_weight {
                font.weight = w;
            }
            if let Some(st) = ms.font_style {
                font.style = st;
            }
            if let Some(fam) = &ms.font_family {
                font.family = fam.clone();
            }
            if let Some(u) = ms.underline {
                underline = Some(u);
            }
            if let Some(s) = ms.strikethrough {
                strikethrough = Some(s);
            }
        }

        if let Some(ime) = &ime_local_range
            && ime.start <= a
            && ime.end >= b
        {
            underline = Some(UnderlineStyle {
                thickness: px(1.5),
                color: Some(theme.marked_text_underline),
                wavy: false,
            });
        }

        runs.push(TextRun {
            len: b - a,
            font,
            color,
            background_color,
            underline,
            strikethrough,
        });
    }

    runs
}

fn snap_to_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// Shapes a uniform-font-size logical line (with optional [`LineProjection`] hiding syntax).
pub fn shape_uniform_line(
    line_text: &str,
    theme: &EditorTheme,
    line_style: &LineStyle,
    marks: &[(Range<usize>, &MarkStyle)],
    ime_local_range: Option<Range<usize>>,
    wrap_width: Option<Pixels>,
    window: &mut Window,
) -> LaidOutLine {
    shape_uniform_line_projected(
        line_text,
        LineProjection::identity(line_text.len()),
        theme,
        line_style,
        marks,
        ime_local_range,
        wrap_width,
        window,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn shape_uniform_line_projected(
    line_text: &str,
    projection: LineProjection,
    theme: &EditorTheme,
    line_style: &LineStyle,
    marks: &[(Range<usize>, &MarkStyle)],
    ime_local_range: Option<Range<usize>>,
    wrap_width: Option<Pixels>,
    window: &mut Window,
) -> LaidOutLine {
    let font_size = line_style.font_size.unwrap_or(theme.font_size);
    let line_height = line_style.line_height.unwrap_or_else(|| {
        if let Some(fs) = line_style.font_size {
            px((f32::from(fs) * 1.45).round())
        } else {
            theme.line_height
        }
    });

    let effective_text: &str = if projection.is_identity {
        line_text
    } else {
        &projection.display_text
    };
    let projected_marks = projection.project_marks(marks);
    let projected_ime = ime_local_range.map(|r| projection.project_range(r));

    let runs = build_text_runs(
        effective_text,
        theme,
        line_style,
        &projected_marks,
        projected_ime,
    );
    let shared = SharedString::from(effective_text.to_owned());

    let wrapped = window
        .text_system()
        .shape_text(shared, font_size, &runs, wrap_width, None)
        .ok()
        .and_then(|mut lines| lines.drain(..).next())
        .unwrap_or_default();

    let rows =
        build_uniform_visual_rows(&wrapped, &projection, line_height, line_style.padding_top);
    let display_len = effective_text.len();

    LaidOutLine::Uniform {
        wrapped: Arc::new(wrapped),
        projection,
        rows,
        line_height,
        padding_top: line_style.padding_top,
        padding_bottom: line_style.padding_bottom,
        text_len: line_text.len(),
        display_len,
    }
}

/// Positioned inline GPUI `AnyElement` returned by [`shape_rich_line`] so `EditorElement`
/// can prepaint and paint it at its exact slot inside the visual row.
pub struct PreparedInlineWidget {
    /// Document-local byte range replaced or anchored by this inline widget.
    pub local_doc_range: Range<usize>,
    /// Local top-left offset relative to the logical line's outer origin.
    pub local_origin: Point<Pixels>,
    pub size: Size<Pixels>,
    pub element: AnyElement,
}

/// Shapes a logical line containing mixed inline font sizes and/or inline GPUI widgets
/// (`LaidOutLine::Rich`), packing segments into variable-height visual rows on stock GPUI.
///
/// When `view` and `cx` are `None` (off-screen cursor layout fallback), inline text chunks
/// and hidden syntax still shape identically via `window`, while inline widgets reserve a
/// fallback box without materializing `AnyElement`s.
#[allow(clippy::too_many_arguments)]
pub fn shape_rich_line(
    line_text: &str,
    projection: &LineProjection,
    theme: &EditorTheme,
    line_style: &LineStyle,
    marks: &[(Range<usize>, &MarkStyle)],
    ime_local_range: Option<Range<usize>>,
    wrap_width: Option<Pixels>,
    widget_ctx: Option<(&EditorState, &Entity<EditorView>)>,
    window: &mut Window,
    mut cx: Option<&mut App>,
) -> (LaidOutLine, Vec<PreparedInlineWidget>) {
    let base_font_size = line_style.font_size.unwrap_or(theme.font_size);
    let base_line_height = line_style.line_height.unwrap_or_else(|| {
        if let Some(fs) = line_style.font_size {
            px((f32::from(fs) * 1.45).round())
        } else {
            theme.line_height
        }
    });
    let base_family = line_style
        .font_family
        .clone()
        .unwrap_or_else(|| theme.font_family.clone());
    let base_weight = line_style.font_weight.unwrap_or(FontWeight::NORMAL);
    let base_style = line_style.font_style.unwrap_or(FontStyle::Normal);
    let base_color = line_style.color.unwrap_or(theme.foreground);

    enum Atom {
        Text {
            local_doc_range: Range<usize>,
            shaped: Arc<ShapedLine>,
            width: Pixels,
            height: Pixels,
        },
        Widget {
            local_doc_range: Range<usize>,
            width: Pixels,
            widget_height: Pixels,
            row_height: Pixels,
            element: Option<AnyElement>,
        },
    }

    let mut atoms: Vec<Atom> = Vec::new();

    for piece in &projection.pieces {
        match piece {
            LinePiece::Hidden { .. } => {}
            LinePiece::Widget {
                local_doc_range,
                widget,
                ..
            } => {
                if let (Some((st, v)), Some(app_cx)) = (widget_ctx, cx.as_deref_mut()) {
                    let mut elem = widget.to_element(st, v, window, app_cx);
                    let measured = elem.layout_as_root(
                        size(AvailableSpace::MaxContent, AvailableSpace::MinContent),
                        window,
                        app_cx,
                    );
                    atoms.push(Atom::Widget {
                        local_doc_range: local_doc_range.clone(),
                        width: measured.width.max(px(1.0)),
                        widget_height: measured.height.max(px(1.0)),
                        row_height: measured.height.max(base_line_height),
                        element: Some(elem),
                    });
                } else {
                    let est_h = widget.estimated_height().unwrap_or(base_line_height);
                    atoms.push(Atom::Widget {
                        local_doc_range: local_doc_range.clone(),
                        width: base_line_height,
                        widget_height: est_h,
                        row_height: est_h.max(base_line_height),
                        element: None,
                    });
                }
            }
            LinePiece::Text {
                local_doc_range, ..
            } => {
                if local_doc_range.is_empty() {
                    continue;
                }
                // Split on mark/IME boundaries AND wrap opportunities (after ASCII spaces / CJK).
                let mut cuts = vec![local_doc_range.start, local_doc_range.end];
                for (mr, _) in marks {
                    let a = snap_to_char_boundary(line_text, mr.start)
                        .clamp(local_doc_range.start, local_doc_range.end);
                    let b = snap_to_char_boundary(line_text, mr.end)
                        .clamp(local_doc_range.start, local_doc_range.end);
                    cuts.push(a);
                    cuts.push(b);
                }
                if let Some(ime) = &ime_local_range {
                    let a = snap_to_char_boundary(line_text, ime.start)
                        .clamp(local_doc_range.start, local_doc_range.end);
                    let b = snap_to_char_boundary(line_text, ime.end)
                        .clamp(local_doc_range.start, local_doc_range.end);
                    cuts.push(a);
                    cuts.push(b);
                }
                // Add word-wrap split points right after spaces (when wrapping is enabled).
                if wrap_width.is_some() {
                    let slice = &line_text[local_doc_range.clone()];
                    for (rel, ch) in slice.char_indices() {
                        if ch == ' ' || ch == '\t' || is_cjk(ch) {
                            cuts.push(local_doc_range.start + rel + ch.len_utf8());
                        }
                    }
                }
                cuts.sort_unstable();
                cuts.dedup();

                for win in cuts.windows(2) {
                    let (a, b) = (win[0], win[1]);
                    if a >= b {
                        continue;
                    }
                    let mut font = Font {
                        family: base_family.clone(),
                        features: FontFeatures::default(),
                        fallbacks: None,
                        weight: base_weight,
                        style: base_style,
                    };
                    let mut color = base_color;
                    let mut background_color = None;
                    let mut underline = None;
                    let mut strikethrough = None;
                    let mut chunk_font_size = base_font_size;

                    for (mr, ms) in marks {
                        if mr.start <= a && mr.end >= b {
                            if let Some(c) = ms.color {
                                color = c;
                            }
                            if let Some(bg) = ms.background_color {
                                background_color = Some(bg);
                            }
                            if let Some(w) = ms.font_weight {
                                font.weight = w;
                            }
                            if let Some(st) = ms.font_style {
                                font.style = st;
                            }
                            if let Some(fam) = &ms.font_family {
                                font.family = fam.clone();
                            }
                            if let Some(fs) = ms.font_size {
                                chunk_font_size = fs;
                            }
                            if let Some(u) = ms.underline {
                                underline = Some(u);
                            }
                            if let Some(s) = ms.strikethrough {
                                strikethrough = Some(s);
                            }
                        }
                    }
                    if let Some(ime) = &ime_local_range
                        && ime.start <= a
                        && ime.end >= b
                    {
                        underline = Some(UnderlineStyle {
                            thickness: px(1.5),
                            color: Some(theme.marked_text_underline),
                            wavy: false,
                        });
                    }

                    let chunk_lh = if chunk_font_size == base_font_size {
                        base_line_height
                    } else {
                        px((f32::from(chunk_font_size) * 1.45).round()).max(base_line_height)
                    };
                    let run = TextRun {
                        len: b - a,
                        font,
                        color,
                        background_color,
                        underline,
                        strikethrough,
                    };
                    let shaped = window.text_system().shape_line(
                        SharedString::from(line_text[a..b].to_owned()),
                        chunk_font_size,
                        &[run],
                        None,
                    );
                    let width = shaped.width;
                    atoms.push(Atom::Text {
                        local_doc_range: a..b,
                        shaped: Arc::new(shaped),
                        width,
                        height: chunk_lh,
                    });
                }
            }
        }
    }

    // Greedy pack atoms into variable-height RichVisualRows.
    struct PendingRow {
        segments: Vec<RichSegment>,
        inline_widgets: Vec<(Range<usize>, Pixels, Size<Pixels>, AnyElement)>,
        width: Pixels,
        height: Pixels,
        max_ascent: Pixels,
        max_descent: Pixels,
        doc_start: usize,
        doc_end: usize,
    }

    let mut packed: Vec<PendingRow> = Vec::new();
    let mut current = PendingRow {
        segments: Vec::new(),
        inline_widgets: Vec::new(),
        width: px(0.0),
        height: base_line_height,
        max_ascent: px(0.0),
        max_descent: px(0.0),
        doc_start: 0,
        doc_end: 0,
    };

    for atom in atoms {
        let (atom_w, atom_h, atom_start, atom_end) = match &atom {
            Atom::Text {
                local_doc_range,
                width,
                height,
                ..
            } => (*width, *height, local_doc_range.start, local_doc_range.end),
            Atom::Widget {
                local_doc_range,
                width,
                row_height,
                ..
            } => (
                *width,
                *row_height,
                local_doc_range.start,
                local_doc_range.end,
            ),
        };

        if let Some(max_w) = wrap_width
            && !current.segments.is_empty()
            && current.width + atom_w > max_w
        {
            packed.push(current);
            current = PendingRow {
                segments: Vec::new(),
                inline_widgets: Vec::new(),
                width: px(0.0),
                height: base_line_height,
                max_ascent: px(0.0),
                max_descent: px(0.0),
                doc_start: atom_start,
                doc_end: atom_start,
            };
        }

        if current.segments.is_empty() {
            current.doc_start = if packed.is_empty() { 0 } else { atom_start };
        }
        let x_offset = current.width;
        current.width += atom_w;
        current.height = current.height.max(atom_h);
        current.doc_end = current.doc_end.max(atom_end);

        match atom {
            Atom::Text {
                local_doc_range,
                shaped,
                width,
                height,
            } => {
                current.max_ascent = current.max_ascent.max(shaped.ascent);
                current.max_descent = current.max_descent.max(shaped.descent);
                current.segments.push(RichSegment::Text {
                    local_doc_range,
                    x_offset,
                    width,
                    line_height: height,
                    shaped,
                });
            }
            Atom::Widget {
                local_doc_range,
                width,
                widget_height,
                element,
                ..
            } => {
                current.segments.push(RichSegment::Widget {
                    local_doc_range: local_doc_range.clone(),
                    x_offset,
                    width,
                    height: widget_height,
                });
                if let Some(elem) = element {
                    current.inline_widgets.push((
                        local_doc_range,
                        x_offset,
                        size(width, widget_height),
                        elem,
                    ));
                }
            }
        }
    }
    packed.push(current);

    let row_count = packed.len();
    let mut rows = Vec::with_capacity(row_count);
    let mut rich_rows = Vec::with_capacity(row_count);
    let mut prepared_widgets = Vec::new();
    let mut y_cursor = line_style.padding_top;

    for (sub_row, prow) in packed.into_iter().enumerate() {
        let is_last = sub_row + 1 == row_count;
        let doc_end = if is_last {
            line_text.len()
        } else {
            prow.doc_end
        };
        let doc_start = prow.doc_start.min(doc_end);

        for (w_range, x_off, w_sz, elem) in prow.inline_widgets {
            let y_centered = y_cursor + ((prow.height - w_sz.height) * 0.5).max(px(0.0));
            prepared_widgets.push(PreparedInlineWidget {
                local_doc_range: w_range,
                local_origin: point(x_off, y_centered),
                size: w_sz,
                element: elem,
            });
        }

        let glyph_h = prow.max_ascent + prow.max_descent;
        let baseline_offset = if glyph_h > px(0.0) {
            ((prow.height - glyph_h) * 0.5).max(px(0.0)) + prow.max_ascent
        } else {
            prow.height * 0.75
        };

        rows.push(LineVisualRow {
            sub_row,
            local_range: doc_start..doc_end,
            disp_range: doc_start..doc_end,
            ends_with_soft_wrap: !is_last,
            is_last_in_line: is_last,
            unwrapped_start_x: px(0.0),
            width: prow.width,
            y_local_top: y_cursor,
            height: prow.height,
        });
        rich_rows.push(RichVisualRow {
            y_local_top: y_cursor,
            height: prow.height,
            width: prow.width,
            baseline_offset,
            segments: prow.segments,
        });
        y_cursor += prow.height;
    }

    let laid = LaidOutLine::Rich {
        rows,
        rich_rows,
        padding_top: line_style.padding_top,
        padding_bottom: line_style.padding_bottom,
        text_len: line_text.len(),
    };
    (laid, prepared_widgets)
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3040..=0x30FF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0x3400..=0x4DBF
    )
}

/// Automatically chooses `LaidOutLine::Uniform` (fast path) or `LaidOutLine::Rich`
/// (mixed inline font sizes or inline GPUI widgets).
#[allow(clippy::too_many_arguments)]
pub fn shape_line_auto(
    line_text: &str,
    projection: LineProjection,
    theme: &EditorTheme,
    line_style: &LineStyle,
    marks: &[(Range<usize>, &MarkStyle)],
    ime_local_range: Option<Range<usize>>,
    wrap_width: Option<Pixels>,
    widget_ctx: Option<(&EditorState, &Entity<EditorView>)>,
    window: &mut Window,
    cx: Option<&mut App>,
) -> (LaidOutLine, Vec<PreparedInlineWidget>) {
    let base_fs = line_style.font_size.unwrap_or(theme.font_size);
    let has_mixed_sizes = marks
        .iter()
        .any(|(_, m)| m.font_size.is_some_and(|fs| fs != base_fs));

    if projection.has_inline_widgets || has_mixed_sizes {
        shape_rich_line(
            line_text,
            &projection,
            theme,
            line_style,
            marks,
            ime_local_range,
            wrap_width,
            widget_ctx,
            window,
            cx,
        )
    } else {
        let laid = shape_uniform_line_projected(
            line_text,
            projection,
            theme,
            line_style,
            marks,
            ime_local_range,
            wrap_width,
            window,
        );
        (laid, Vec::new())
    }
}

// ---------------------------------------------------------------------------
// LayoutSnapshot — Shared between prepaint, paint, cursor engine, mouse, IME
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct VisibleLine {
    pub line_info: LineInfo,
    pub origin: Point<Pixels>,
    pub style: LineStyle,
    pub laid_out: LaidOutLine,
    pub visual_row_range: Range<usize>,
}

/// Screen bounds of a visible block widget or floating tooltip so mouse clicks
/// inside interactive GPUI widgets aren't hijacked as text-cursor drags.
#[derive(Clone, Debug)]
pub struct InteractiveRegion {
    pub doc_range: Range<usize>,
    pub bounds: Bounds<Pixels>,
}

/// Screen bounds of a clickable gutter cell (`Gutter::on_click`).
#[derive(Clone, Copy, Debug)]
pub struct GutterHit {
    pub gutter_index: usize,
    pub line_info: LineInfo,
    pub bounds: Bounds<Pixels>,
}

#[derive(Clone, Copy, Debug)]
pub struct HitTestResult {
    pub doc_offset: usize,
    pub affinity: Affinity,
    pub visual_row_index: Option<usize>,
}

#[derive(Clone)]
pub struct LayoutSnapshot {
    pub doc_version: u64,
    pub bounds: Bounds<Pixels>,
    pub content_origin: Point<Pixels>,
    pub content_width: Pixels,
    pub viewport_height: Pixels,
    pub scroll_y: Pixels,
    pub wrap_width: Option<Pixels>,
    pub visible_lines: Vec<VisibleLine>,
    pub visual_rows: Vec<VisualRow>,
    /// Bounds of visible block widgets & floating tooltips.
    pub interactive_regions: Vec<InteractiveRegion>,
    /// Bounds of visible gutter cells for [`Gutter::on_click`](crate::gutter::Gutter::on_click).
    pub gutter_hits: Vec<GutterHit>,
}

impl LayoutSnapshot {
    #[allow(clippy::too_many_arguments)]
    pub fn build(
        doc_version: u64,
        bounds: Bounds<Pixels>,
        content_origin: Point<Pixels>,
        content_width: Pixels,
        viewport_height: Pixels,
        scroll_y: Pixels,
        wrap_width: Option<Pixels>,
        mut visible_lines: Vec<VisibleLine>,
    ) -> Self {
        let mut visual_rows = Vec::with_capacity(visible_lines.len());
        for (vl_idx, vl) in visible_lines.iter_mut().enumerate() {
            let start_row_idx = visual_rows.len();
            for lrow in vl.laid_out.rows() {
                let visual_index = visual_rows.len();
                visual_rows.push(VisualRow {
                    visual_index,
                    visible_line_index: vl_idx,
                    line_index: vl.line_info.index,
                    sub_row: lrow.sub_row,
                    local_range: lrow.local_range.clone(),
                    doc_range: (vl.line_info.from + lrow.local_range.start)
                        ..(vl.line_info.from + lrow.local_range.end),
                    ends_with_soft_wrap: lrow.ends_with_soft_wrap,
                    is_last_in_line: lrow.is_last_in_line,
                    width: lrow.width,
                    y_top: vl.origin.y + lrow.y_local_top,
                    height: lrow.height,
                    x_origin: vl.origin.x,
                });
            }
            vl.visual_row_range = start_row_idx..visual_rows.len();
        }

        Self {
            doc_version,
            bounds,
            content_origin,
            content_width,
            viewport_height,
            scroll_y,
            wrap_width,
            visible_lines,
            visual_rows,
            interactive_regions: Vec::new(),
            gutter_hits: Vec::new(),
        }
    }

    /// Returns `true` if `window_point` falls inside a block widget or floating tooltip.
    pub fn is_point_in_interactive_region(&self, window_point: Point<Pixels>) -> bool {
        self.interactive_regions
            .iter()
            .any(|r| r.bounds.contains(&window_point))
    }

    /// Returns the [`GutterHit`] containing `window_point`, if any.
    pub fn gutter_hit_at(&self, window_point: Point<Pixels>) -> Option<GutterHit> {
        self.gutter_hits
            .iter()
            .copied()
            .find(|h| h.bounds.contains(&window_point))
    }

    pub fn visible_line(&self, line_index: usize) -> Option<&VisibleLine> {
        self.visible_lines
            .binary_search_by_key(&line_index, |vl| vl.line_info.index)
            .ok()
            .map(|i| &self.visible_lines[i])
    }

    pub fn visual_row_for_cursor(
        &self,
        doc_offset: usize,
        affinity: Affinity,
        doc: &Text,
    ) -> Option<usize> {
        let line_idx = doc.line_of_byte(doc_offset);
        let vl = self.visible_line(line_idx)?;
        let local_byte = doc_offset
            .saturating_sub(vl.line_info.from)
            .min(vl.line_info.len_bytes());
        let sub_row = vl.laid_out.sub_row_for_local_offset(local_byte, affinity);
        Some(vl.visual_row_range.start + sub_row)
    }

    pub fn content_x_for_cursor(
        &self,
        doc_offset: usize,
        affinity: Affinity,
        doc: &Text,
    ) -> Option<Pixels> {
        let vr_idx = self.visual_row_for_cursor(doc_offset, affinity, doc)?;
        let vr = &self.visual_rows[vr_idx];
        let vl = &self.visible_lines[vr.visible_line_index];
        let local_byte = doc_offset
            .saturating_sub(vl.line_info.from)
            .min(vl.line_info.len_bytes());
        Some(
            vl.laid_out
                .x_for_local_offset_in_row(vr.sub_row, local_byte),
        )
    }

    pub fn offset_for_x_in_visual_row(
        &self,
        vr_idx: usize,
        content_x: Pixels,
        doc: &Text,
    ) -> (usize, Affinity) {
        let vr = &self.visual_rows[vr_idx];
        let vl = &self.visible_lines[vr.visible_line_index];
        let (local_byte, affinity) =
            vl.laid_out
                .local_offset_for_x_in_row(vr.sub_row, content_x, doc, vl.line_info.from);
        (
            (vl.line_info.from + local_byte).min(doc.len_bytes()),
            affinity,
        )
    }

    pub fn hit_test_point(&self, window_point: Point<Pixels>, doc: &Text) -> HitTestResult {
        if self.visible_lines.is_empty() || self.visual_rows.is_empty() {
            return HitTestResult {
                doc_offset: 0,
                affinity: Affinity::Downstream,
                visual_row_index: None,
            };
        }

        let vl_idx = if window_point.y < self.visible_lines[0].origin.y {
            0
        } else {
            let mut found = self.visible_lines.len() - 1;
            for (i, vl) in self.visible_lines.iter().enumerate() {
                if window_point.y < vl.origin.y + vl.laid_out.height() {
                    found = i;
                    break;
                }
            }
            found
        };

        let vl = &self.visible_lines[vl_idx];
        let local_y = window_point.y - vl.origin.y;
        let sub_row = vl.laid_out.sub_row_for_local_y(local_y);
        let vr_idx = vl.visual_row_range.start + sub_row;
        let content_x = window_point.x - vl.origin.x;
        let (doc_offset, affinity) = self.offset_for_x_in_visual_row(vr_idx, content_x, doc);

        HitTestResult {
            doc_offset,
            affinity,
            visual_row_index: Some(vr_idx),
        }
    }

    pub fn doc_offset_for_point(
        &self,
        window_point: Point<Pixels>,
        doc: &Text,
    ) -> (usize, Affinity) {
        let hit = self.hit_test_point(window_point, doc);
        (hit.doc_offset, hit.affinity)
    }

    pub fn selection_rects_for_range(&self, doc_range: Range<usize>) -> Vec<Bounds<Pixels>> {
        let sel_from = doc_range.start;
        let sel_to = doc_range.end;
        if sel_from >= sel_to {
            return Vec::new();
        }

        let newline_extra = px(7.0);
        let mut rects = Vec::new();

        for vr in &self.visual_rows {
            let vl = &self.visible_lines[vr.visible_line_index];
            let line = vl.line_info;

            let text_start = sel_from.max(vr.doc_range.start);
            let text_end = sel_to.min(vr.doc_range.end);
            let has_text = text_start < text_end;

            let has_newline = vr.is_last_in_line
                && line.to < line.to_with_newline
                && sel_from < line.to_with_newline
                && sel_to > line.to;

            if !has_text && !has_newline {
                continue;
            }

            let (x0, x1) = if has_text {
                let x0 = vl
                    .laid_out
                    .x_for_local_offset_in_row(vr.sub_row, text_start - line.from);
                let x1 = if sel_to > vr.doc_range.end && vr.ends_with_soft_wrap {
                    self.content_width.max(vr.width)
                } else {
                    let end_x = vl
                        .laid_out
                        .x_for_local_offset_in_row(vr.sub_row, text_end - line.from);
                    if has_newline {
                        end_x + newline_extra
                    } else {
                        end_x
                    }
                };
                (x0, x1)
            } else {
                (vr.width, vr.width + newline_extra)
            };

            let w = (x1 - x0).max(px(0.0));
            if w > px(0.0) {
                rects.push(Bounds::new(
                    point(vr.x_origin + x0, vr.y_top),
                    size(w, vr.height),
                ));
            }
        }

        rects
    }

    pub fn caret_bounds_for_offset(
        &self,
        doc_offset: usize,
        affinity: Affinity,
        doc: &Text,
        caret_width: Pixels,
    ) -> Option<Bounds<Pixels>> {
        let vr_idx = self.visual_row_for_cursor(doc_offset, affinity, doc)?;
        let vr = &self.visual_rows[vr_idx];
        let vl = &self.visible_lines[vr.visible_line_index];
        let local_byte = doc_offset
            .saturating_sub(vl.line_info.from)
            .min(vl.line_info.len_bytes());
        let x = vl
            .laid_out
            .x_for_local_offset_in_row(vr.sub_row, local_byte);
        Some(Bounds::new(
            point(vr.x_origin + x, vr.y_top),
            Size {
                width: caret_width,
                height: vr.height,
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn height_map_updates_and_queries_accurately() {
        let mut hm = HeightMap::new(5, px(20.0));
        assert_eq!(hm.total_height(), px(100.0));
        assert_eq!(hm.y_of_line(0), px(0.0));
        assert_eq!(hm.y_of_line(3), px(60.0));

        assert!(hm.set_height(1, px(40.0)));
        assert!(hm.set_height(3, px(60.0)));
        assert_eq!(hm.total_height(), px(160.0));
        assert_eq!(hm.y_of_line(2), px(60.0));
        assert_eq!(hm.y_of_line(4), px(140.0));

        assert_eq!(hm.line_at_y(px(0.0)), (0, px(0.0)));
        assert_eq!(hm.line_at_y(px(19.9)), (0, px(0.0)));
        assert_eq!(hm.line_at_y(px(20.0)), (1, px(20.0)));
        assert_eq!(hm.line_at_y(px(59.5)), (1, px(20.0)));
        assert_eq!(hm.line_at_y(px(60.0)), (2, px(60.0)));
        assert_eq!(hm.line_at_y(px(80.0)), (3, px(80.0)));
        assert_eq!(hm.line_at_y(px(139.0)), (3, px(80.0)));
        assert_eq!(hm.line_at_y(px(140.0)), (4, px(140.0)));
        assert_eq!(hm.line_at_y(px(500.0)), (4, px(140.0)));
    }

    #[test]
    fn height_map_allows_zero_height_folded_lines() {
        let mut hm = HeightMap::new(5, px(20.0));
        hm.set_height(1, px(120.0)); // Block replacement card covering lines 1..=3
        hm.set_height(2, px(0.0));
        hm.set_height(3, px(0.0));
        assert_eq!(hm.total_height(), px(160.0));
        assert_eq!(hm.y_of_line(4), px(140.0));
    }

    #[test]
    fn build_text_runs_splits_overlapping_marks_and_ime() {
        let theme = EditorTheme::dark();
        let line_style = LineStyle::default();
        let m1 = MarkStyle::color(gpui::rgb(0xff0000).into());
        let m2 = MarkStyle::default().with_weight(FontWeight::BOLD);

        let runs = build_text_runs(
            "abcdef",
            &theme,
            &line_style,
            &[(1..5, &m1), (3..6, &m2)],
            Some(4..6),
        );
        let lens: Vec<usize> = runs.iter().map(|r| r.len).collect();
        assert_eq!(lens, vec![1, 2, 1, 1, 1]);
        assert_eq!(runs[0].color, theme.foreground);
        assert_eq!(runs[1].color, gpui::rgb(0xff0000).into());
        assert_eq!(runs[2].font.weight, FontWeight::BOLD);
        assert!(runs[2].underline.is_none());
        assert!(runs[3].underline.is_some());
        assert!(runs[4].underline.is_some());
    }

    fn synthetic_wrapped_line(
        row_ranges: &[(Range<usize>, f32, f32)],
        line_height: f32,
        padding_top: f32,
        padding_bottom: f32,
    ) -> LaidOutLine {
        let total_len = row_ranges.last().map(|r| r.0.end).unwrap_or(0);
        let count = row_ranges.len();
        let rows = row_ranges
            .iter()
            .enumerate()
            .map(|(i, (range, sx, w))| LineVisualRow {
                sub_row: i,
                local_range: range.clone(),
                disp_range: range.clone(),
                ends_with_soft_wrap: i + 1 < count,
                is_last_in_line: i + 1 == count,
                unwrapped_start_x: px(*sx),
                width: px(*w),
                y_local_top: px(padding_top + line_height * (i as f32)),
                height: px(line_height),
            })
            .collect();

        LaidOutLine::Uniform {
            wrapped: Arc::new(WrappedLine::default()),
            projection: LineProjection::identity(total_len),
            rows,
            line_height: px(line_height),
            padding_top: px(padding_top),
            padding_bottom: px(padding_bottom),
            text_len: total_len,
            display_len: total_len,
        }
    }

    #[test]
    fn sub_row_resolution_respects_soft_wrap_affinity() {
        let line = synthetic_wrapped_line(
            &[
                (0..10, 0.0, 100.0),
                (10..20, 100.0, 100.0),
                (20..25, 200.0, 50.0),
            ],
            20.0,
            10.0,
            4.0,
        );
        assert_eq!(line.height(), px(10.0 + 60.0 + 4.0));
        assert_eq!(line.sub_row_for_local_offset(10, Affinity::Upstream), 0);
        assert_eq!(line.sub_row_for_local_offset(10, Affinity::Downstream), 1);
        assert_eq!(line.sub_row_for_local_offset(20, Affinity::Upstream), 1);
        assert_eq!(line.sub_row_for_local_offset(20, Affinity::Downstream), 2);
        assert_eq!(line.sub_row_for_local_offset(25, Affinity::Downstream), 2);
    }

    #[test]
    fn padding_clicks_clamp_cleanly_to_first_and_last_visual_row() {
        let line = synthetic_wrapped_line(
            &[(0..10, 0.0, 100.0), (10..20, 100.0, 100.0)],
            36.0,
            10.0,
            4.0,
        );
        assert_eq!(line.sub_row_for_local_y(px(0.0)), 0);
        assert_eq!(line.sub_row_for_local_y(px(45.9)), 0);
        assert_eq!(line.sub_row_for_local_y(px(46.0)), 1);
        assert_eq!(line.sub_row_for_local_y(px(84.0)), 1);
    }

    #[test]
    fn selection_rects_strictly_respect_half_open_line_boundaries() {
        let l0 = synthetic_wrapped_line(&[(0..7, 0.0, 70.0)], 28.0, 4.0, 2.0);
        let l1 = synthetic_wrapped_line(&[(0..0, 0.0, 0.0)], 20.0, 0.0, 0.0);
        let l2 = synthetic_wrapped_line(
            &[(0..11, 0.0, 110.0), (11..21, 110.0, 100.0)],
            20.0,
            0.0,
            0.0,
        );
        let y0 = px(0.0);
        let y1 = y0 + l0.height();
        let y2 = y1 + l1.height();

        let snap = LayoutSnapshot::build(
            0,
            Bounds::new(point(px(0.0), px(0.0)), size(px(300.0), px(200.0))),
            point(px(10.0), px(0.0)),
            px(280.0),
            px(200.0),
            px(0.0),
            Some(px(280.0)),
            vec![
                VisibleLine {
                    line_info: LineInfo {
                        index: 0,
                        from: 0,
                        to: 7,
                        to_with_newline: 8,
                    },
                    origin: point(px(10.0), y0),
                    style: LineStyle::default(),
                    laid_out: l0,
                    visual_row_range: 0..0,
                },
                VisibleLine {
                    line_info: LineInfo {
                        index: 1,
                        from: 8,
                        to: 8,
                        to_with_newline: 9,
                    },
                    origin: point(px(10.0), y1),
                    style: LineStyle::default(),
                    laid_out: l1,
                    visual_row_range: 0..0,
                },
                VisibleLine {
                    line_info: LineInfo {
                        index: 2,
                        from: 9,
                        to: 30,
                        to_with_newline: 30,
                    },
                    origin: point(px(10.0), y2),
                    style: LineStyle::default(),
                    laid_out: l2,
                    visual_row_range: 0..0,
                },
            ],
        );

        let rects = snap.selection_rects_for_range(9..20);
        assert_eq!(rects.len(), 1);
        assert_eq!(rects[0].origin.y, y2);
        assert_eq!(rects[0].size.width, px(110.0));

        let rects_empty = snap.selection_rects_for_range(8..9);
        assert_eq!(rects_empty.len(), 1);
        assert_eq!(rects_empty[0].origin.y, y1);
        assert_eq!(rects_empty[0].size.width, px(7.0));

        let rects_nl = snap.selection_rects_for_range(7..8);
        assert_eq!(rects_nl.len(), 1);
        assert_eq!(rects_nl[0].origin.x, px(10.0 + 70.0));
    }

    #[test]
    fn height_map_apply_changes_preserves_measured_heights_on_enter_and_delete() {
        let old_doc = Text::from("H1 heading\nwrapped para\nline 2\nline 3");
        let mut hm = HeightMap::new(old_doc.len_lines(), px(24.0));
        hm.set_height(0, px(50.0));
        hm.set_height(1, px(78.0));
        hm.set_height(2, px(24.0));
        hm.set_height(3, px(24.0));

        let cs = ChangeSet::from_specs(
            old_doc.len_bytes(),
            [damirror_state::ChangeSpec::insert(
                old_doc.len_bytes(),
                "\n",
            )],
        )
        .unwrap();
        let new_doc = cs.apply(&old_doc).unwrap();
        hm.apply_changes(&old_doc, &new_doc, &cs, px(24.0));

        assert_eq!(hm.len(), 5);
        assert_eq!(hm.line_height(0), px(50.0));
        assert_eq!(hm.line_height(1), px(78.0));
        assert_eq!(hm.total_height(), px(200.0));
    }

    #[test]
    fn height_map_100k_lines_fenwick_accuracy() {
        let n = 100_000usize;
        let mut hm = HeightMap::new(n, px(20.0));
        let mut expected = vec![20.0f32; n];
        for i in (0..n).step_by(97) {
            let h = 20.0 + ((i % 5) as f32) * 14.0;
            hm.set_height(i, px(h));
            expected[i] = h;
        }
        let mut prefix = 0.0f32;
        for (i, &h) in expected.iter().enumerate() {
            if i % 4096 == 0 {
                let got_y = f32::from(hm.y_of_line(i));
                assert!((got_y - prefix).abs() < 1.0);
                let (found_line, _) = hm.line_at_y(px(prefix + 1.0));
                assert_eq!(found_line, i);
            }
            prefix += h;
        }
        assert!((f32::from(hm.total_height()) - prefix).abs() < 2.0);
    }
}
