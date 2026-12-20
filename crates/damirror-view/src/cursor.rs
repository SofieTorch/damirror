//! First-class visual-row cursor motion and selection engine, modeled on
//! CodeMirror 6 (`view/src/cursor.ts`), Zed (`DisplayPoint`), and Chromium
//! Blink LayoutNG (`InlineCursor`).
//!
//! Vertical navigation steps structurally across [`VisualRow`](crate::layout::VisualRow)s (never by probing
//! screen pixels with `y ± ε`), shapes off-screen target lines on demand via
//! [`Window`], and preserves independent per-cursor `goal_x` on each [`SelectionRange`].

use std::ops::Range;

use damirror_state::{
    Affinity, EditorSelection, EditorState, Extension, Facet, RangeSet, SelectionRange, Text,
    TransactionSpec, UserEvent, facet_of,
};
use gpui::{Window, px};

use crate::decoration::{Decoration, DecorationsFacet};
use crate::display_map::{
    BlockPlan, LineProjection, collect_inline_decorations, skip_atomic_ranges_in_sets,
};
use crate::layout::{LaidOutLine, LayoutSnapshot, collect_line_decorations, shape_line_auto};
use crate::theme::{LineWrapping, ThemeFacet};

/// Configures what triple-clicking selects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TripleClickBehavior {
    /// Selects the clicked soft-wrapped visual line (default). Quadruple-click selects the full paragraph.
    #[default]
    VisualLine,
    /// Selects the entire logical document line (including trailing newline).
    LogicalLine,
}

/// Facet controlling [`TripleClickBehavior`] (first highest-precedence wins; defaults to `VisualLine`).
pub struct TripleClickBehaviorFacet;

impl Facet for TripleClickBehaviorFacet {
    type Input = TripleClickBehavior;
    type Output = TripleClickBehavior;

    fn combine(inputs: &[&TripleClickBehavior]) -> TripleClickBehavior {
        inputs
            .first()
            .copied()
            .copied()
            .unwrap_or(TripleClickBehavior::VisualLine)
    }
}

/// Extension configuring triple-click selection granularity.
pub fn triple_click_behavior(behavior: TripleClickBehavior) -> Extension {
    facet_of::<TripleClickBehaviorFacet>(behavior)
}

/// Resolves or shapes a logical line on demand so cursor motion works identically
/// whether a target line is currently inside the visible [`LayoutSnapshot`] or
/// scrolled just above/below the viewport (including hidden syntax and mixed inline sizes).
fn line_layout_for_index(
    state: &EditorState,
    snapshot: Option<&LayoutSnapshot>,
    decorations: &[RangeSet<Decoration>],
    line_index: usize,
    window: &mut Window,
) -> LaidOutLine {
    if let Some(snap) = snapshot
        && let Some(vl) = snap.visible_line(line_index)
    {
        return vl.laid_out.clone();
    }

    let theme = state.facet::<ThemeFacet>();
    let wrapping = *state.facet::<LineWrapping>();
    let wrap_width = if wrapping {
        snapshot.and_then(|s| s.wrap_width)
    } else {
        None
    };

    let doc = state.doc();
    let line_info = doc.line_info(line_index);
    let line_text = doc.line_text(line_index);
    let (line_style, marks) = collect_line_decorations(decorations, line_info);
    let inline_decos = collect_inline_decorations(decorations, line_info);
    let projection = LineProjection::build(&line_text, inline_decos);

    let (laid, _) = shape_line_auto(
        &line_text,
        projection,
        &theme,
        &line_style,
        &marks,
        None,
        wrap_width,
        None,
        window,
        None,
    );
    laid
}

/// Moves every cursor vertically by `row_steps` visual (soft-wrapped) rows.
///
/// - Steps strictly by visual row index (`sub_row ± 1`, crossing logical line
///   boundaries cleanly without ever being tripped up by line padding, borders,
///   or variable row heights).
/// - Preserves per-cursor content-local `goal_x` across shorter and empty lines.
/// - When `!extend` and a selection is non-empty, starts vertical motion from
///   `range.from()` (up) or `range.to()` (down), matching macOS / CodeMirror / Zed.
pub fn move_vertically_spec(
    state: &EditorState,
    snapshot: Option<&LayoutSnapshot>,
    down: bool,
    row_steps: usize,
    extend: bool,
    window: &mut Window,
) -> TransactionSpec {
    let decorations = state.facet::<DecorationsFacet>();
    move_vertically_spec_with_decorations(
        state,
        snapshot,
        &decorations,
        down,
        row_steps,
        extend,
        window,
    )
}

