//! Standard text editing and cursor movement commands producing [`TransactionSpec`]s.

use damirror_state::{
    Affinity, ChangeSpec, EditorSelection, EditorState, Extension, Facet, RangeSet, SelectionRange,
    TabSize, Text, TransactionSpec, UserEvent, facet_of,
};
use damirror_view::cursor::{next_word_boundary, prev_word_boundary};
use damirror_view::decoration::Decoration;
use damirror_view::display_map::skip_atomic_ranges_with;
use gpui::SharedString;

/// Facet configuring the line-comment prefix used by [`toggle_line_comment_spec`] (`Mod-/`,
/// default `"//"`). Override per language via [`comment_tokens`].
pub struct CommentTokensFacet;

impl Facet for CommentTokensFacet {
    type Input = SharedString;
    type Output = SharedString;

    fn combine(inputs: &[&SharedString]) -> SharedString {
        inputs
            .first()
            .map(|s| (*s).clone())
            .unwrap_or_else(|| SharedString::from("//"))
    }
}

/// Configures the line-comment token prefix (e.g., `"//"`, `"#"`, `"--"`) for `Mod-/`.
pub fn comment_tokens(line_prefix: impl Into<SharedString>) -> Extension {
    facet_of::<CommentTokensFacet>(line_prefix.into())
}

/// Inserts `text` at every active selection range (replacing non-empty ranges).
pub fn insert_text_spec(state: &EditorState, text: &str, event: UserEvent) -> TransactionSpec {
    let mut changes = Vec::with_capacity(state.selection().ranges().len());
    let mut new_ranges = Vec::with_capacity(state.selection().ranges().len());
    let mut delta: isize = 0;

    for range in state.selection().ranges() {
        let from = range.from();
        let to = range.to();
        changes.push(ChangeSpec::replace(from..to, text));

        let new_pos = (from as isize + delta + text.len() as isize).max(0) as usize;
        new_ranges.push(SelectionRange::cursor(new_pos));
        delta += text.len() as isize - (to - from) as isize;
    }

    TransactionSpec::new()
        .changes(changes)
        .selection(EditorSelection::create(
            new_ranges,
            state.selection().main_index(),
        ))
        .user_event(event)
        .scroll_into_view(true)
}

/// Inserts `TabSize` spaces (or replaces selections with spaces).
pub fn insert_tab_spec(state: &EditorState) -> TransactionSpec {
    let spaces = " ".repeat(*state.facet::<TabSize>());
    insert_text_spec(state, &spaces, UserEvent::input_type())
}

/// Deletes active selections, or the previous extended grapheme cluster (or atomic
/// hidden/replaced span) for collapsed carets.
pub fn delete_backward_spec(state: &EditorState) -> TransactionSpec {
    delete_backward_with_decorations_spec(state, &[])
}

/// Merges overlapping or duplicate deletion ranges `(from, to)` emitted by multi-cursor
/// delete commands so `ChangeSet::from_specs` never rejects them with `Overlapping`,
/// and computes the exact collapsed cursor positions after applying the merged deletes.
fn build_merged_delete_spec(
    raw_deletes: Vec<(usize, usize)>,
    main_index: usize,
    event: UserEvent,
) -> TransactionSpec {
    // 1. Merge overlapping `[from, to)` deletion ranges (already sorted by cursor order,
    //    but sort defensively in case a word/line boundary jumps behind an earlier cursor).
    let mut intervals: Vec<(usize, usize)> = raw_deletes
        .iter()
        .copied()
        .filter(|&(f, t)| f < t)
        .collect();
    intervals.sort_unstable_by_key(|&(f, t)| (f, t));

    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(intervals.len());
    for (f, t) in intervals {
        if let Some(last) = merged.last_mut()
            && f <= last.1
        {
            last.1 = last.1.max(t);
        } else {
            merged.push((f, t));
        }
    }

    // 2. Map every original cursor target `from` across the merged deletion set.
    let new_ranges: Vec<SelectionRange> = raw_deletes
        .iter()
        .map(|&(from, _)| {
            let mut removed_before = 0usize;
            for &(mf, mt) in &merged {
                if mt <= from {
                    removed_before += mt - mf;
                } else if mf < from {
                    removed_before += from - mf;
                    break;
                } else {
                    break;
                }
            }
            SelectionRange::cursor(from.saturating_sub(removed_before))
        })
        .collect();

    let changes: Vec<ChangeSpec> = merged
        .into_iter()
        .map(|(f, t)| ChangeSpec::delete(f..t))
        .collect();

    TransactionSpec::new()
        .changes(changes)
        .selection(EditorSelection::create(new_ranges, main_index))
        .user_event(event)
        .scroll_into_view(true)
}