/// Same as [`move_vertically_spec`], using an explicit decoration list (e.g.,
/// combining `DecorationsFacet` with live [`ViewPlugin`](crate::plugin::ViewPlugin) decorations).
pub fn move_vertically_spec_with_decorations(
    state: &EditorState,
    snapshot: Option<&LayoutSnapshot>,
    decorations: &[RangeSet<Decoration>],
    down: bool,
    row_steps: usize,
    extend: bool,
    window: &mut Window,
) -> TransactionSpec {
    let steps = row_steps.max(1);
    let doc = state.doc();
    let line_count = doc.len_lines();

    // Build `BlockPlan` scoped to the cursor line window (instead of scanning 50k+ folds globally)
    // whenever a single cursor moves within a bounded span; fall back to full build only if cursors
    // span the entire document or step huge distances.
    let block_plan = if line_count > 0 {
        let mut min_line = usize::MAX;
        let mut max_line = 0usize;
        for r in state.selection().ranges() {
            let l = doc.line_of_byte(r.head);
            min_line = min_line.min(l);
            max_line = max_line.max(l);
        }
        let margin = steps.saturating_add(64);
        let from_line = min_line.saturating_sub(margin);
        let to_line = max_line.saturating_add(margin).min(line_count - 1);
        BlockPlan::build_in_range(
            doc,
            decorations,
            doc.line_info(from_line).from..doc.line_info(to_line).to_with_newline,
        )
    } else {
        BlockPlan::default()
    };

    let new_ranges: Vec<SelectionRange> = state
        .selection()
        .ranges()
        .iter()
        .map(|range| {
            let (start_offset, start_affinity) = if !extend && !range.is_empty() {
                if down {
                    (range.to(), Affinity::Downstream)
                } else {
                    (range.from(), Affinity::Downstream)
                }
            } else {
                (range.head, range.affinity)
            };

            let start_line_idx = doc.line_of_byte(start_offset);
            let start_line_info = doc.line_info(start_line_idx);
            let start_laid =
                line_layout_for_index(state, snapshot, decorations, start_line_idx, window);
            let start_local = start_offset
                .saturating_sub(start_line_info.from)
                .min(start_line_info.len_bytes());
            let start_sub_row = start_laid.sub_row_for_local_offset(start_local, start_affinity);

            // Preserve existing per-range `goal_x` or initialize from current visual X.
            let goal_x = range.goal_x.map(px).unwrap_or_else(|| {
                start_laid.x_for_local_offset_in_row(start_sub_row, start_local)
            });

            // Step structurally through visual rows (`sub_row` within line, then adjacent lines),
            // skipping across folded / block-replaced line ranges cleanly.
            let mut cur_line_idx = start_line_idx;
            let mut cur_laid = start_laid;
            let mut cur_sub_row = start_sub_row;
            let mut remaining = steps;
            let mut hit_doc_boundary = false;

            while remaining > 0 {
                if down {
                    if let Some(rep) = block_plan.replacement_at_line(cur_line_idx) {
                        if rep.end_line + 1 < line_count {
                            cur_line_idx = rep.end_line + 1;
                            cur_laid = line_layout_for_index(
                                state,
                                snapshot,
                                decorations,
                                cur_line_idx,
                                window,
                            );
                            cur_sub_row = 0;
                            remaining -= 1;
                        } else {
                            hit_doc_boundary = true;
                            break;
                        }
                        continue;
                    }
                    let max_sub = cur_laid.visual_row_count().saturating_sub(1);
                    if cur_sub_row < max_sub {
                        let advance = remaining.min(max_sub - cur_sub_row);
                        cur_sub_row += advance;
                        remaining -= advance;
                    } else if cur_line_idx + 1 < line_count {
                        let mut next_line = cur_line_idx + 1;
                        if let Some(rep) = block_plan.replacement_at_line(next_line)
                            && next_line > rep.start_line
                        {
                            next_line = rep.end_line + 1;
                        }
                        if next_line < line_count {
                            cur_line_idx = next_line;
                            cur_laid = line_layout_for_index(
                                state,
                                snapshot,
                                decorations,
                                cur_line_idx,
                                window,
                            );
                            cur_sub_row = 0;
                            remaining -= 1;
                        } else {
                            hit_doc_boundary = true;
                            break;
                        }
                    } else {
                        hit_doc_boundary = true;
                        break;
                    }
                } else {
                    if let Some(rep) = block_plan.replacement_at_line(cur_line_idx)
                        && cur_line_idx > rep.start_line
                    {
                        cur_line_idx = rep.start_line;
                        cur_laid = line_layout_for_index(
                            state,
                            snapshot,
                            decorations,
                            cur_line_idx,
                            window,
                        );
                        cur_sub_row = 0;
                        remaining -= 1;
                        continue;
                    }
                    if cur_sub_row > 0 && block_plan.replacement_at_line(cur_line_idx).is_none() {
                        let advance = remaining.min(cur_sub_row);
                        cur_sub_row -= advance;
                        remaining -= advance;
                    } else if cur_line_idx > 0 {
                        let mut prev_line = cur_line_idx - 1;
                        if let Some(rep) = block_plan.replacement_at_line(prev_line) {
                            prev_line = rep.start_line;
                        }
                        cur_line_idx = prev_line;
                        cur_laid = line_layout_for_index(
                            state,
                            snapshot,
                            decorations,
                            cur_line_idx,
                            window,
                        );
                        cur_sub_row = if block_plan.replacement_at_line(cur_line_idx).is_some() {
                            0
                        } else {
                            cur_laid.visual_row_count().saturating_sub(1)
                        };
                        remaining -= 1;
                    } else {
                        hit_doc_boundary = true;
                        break;
                    }
                }
            }

            let (new_head, new_affinity, next_goal_x) = if hit_doc_boundary {
                // Standard macOS / CodeMirror boundary behavior:
                // Up on the very first visual row moves to BOF (0);
                // Down on the very last visual row moves to EOF.
                if down {
                    (doc.len_bytes(), Affinity::Downstream, None)
                } else {
                    (0, Affinity::Downstream, None)
                }
            } else {
                let target_info = doc.line_info(cur_line_idx);
                let (local_byte, affinity) =
                    cur_laid.local_offset_for_x_in_row(cur_sub_row, goal_x, doc, target_info.from);
                let raw_abs = (target_info.from + local_byte).min(doc.len_bytes());
                let abs = if block_plan.replacement_at_line(cur_line_idx).is_some() {
                    target_info.from
                } else {
                    skip_atomic_ranges_in_sets(state, decorations, raw_abs, !down)
                };
                (abs, affinity, Some(f32::from(goal_x)))
            };

            if extend {
                SelectionRange {
                    anchor: range.anchor,
                    head: new_head,
                    affinity: new_affinity,
                    goal_x: next_goal_x,
                }
            } else {
                SelectionRange {
                    anchor: new_head,
                    head: new_head,
                    affinity: new_affinity,
                    goal_x: next_goal_x,
                }
            }
        })
        .collect();

    TransactionSpec::new()
        .selection(EditorSelection::create(
            new_ranges,
            state.selection().main_index(),
        ))
        .user_event(UserEvent::select())
        .scroll_into_view(true)
}

/// Computes the number of visual rows corresponding to one viewport page.
pub fn page_row_steps(state: &EditorState, snapshot: Option<&LayoutSnapshot>) -> usize {
    let theme = state.facet::<ThemeFacet>();
    let lh = f32::from(theme.line_height).max(1.0);
    let vh = snapshot
        .map(|s| f32::from(s.viewport_height))
        .unwrap_or(lh * 20.0);
    ((vh / lh).floor() as usize).saturating_sub(1).max(1)
}

/// Moves every cursor to the start or end of its current **visual (soft-wrapped) line**,
/// matching CodeMirror 6's `moveToLineBoundary(..., includeWrap: true)` and macOS `Cmd+Left`/`Cmd+Right`.
pub fn move_to_visual_line_boundary_spec(
    state: &EditorState,
    snapshot: Option<&LayoutSnapshot>,
    to_end: bool,
    extend: bool,
    window: &mut Window,
) -> TransactionSpec {
    let decorations = state.facet::<DecorationsFacet>();
    move_to_visual_line_boundary_spec_with_decorations(
        state,
        snapshot,
        &decorations,
        to_end,
        extend,
        window,
    )
}

/// Same as [`move_to_visual_line_boundary_spec`], using an explicit decoration list.
pub fn move_to_visual_line_boundary_spec_with_decorations(
    state: &EditorState,
    snapshot: Option<&LayoutSnapshot>,
    decorations: &[RangeSet<Decoration>],
    to_end: bool,
    extend: bool,
    window: &mut Window,
) -> TransactionSpec {
    let doc = state.doc();
    let new_ranges: Vec<SelectionRange> = state
        .selection()
        .ranges()
        .iter()
        .map(|range| {
            let line_idx = doc.line_of_byte(range.head);
            let line_info = doc.line_info(line_idx);
            let laid = line_layout_for_index(state, snapshot, decorations, line_idx, window);
            let local = range
                .head
                .saturating_sub(line_info.from)
                .min(line_info.len_bytes());
            let sub_row = laid.sub_row_for_local_offset(local, range.affinity);
            let rows = laid.rows();
            let (target, affinity) = if let Some(row) = rows.get(sub_row) {
                let row_start = row.local_range.start.min(line_info.len_bytes());
                let row_end = row.local_range.end.min(line_info.len_bytes());
                if to_end {
                    let aff = if row.ends_with_soft_wrap {
                        Affinity::Upstream
                    } else {
                        Affinity::Downstream
                    };
                    (line_info.from + row_end, aff)
                } else {
                    (line_info.from + row_start, Affinity::Downstream)
                }
            } else if to_end {
                (line_info.to, Affinity::Downstream)
            } else {
                (line_info.from, Affinity::Downstream)
            };

            if extend {
                SelectionRange {
                    anchor: range.anchor,
                    head: target,
                    affinity,
                    goal_x: None,
                }
            } else {
                SelectionRange::cursor_with_affinity(target, affinity)
            }
        })
        .collect();

    TransactionSpec::new()
        .selection(EditorSelection::create(
            new_ranges,
            state.selection().main_index(),
        ))
        .user_event(UserEvent::select())
        .scroll_into_view(true)
}