/// Like [`delete_backward_spec`], also respecting view-scoped `Decoration::Replace` spans
/// (e.g. from [`EditorView::plugin_decorations`](damirror_view::EditorView::plugin_decorations)).
pub fn delete_backward_with_decorations_spec(
    state: &EditorState,
    extra_decorations: &[RangeSet<Decoration>],
) -> TransactionSpec {
    let doc = state.doc();
    let raw_deletes: Vec<(usize, usize)> = state
        .selection()
        .ranges()
        .iter()
        .map(|range| {
            if !range.is_empty() {
                (range.from(), range.to())
            } else if range.head > 0 {
                let raw = doc.prev_grapheme(range.head);
                let target =
                    skip_atomic_ranges_with(state, extra_decorations, range.head, raw, true);
                (target, range.head)
            } else {
                (0, 0)
            }
        })
        .collect();

    build_merged_delete_spec(
        raw_deletes,
        state.selection().main_index(),
        UserEvent::delete_backward(),
    )
}

/// Deletes active selections, or the next extended grapheme cluster (or atomic
/// hidden/replaced span) for collapsed carets.
pub fn delete_forward_spec(state: &EditorState) -> TransactionSpec {
    delete_forward_with_decorations_spec(state, &[])
}

/// Like [`delete_forward_spec`], also respecting view-scoped `Decoration::Replace` spans
/// (e.g. from [`EditorView::plugin_decorations`](damirror_view::EditorView::plugin_decorations)).
pub fn delete_forward_with_decorations_spec(
    state: &EditorState,
    extra_decorations: &[RangeSet<Decoration>],
) -> TransactionSpec {
    let doc = state.doc();
    let len = doc.len_bytes();
    let raw_deletes: Vec<(usize, usize)> = state
        .selection()
        .ranges()
        .iter()
        .map(|range| {
            if !range.is_empty() {
                (range.from(), range.to())
            } else if range.head < len {
                let raw = doc.next_grapheme(range.head);
                let target =
                    skip_atomic_ranges_with(state, extra_decorations, range.head, raw, false);
                (range.head, target)
            } else {
                (len, len)
            }
        })
        .collect();

    build_merged_delete_spec(
        raw_deletes,
        state.selection().main_index(),
        UserEvent::delete_forward(),
    )
}

/// Deletes backward to the previous word boundary (or deletes active selection).
pub fn delete_word_backward_spec(state: &EditorState) -> TransactionSpec {
    let doc = state.doc();
    let raw_deletes: Vec<(usize, usize)> = state
        .selection()
        .ranges()
        .iter()
        .map(|range| {
            if !range.is_empty() {
                (range.from(), range.to())
            } else {
                (prev_word_boundary(doc, range.head), range.head)
            }
        })
        .collect();

    build_merged_delete_spec(
        raw_deletes,
        state.selection().main_index(),
        UserEvent::delete_backward(),
    )
}

/// Deletes backward to the start of the current logical line (or deletes active selection).
pub fn delete_line_backward_spec(state: &EditorState) -> TransactionSpec {
    let doc = state.doc();
    let raw_deletes: Vec<(usize, usize)> = state
        .selection()
        .ranges()
        .iter()
        .map(|range| {
            if !range.is_empty() {
                (range.from(), range.to())
            } else {
                let line = doc.line_info_at(range.head);
                let target = if range.head > line.from {
                    line.from
                } else {
                    doc.prev_grapheme(range.head)
                };
                (target, range.head)
            }
        })
        .collect();

    build_merged_delete_spec(
        raw_deletes,
        state.selection().main_index(),
        UserEvent::delete_backward(),
    )
}