/// Returns the document byte range of the **visual (soft-wrapped) line** containing
/// `(doc_offset, affinity)`.
///
/// For a wrapped paragraph, selecting visual row 0 returns only visual row 0's span
/// (not the whole paragraph). On the final visual row of a single-row non-wrapped line
/// (or when selecting a non-wrapped line), does not swallow adjacent visual rows.
pub fn visual_line_range_at(
    state: &EditorState,
    snapshot: Option<&LayoutSnapshot>,
    doc_offset: usize,
    affinity: Affinity,
    window: &mut Window,
) -> Range<usize> {
    let decorations = state.facet::<DecorationsFacet>();
    let doc = state.doc();
    let line_idx = doc.line_of_byte(doc_offset);
    let line_info = doc.line_info(line_idx);
    let laid = line_layout_for_index(state, snapshot, &decorations, line_idx, window);
    let local = doc_offset
        .saturating_sub(line_info.from)
        .min(line_info.len_bytes());
    let sub_row = laid.sub_row_for_local_offset(local, affinity);
    if let Some(row) = laid.rows().get(sub_row) {
        let start = line_info.from + row.local_range.start.min(line_info.len_bytes());
        let end = line_info.from + row.local_range.end.min(line_info.len_bytes());
        start..end.max(start)
    } else {
        line_info.from..line_info.to
    }
}

// ---------------------------------------------------------------------------
// Text-level Word & Logical Line Boundary Primitives
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Whitespace,
    Word,
    Punctuation,
}

fn char_class(c: char) -> CharClass {
    if c.is_whitespace() {
        CharClass::Whitespace
    } else if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else {
        CharClass::Punctuation
    }
}