/// Moves all cursors horizontally by grapheme or word, optionally extending selection.
pub fn move_horizontal_spec(
    state: &EditorState,
    left: bool,
    by_word: bool,
    extend: bool,
) -> TransactionSpec {
    move_horizontal_with_decorations_spec(state, &[], left, by_word, extend)
}

/// Like [`move_horizontal_spec`], also skipping view-scoped `Decoration::Replace` spans
/// emitted by [`ViewPlugin`](damirror_view::ViewPlugin)s.
pub fn move_horizontal_with_decorations_spec(
    state: &EditorState,
    extra_decorations: &[RangeSet<Decoration>],
    left: bool,
    by_word: bool,
    extend: bool,
) -> TransactionSpec {
    let doc = state.doc();
    let ranges: Vec<SelectionRange> = state
        .selection()
        .ranges()
        .iter()
        .map(|r| {
            if !extend && !r.is_empty() && !by_word {
                let target = if left { r.from() } else { r.to() };
                return SelectionRange::cursor(target);
            }
            let raw_head = if by_word {
                if left {
                    prev_word_boundary(doc, r.head)
                } else {
                    next_word_boundary(doc, r.head)
                }
            } else if left {
                doc.prev_grapheme(r.head)
            } else {
                doc.next_grapheme(r.head)
            };
            let next_head =
                skip_atomic_ranges_with(state, extra_decorations, r.head, raw_head, left);
            if extend {
                SelectionRange {
                    anchor: r.anchor,
                    head: next_head,
                    affinity: Affinity::Downstream,
                    goal_x: None,
                }
            } else {
                SelectionRange::cursor(next_head)
            }
        })
        .collect();

    TransactionSpec::new()
        .selection(EditorSelection::create(
            ranges,
            state.selection().main_index(),
        ))
        .user_event(UserEvent::select())
        .scroll_into_view(true)
}