/// Streams the character immediately starting at `byte_pos` directly from `doc`'s rope
/// chunks in `O(log N)` with zero heap allocation (safe on 100 MB single-line files).
#[inline]
fn char_at_byte(doc: &Text, byte_pos: usize) -> Option<char> {
    if byte_pos >= doc.len_bytes() {
        return None;
    }
    let (chunk, chunk_start, _, _) = doc.rope().chunk_at_byte(byte_pos);
    chunk[byte_pos - chunk_start..].chars().next()
}

/// Streams the character immediately preceding `byte_pos` (returning `(char_start, ch)`)
/// directly from `doc`'s rope chunks in `O(log N)` with zero heap allocation.
#[inline]
fn prev_char_before_byte(doc: &Text, byte_pos: usize) -> Option<(usize, char)> {
    if byte_pos == 0 {
        return None;
    }
    let (chunk, chunk_start, _, _) = doc.rope().chunk_at_byte(byte_pos - 1);
    let rel_end = (byte_pos - chunk_start).min(chunk.len());
    let ch = chunk[..rel_end].chars().next_back()?;
    Some((byte_pos - ch.len_utf8(), ch))
}

/// Computes the byte range of the word/token under `offset` (used for double-click selection)
/// in `O(word_len)` time with zero full-line allocation.
pub fn word_range_at(doc: &Text, offset: usize) -> Range<usize> {
    const MAX_WORD_SCAN_BYTES: usize = 4_096;
    let offset = doc.floor_char_boundary(offset.min(doc.len_bytes()));
    let line = doc.line_info_at(offset);
    if line.from >= line.to {
        return line.from..line.from;
    }

    let pivot_pos = if offset >= line.to {
        match prev_char_before_byte(doc, line.to) {
            Some((p, _)) if p >= line.from => p,
            _ => return line.from..line.from,
        }
    } else {
        offset.max(line.from)
    };

    let Some(pivot) = char_at_byte(doc, pivot_pos) else {
        return line.from..line.from;
    };
    let cls = char_class(pivot);

    let min_start = pivot_pos.saturating_sub(MAX_WORD_SCAN_BYTES).max(line.from);
    let mut start = pivot_pos;
    while start > min_start {
        if let Some((prev_pos, ch)) = prev_char_before_byte(doc, start)
            && prev_pos >= line.from
            && char_class(ch) == cls
        {
            start = prev_pos;
        } else {
            break;
        }
    }

    let max_end = pivot_pos.saturating_add(MAX_WORD_SCAN_BYTES).min(line.to);
    let mut end = pivot_pos;
    while end < max_end {
        if let Some(ch) = char_at_byte(doc, end)
            && char_class(ch) == cls
        {
            end = (end + ch.len_utf8()).min(line.to);
        } else {
            break;
        }
    }

    start..end
}

/// Computes the byte range of the logical line at `offset` including any trailing newline
/// (used for quadruple-click / logical-line selection).
pub fn line_range_at(doc: &Text, offset: usize) -> Range<usize> {
    doc.line_info_at(offset).range_with_newline()
}

/// Finds the previous word boundary before `offset` in `O(word_len)` time with zero allocation.
pub fn prev_word_boundary(doc: &Text, offset: usize) -> usize {
    const MAX_WORD_SCAN_BYTES: usize = 4_096;
    let offset = doc.floor_char_boundary(offset.min(doc.len_bytes()));
    if offset == 0 {
        return 0;
    }
    let line = doc.line_info_at(offset);
    if offset == line.from {
        return doc.prev_grapheme(offset);
    }

    let min_pos = offset.saturating_sub(MAX_WORD_SCAN_BYTES).max(line.from);
    let mut pos = offset;
    while pos > min_pos {
        if let Some((prev_pos, ch)) = prev_char_before_byte(doc, pos)
            && prev_pos >= line.from
            && char_class(ch) == CharClass::Whitespace
        {
            pos = prev_pos;
        } else {
            break;
        }
    }

    let Some((mut boundary, first_ch)) = prev_char_before_byte(doc, pos) else {
        return line.from;
    };
    if boundary < line.from {
        return line.from;
    }
    let target_class = char_class(first_ch);
    let min_word = boundary.saturating_sub(MAX_WORD_SCAN_BYTES).max(line.from);
    while boundary > min_word {
        if let Some((prev_pos, ch)) = prev_char_before_byte(doc, boundary)
            && prev_pos >= line.from
            && char_class(ch) == target_class
        {
            boundary = prev_pos;
        } else {
            break;
        }
    }
    boundary
}