/// Moves cursors to the start or end of the current logical line.
pub fn move_line_boundary_spec(state: &EditorState, to_end: bool, extend: bool) -> TransactionSpec {
    let doc = state.doc();
    let ranges: Vec<SelectionRange> = state
        .selection()
        .ranges()
        .iter()
        .map(|r| {
            let line = doc.line_info_at(r.head);
            let target = if to_end { line.to } else { line.from };
            let affinity = if to_end {
                Affinity::Upstream
            } else {
                Affinity::Downstream
            };
            if extend {
                SelectionRange {
                    anchor: r.anchor,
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
            ranges,
            state.selection().main_index(),
        ))
        .user_event(UserEvent::select())
        .scroll_into_view(true)
}

/// Moves cursors to the start (`0`) or end (`doc.len_bytes()`) of the document.
pub fn move_doc_boundary_spec(state: &EditorState, to_end: bool, extend: bool) -> TransactionSpec {
    let target = if to_end { state.doc().len_bytes() } else { 0 };
    let r = state.selection().main();
    let sel = if extend {
        EditorSelection::single(r.anchor, target)
    } else {
        EditorSelection::cursor(target)
    };
    TransactionSpec::new()
        .selection(sel)
        .user_event(UserEvent::select())
        .scroll_into_view(true)
}

/// Selects the entire document.
pub fn select_all_spec(state: &EditorState) -> TransactionSpec {
    TransactionSpec::new()
        .selection(EditorSelection::single(0, state.doc().len_bytes()))
        .user_event(UserEvent::select())
}

/// Returns the concatenated text of all non-empty selections (joined by `\n`).
pub fn selected_text(state: &EditorState) -> String {
    let doc = state.doc();
    let mut parts = Vec::new();
    for r in state.selection().ranges() {
        if !r.is_empty() {
            parts.push(doc.slice_str(r.as_range()).into_owned());
        }
    }
    parts.join("\n")
}

// ---------------------------------------------------------------------------
// Line Manipulation, Block Indentation & Line Comment Toggling
// ---------------------------------------------------------------------------

fn range_line_span(doc: &Text, range: SelectionRange) -> (usize, usize) {
    let start_line = doc.line_of_byte(range.from());
    let mut end_line = doc.line_of_byte(range.to());
    if !range.is_empty() && end_line > start_line && range.to() == doc.line_info(end_line).from {
        end_line -= 1;
    }
    (start_line, end_line)
}

fn selected_line_indices(doc: &Text, sel: &EditorSelection) -> Vec<usize> {
    let mut lines = Vec::new();
    for &r in sel.ranges() {
        let (first, last) = range_line_span(doc, r);
        for l in first..=last {
            if lines.last() != Some(&l) {
                lines.push(l);
            }
        }
    }
    lines.sort_unstable();
    lines.dedup();
    lines
}

/// Groups selection ranges into sorted, non-overlapping line blocks `(first_line, last_line, range_indices)`.
/// When `merge_adjacent` is `true`, blocks whose line ranges are separated by at most 1 line
/// (so moving up/down would collide on the boundary line) are merged into a single block.
fn grouped_line_blocks(
    doc: &Text,
    selection: &EditorSelection,
    merge_adjacent: bool,
) -> Vec<(usize, usize, Vec<usize>)> {
    let mut blocks: Vec<(usize, usize, Vec<usize>)> = Vec::new();
    for (idx, r) in selection.ranges().iter().enumerate() {
        let (first, last) = range_line_span(doc, *r);
        if let Some(prev) = blocks.last_mut() {
            let touch = if merge_adjacent {
                first <= prev.1 + 1
            } else {
                first <= prev.1
            };
            if touch {
                prev.1 = prev.1.max(last);
                prev.2.push(idx);
                continue;
            }
        }
        blocks.push((first, last, vec![idx]));
    }
    blocks
}

fn line_break_str(doc: &Text, line_idx: usize) -> String {
    let info = doc.line_info(line_idx);
    if info.to_with_newline > info.to {
        doc.slice_str(info.to..info.to_with_newline).into_owned()
    } else if doc.len_lines() > 1 {
        let l0 = doc.line_info(0);
        if l0.to_with_newline > l0.to {
            doc.slice_str(l0.to..l0.to_with_newline).into_owned()
        } else {
            "\n".to_owned()
        }
    } else {
        "\n".to_owned()
    }
}

/// Moves the line(s) covered by every active selection up by one line (`Alt-Up`).
/// Returns `None` if no selected block can move upward.
pub fn move_line_up_spec(state: &EditorState) -> Option<TransactionSpec> {
    let doc = state.doc();
    let sel = state.selection();
    // Blocks separated by only 1 line (`first == prev.last + 2`) would both touch the
    // shared intervening line when moving up, so merge whenever `first <= prev.last + 2`.
    let mut blocks: Vec<(usize, usize, Vec<usize>)> = Vec::new();
    for (idx, r) in sel.ranges().iter().enumerate() {
        let (first, last) = range_line_span(doc, *r);
        if let Some(prev) = blocks.last_mut()
            && first <= prev.1 + 1
        {
            prev.1 = prev.1.max(last);
            prev.2.push(idx);
            continue;
        }
        blocks.push((first, last, vec![idx]));
    }

    let mut changes = Vec::new();
    let mut next_ranges = sel.ranges().to_vec();

    for (first, last, members) in blocks {
        if first == 0 {
            continue;
        }
        let above_info = doc.line_info(first - 1);
        let block_start = doc.line_info(first).from;
        let block_end = doc.line_info(last).to;
        let sep = doc.slice_str(above_info.to..above_info.to_with_newline);

        let above_text = doc.line_text(first - 1);
        let block_text = doc.slice_str(block_start..block_end);
        let shift = block_start - above_info.from;
        let replacement = format!("{block_text}{sep}{above_text}");

        changes.push(ChangeSpec::replace(above_info.from..block_end, replacement));
        for idx in members {
            let r = sel.ranges()[idx];
            next_ranges[idx] =
                SelectionRange::range(r.anchor.saturating_sub(shift), r.head.saturating_sub(shift));
        }
    }

    if changes.is_empty() {
        return None;
    }

    Some(
        TransactionSpec::new()
            .changes(changes)
            .selection(EditorSelection::create(next_ranges, sel.main_index()))
            .user_event(UserEvent::new_static("move.line"))
            .scroll_into_view(true),
    )
}

/// Moves the line(s) covered by every active selection down by one line (`Alt-Down`).
/// Returns `None` if no selected block can move downward.
pub fn move_line_down_spec(state: &EditorState) -> Option<TransactionSpec> {
    let doc = state.doc();
    let sel = state.selection();
    let line_count = doc.len_lines();

    let mut blocks: Vec<(usize, usize, Vec<usize>)> = Vec::new();
    for (idx, r) in sel.ranges().iter().enumerate() {
        let (first, last) = range_line_span(doc, *r);
        if let Some(prev) = blocks.last_mut()
            && first <= prev.1 + 1
        {
            prev.1 = prev.1.max(last);
            prev.2.push(idx);
            continue;
        }
        blocks.push((first, last, vec![idx]));
    }

    let mut changes = Vec::new();
    let mut next_ranges = sel.ranges().to_vec();

    for (first, last, members) in blocks {
        if last + 1 >= line_count {
            continue;
        }
        let block_start = doc.line_info(first).from;
        let last_info = doc.line_info(last);
        let block_end = last_info.to;
        let below_info = doc.line_info(last + 1);
        let sep = doc.slice_str(last_info.to..last_info.to_with_newline);

        let block_text = doc.slice_str(block_start..block_end);
        let below_text = doc.line_text(last + 1);
        let shift = below_text.len() + sep.len();
        let replacement = format!("{below_text}{sep}{block_text}");

        changes.push(ChangeSpec::replace(block_start..below_info.to, replacement));
        for idx in members {
            let r = sel.ranges()[idx];
            next_ranges[idx] = SelectionRange::range(r.anchor + shift, r.head + shift);
        }
    }

    if changes.is_empty() {
        return None;
    }

    Some(
        TransactionSpec::new()
            .changes(changes)
            .selection(EditorSelection::create(next_ranges, sel.main_index()))
            .user_event(UserEvent::new_static("move.line"))
            .scroll_into_view(true),
    )
}

/// Duplicates the line(s) covered by every active selection upward (`Shift-Alt-Up`),
/// keeping the selections on the upper copies.
pub fn copy_line_up_spec(state: &EditorState) -> TransactionSpec {
    let doc = state.doc();
    let sel = state.selection();
    let blocks = grouped_line_blocks(doc, sel, false);

    let mut changes = Vec::with_capacity(blocks.len());
    let mut next_ranges = sel.ranges().to_vec();
    let mut delta = 0usize;

    for (first, last, members) in blocks {
        let block_start = doc.line_info(first).from;
        let block_end = doc.line_info(last).to;
        let sep = line_break_str(doc, last);
        let block_text = doc.slice_str(block_start..block_end);
        let inserted = format!("{sep}{block_text}");
        let ins_len = inserted.len();

        for idx in members {
            let r = sel.ranges()[idx];
            next_ranges[idx] = SelectionRange::range(r.anchor + delta, r.head + delta);
        }
        changes.push(ChangeSpec::insert(block_end, inserted));
        delta += ins_len;
    }

    TransactionSpec::new()
        .changes(changes)
        .selection(EditorSelection::create(next_ranges, sel.main_index()))
        .user_event(UserEvent::input_type())
        .scroll_into_view(true)
}

/// Duplicates the line(s) covered by every active selection downward (`Shift-Alt-Down`),
/// moving the selections onto the newly created lower copies.
pub fn copy_line_down_spec(state: &EditorState) -> TransactionSpec {
    let doc = state.doc();
    let sel = state.selection();
    let blocks = grouped_line_blocks(doc, sel, false);

    let mut changes = Vec::with_capacity(blocks.len());
    let mut next_ranges = sel.ranges().to_vec();
    let mut delta = 0usize;

    for (first, last, members) in blocks {
        let block_start = doc.line_info(first).from;
        let block_end = doc.line_info(last).to;
        let sep = line_break_str(doc, last);
        let block_text = doc.slice_str(block_start..block_end);
        let inserted = format!("{sep}{block_text}");
        let ins_len = inserted.len();

        delta += ins_len;
        for idx in members {
            let r = sel.ranges()[idx];
            next_ranges[idx] = SelectionRange::range(r.anchor + delta, r.head + delta);
        }
        changes.push(ChangeSpec::insert(block_end, inserted));
    }

    TransactionSpec::new()
        .changes(changes)
        .selection(EditorSelection::create(next_ranges, sel.main_index()))
        .user_event(UserEvent::input_type())
        .scroll_into_view(true)
}

/// Indents every line touched by the active selection(s) by [`TabSize`] spaces (`Mod-]`).
pub fn indent_more_spec(state: &EditorState) -> TransactionSpec {
    let doc = state.doc();
    let indent = " ".repeat(*state.facet::<TabSize>());
    let lines = selected_line_indices(doc, state.selection());
    let changes: Vec<ChangeSpec> = lines
        .into_iter()
        .map(|l| ChangeSpec::insert(doc.line_info(l).from, indent.as_str()))
        .collect();

    TransactionSpec::new()
        .changes(changes)
        .user_event(UserEvent::new_static("input.indent"))
        .scroll_into_view(true)
}

/// Dedents every line touched by the active selection(s) by up to [`TabSize`] leading spaces
/// or one leading tab (`Mod-[` / `Shift-Tab`). Returns `None` if no line can be dedented.
pub fn indent_less_spec(state: &EditorState) -> Option<TransactionSpec> {
    let doc = state.doc();
    let tab = *state.facet::<TabSize>();
    let lines = selected_line_indices(doc, state.selection());
    let mut changes = Vec::new();

    for l in lines {
        let info = doc.line_info(l);
        let text = doc.line_text(l);
        let bytes = text.as_bytes();
        if bytes.first() == Some(&b'\t') {
            changes.push(ChangeSpec::delete(info.from..info.from + 1));
        } else {
            let spaces = bytes.iter().take(tab).take_while(|&&b| b == b' ').count();
            if spaces > 0 {
                changes.push(ChangeSpec::delete(info.from..info.from + spaces));
            }
        }
    }

    if changes.is_empty() {
        return None;
    }

    Some(
        TransactionSpec::new()
            .changes(changes)
            .user_event(UserEvent::new_static("delete.dedent"))
            .scroll_into_view(true),
    )
}

/// Toggles line comments across all selected lines using [`CommentTokensFacet`] (`Mod-/`).
pub fn toggle_line_comment_spec(state: &EditorState) -> TransactionSpec {
    let doc = state.doc();
    let token = state.facet::<CommentTokensFacet>().clone();
    let token_sp = format!("{token} ");
    let lines = selected_line_indices(doc, state.selection());

    let non_blank: Vec<usize> = lines
        .iter()
        .copied()
        .filter(|&l| !doc.line_text(l).trim().is_empty())
        .collect();
    let target_lines = if non_blank.is_empty() {
        &lines
    } else {
        &non_blank
    };

    let token_str: &str = token.as_ref();
    let all_commented = target_lines
        .iter()
        .all(|&l| doc.line_text(l).trim_start().starts_with(token_str));

    let mut changes = Vec::new();
    if all_commented {
        for &l in target_lines {
            let info = doc.line_info(l);
            let text = doc.line_text(l);
            let indent = text.len() - text.trim_start().len();
            let rest = &text[indent..];
            let remove_len = if rest.starts_with(&token_sp) {
                token_sp.len()
            } else {
                token.len()
            };
            changes.push(ChangeSpec::delete(
                info.from + indent..info.from + indent + remove_len,
            ));
        }
    } else {
        let min_indent = target_lines
            .iter()
            .map(|&l| {
                let t = doc.line_text(l);
                t.len() - t.trim_start().len()
            })
            .min()
            .unwrap_or(0);
        for &l in target_lines {
            let info = doc.line_info(l);
            let text = doc.line_text(l);
            let col = text.floor_char_boundary(min_indent.min(text.len()));
            changes.push(ChangeSpec::insert(info.from + col, token_sp.as_str()));
        }
    }

    TransactionSpec::new()
        .changes(changes)
        .user_event(UserEvent::new_static("input.comment"))
        .scroll_into_view(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use damirror_state::Text;
    use damirror_view::cursor::word_range_at;

    #[test]
    fn multi_cursor_insert_and_grapheme_backspace() {
        let sel =
            EditorSelection::create([SelectionRange::cursor(0), SelectionRange::cursor(4)], 0);
        let state = EditorState::create_with_selection("foo bar", sel, ());

        let state = state
            .update(insert_text_spec(&state, "😀", UserEvent::input_type()))
            .unwrap()
            .into_state();
        assert_eq!(state.doc().to_string(), "😀foo 😀bar");
        assert_eq!(state.selection().ranges()[0], SelectionRange::cursor(4));
        assert_eq!(state.selection().ranges()[1], SelectionRange::cursor(12));

        let state = state
            .update(delete_backward_spec(&state))
            .unwrap()
            .into_state();
        assert_eq!(state.doc().to_string(), "foo bar");
        assert_eq!(state.selection().ranges()[0], SelectionRange::cursor(0));
        assert_eq!(state.selection().ranges()[1], SelectionRange::cursor(4));
    }

    #[test]
    fn word_boundaries_and_double_click_ranges() {
        let doc = Text::from("hello_world(foo + bar)");
        assert_eq!(word_range_at(&doc, 3), 0..11);
        assert_eq!(word_range_at(&doc, 11), 11..12);
        assert_eq!(next_word_boundary(&doc, 0), 11);
        assert_eq!(next_word_boundary(&doc, 11), 12);
        assert_eq!(next_word_boundary(&doc, 12), 15);
        assert_eq!(prev_word_boundary(&doc, 15), 12);
        assert_eq!(prev_word_boundary(&doc, 12), 11);
        assert_eq!(prev_word_boundary(&doc, 11), 0);
    }

    #[test]
    fn horizontal_and_line_navigation() {
        let state =
            EditorState::create_with_selection("abc\ndef", EditorSelection::single(1, 3), ());
        let collapsed = state
            .update(move_horizontal_spec(&state, true, false, false))
            .unwrap()
            .into_state();
        assert_eq!(collapsed.selection().main(), SelectionRange::cursor(1));

        let at_end = collapsed
            .update(move_line_boundary_spec(&collapsed, true, false))
            .unwrap()
            .into_state();
        assert_eq!(at_end.selection().main().head, 3);
        assert_eq!(at_end.selection().main().affinity, Affinity::Upstream);
    }

    #[test]
    fn move_and_copy_lines_preserve_selection() {
        let state = EditorState::create_with_selection(
            "alpha\nbeta\ngamma",
            EditorSelection::cursor(7), // inside "beta"
            (),
        );
        let moved_up = state
            .update(move_line_up_spec(&state).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(moved_up.doc().to_string(), "beta\nalpha\ngamma");
        assert_eq!(moved_up.selection().main().head, 1);

        let moved_down = moved_up
            .update(move_line_down_spec(&moved_up).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(moved_down.doc().to_string(), "alpha\nbeta\ngamma");
        assert_eq!(moved_down.selection().main().head, 7);

        let dup_down = moved_down
            .update(copy_line_down_spec(&moved_down))
            .unwrap()
            .into_state();
        assert_eq!(dup_down.doc().to_string(), "alpha\nbeta\nbeta\ngamma");
        assert_eq!(dup_down.selection().main().head, 12);
    }

    #[test]
    fn indent_more_less_and_toggle_line_comment() {
        let state = EditorState::create_with_selection(
            "  let a = 1;\n  let b = 2;",
            EditorSelection::single(2, 24),
            (),
        );

        let indented = state.update(indent_more_spec(&state)).unwrap().into_state();
        assert_eq!(
            indented.doc().to_string(),
            "      let a = 1;\n      let b = 2;"
        );

        let dedented = indented
            .update(indent_less_spec(&indented).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(dedented.doc().to_string(), "  let a = 1;\n  let b = 2;");

        let commented = dedented
            .update(toggle_line_comment_spec(&dedented))
            .unwrap()
            .into_state();
        assert_eq!(
            commented.doc().to_string(),
            "  // let a = 1;\n  // let b = 2;"
        );

        let uncommented = commented
            .update(toggle_line_comment_spec(&commented))
            .unwrap()
            .into_state();
        assert_eq!(uncommented.doc().to_string(), "  let a = 1;\n  let b = 2;");

        // Custom `#` comment token override works identically!
        let py = EditorState::create("x = 1", comment_tokens("#"));
        let py_commented = py
            .update(toggle_line_comment_spec(&py))
            .unwrap()
            .into_state();
        assert_eq!(py_commented.doc().to_string(), "# x = 1");
    }
}