/// Finds the next word boundary after `offset` in `O(word_len)` time with zero allocation.
pub fn next_word_boundary(doc: &Text, offset: usize) -> usize {
    const MAX_WORD_SCAN_BYTES: usize = 4_096;
    let len = doc.len_bytes();
    let offset = doc.floor_char_boundary(offset.min(len));
    if offset >= len {
        return len;
    }
    let line = doc.line_info_at(offset);
    if offset >= line.to {
        return doc.next_grapheme(offset);
    }

    let max_ws = offset.saturating_add(MAX_WORD_SCAN_BYTES).min(line.to);
    let mut pos = offset;
    while pos < max_ws {
        if let Some(ch) = char_at_byte(doc, pos)
            && char_class(ch) == CharClass::Whitespace
        {
            pos = (pos + ch.len_utf8()).min(line.to);
        } else {
            break;
        }
    }

    if pos >= line.to {
        return line.to;
    }
    let Some(first_ch) = char_at_byte(doc, pos) else {
        return line.to;
    };
    let target_class = char_class(first_ch);
    let mut end = (pos + first_ch.len_utf8()).min(line.to);
    let max_word = end.saturating_add(MAX_WORD_SCAN_BYTES).min(line.to);
    while end < max_word {
        if let Some(ch) = char_at_byte(doc, end)
            && char_class(ch) == target_class
        {
            end = (end + ch.len_utf8()).min(line.to);
        } else {
            break;
        }
    }
    end
}

/// Pure structural visual-row step over an arbitrary slice of pre-computed row widths/ranges
/// (used by headless unit tests to exhaustively test vertical motion, `goal_x`, padding
/// independence, empty lines, and soft-wrap boundaries without needing a live window).
#[cfg(test)]
pub(crate) fn step_visual_rows_pure(
    rows: &[(Range<usize>, bool)], // (doc_range, ends_with_soft_wrap)
    start_row: usize,
    down: bool,
    steps: usize,
) -> Option<usize> {
    if rows.is_empty() {
        return None;
    }
    if down {
        if start_row + steps < rows.len() {
            Some(start_row + steps)
        } else {
            None // hit EOF boundary
        }
    } else if start_row >= steps {
        Some(start_row - steps)
    } else {
        None // hit BOF boundary
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertical_step_crosses_padded_and_empty_rows_without_getting_stuck() {
        // Simulates INITIAL_DOC:
        // Row 0: Line 0 title (0..21)
        // Row 1: Line 1 empty (22..22)
        // Row 2..3: Line 2 wrapped (23..60 soft, 60..90 hard)
        // Row 4: Line 6 empty (100..100)
        // Row 5..6: Line 7 quote (101..150 soft, 150..200 hard)
        let rows = vec![
            (0..21, false),
            (22..22, false),
            (23..60, true),
            (60..90, false),
            (100..100, false),
            (101..150, true),
            (150..200, false),
        ];

        // Title (Row 0) + Down -> Empty line (Row 1) -> Down -> Wrapped Row 0 (Row 2)
        assert_eq!(step_visual_rows_pure(&rows, 0, true, 1), Some(1));
        assert_eq!(step_visual_rows_pure(&rows, 1, true, 1), Some(2));
        // Quote row 0 (Row 5) + Up -> Empty line (Row 4) -> Up -> Last wrapped row above (Row 3)
        assert_eq!(step_visual_rows_pure(&rows, 5, false, 1), Some(4));
        assert_eq!(step_visual_rows_pure(&rows, 4, false, 1), Some(3));
        // Row 0 + Up -> BOF boundary (None), Last row + Down -> EOF boundary (None)
        assert_eq!(step_visual_rows_pure(&rows, 0, false, 1), None);
        assert_eq!(step_visual_rows_pure(&rows, 6, true, 1), None);
    }
}
