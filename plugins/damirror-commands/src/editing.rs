//! Standard text editing and cursor movement commands producing [`TransactionSpec`]s.

use damirror_state::{
    Affinity, ChangeSpec, EditorSelection, EditorState, SelectionRange, TabSize, TransactionSpec,
    UserEvent,
};
use damirror_view::cursor::{next_word_boundary, prev_word_boundary};
use damirror_view::display_map::skip_atomic_ranges;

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

/// Deletes active selections, or the previous extended grapheme cluster for collapsed carets.
pub fn delete_backward_spec(state: &EditorState) -> TransactionSpec {
    let doc = state.doc();
    let mut changes = Vec::new();
    let mut new_ranges = Vec::with_capacity(state.selection().ranges().len());
    let mut delta: isize = 0;

    for range in state.selection().ranges() {
        let (from, to) = if !range.is_empty() {
            (range.from(), range.to())
        } else if range.head > 0 {
            (doc.prev_grapheme(range.head), range.head)
        } else {
            (0, 0)
        };

        if from < to {
            changes.push(ChangeSpec::delete(from..to));
        }
        let new_pos = (from as isize + delta).max(0) as usize;
        new_ranges.push(SelectionRange::cursor(new_pos));
        delta -= (to - from) as isize;
    }

    TransactionSpec::new()
        .changes(changes)
        .selection(EditorSelection::create(
            new_ranges,
            state.selection().main_index(),
        ))
        .user_event(UserEvent::delete_backward())
        .scroll_into_view(true)
}

/// Deletes active selections, or the next extended grapheme cluster for collapsed carets.
pub fn delete_forward_spec(state: &EditorState) -> TransactionSpec {
    let doc = state.doc();
    let len = doc.len_bytes();
    let mut changes = Vec::new();
    let mut new_ranges = Vec::with_capacity(state.selection().ranges().len());
    let mut delta: isize = 0;

    for range in state.selection().ranges() {
        let (from, to) = if !range.is_empty() {
            (range.from(), range.to())
        } else if range.head < len {
            (range.head, doc.next_grapheme(range.head))
        } else {
            (len, len)
        };

        if from < to {
            changes.push(ChangeSpec::delete(from..to));
        }
        let new_pos = (from as isize + delta).max(0) as usize;
        new_ranges.push(SelectionRange::cursor(new_pos));
        delta -= (to - from) as isize;
    }

    TransactionSpec::new()
        .changes(changes)
        .selection(EditorSelection::create(
            new_ranges,
            state.selection().main_index(),
        ))
        .user_event(UserEvent::delete_forward())
        .scroll_into_view(true)
}

/// Deletes backward to the previous word boundary (or deletes active selection).
pub fn delete_word_backward_spec(state: &EditorState) -> TransactionSpec {
    let doc = state.doc();
    let mut changes = Vec::new();
    let mut new_ranges = Vec::with_capacity(state.selection().ranges().len());
    let mut delta: isize = 0;

    for range in state.selection().ranges() {
        let (from, to) = if !range.is_empty() {
            (range.from(), range.to())
        } else {
            (prev_word_boundary(doc, range.head), range.head)
        };
        if from < to {
            changes.push(ChangeSpec::delete(from..to));
        }
        let new_pos = (from as isize + delta).max(0) as usize;
        new_ranges.push(SelectionRange::cursor(new_pos));
        delta -= (to - from) as isize;
    }

    TransactionSpec::new()
        .changes(changes)
        .selection(EditorSelection::create(
            new_ranges,
            state.selection().main_index(),
        ))
        .user_event(UserEvent::delete_backward())
        .scroll_into_view(true)
}

/// Deletes backward to the start of the current logical line (or deletes active selection).
pub fn delete_line_backward_spec(state: &EditorState) -> TransactionSpec {
    let doc = state.doc();
    let mut changes = Vec::new();
    let mut new_ranges = Vec::with_capacity(state.selection().ranges().len());
    let mut delta: isize = 0;

    for range in state.selection().ranges() {
        let (from, to) = if !range.is_empty() {
            (range.from(), range.to())
        } else {
            let line = doc.line_info_at(range.head);
            let target = if range.head > line.from {
                line.from
            } else {
                doc.prev_grapheme(range.head)
            };
            (target, range.head)
        };
        if from < to {
            changes.push(ChangeSpec::delete(from..to));
        }
        let new_pos = (from as isize + delta).max(0) as usize;
        new_ranges.push(SelectionRange::cursor(new_pos));
        delta -= (to - from) as isize;
    }

    TransactionSpec::new()
        .changes(changes)
        .selection(EditorSelection::create(
            new_ranges,
            state.selection().main_index(),
        ))
        .user_event(UserEvent::delete_backward())
        .scroll_into_view(true)
}

/// Moves all cursors horizontally by grapheme or word, optionally extending selection.
pub fn move_horizontal_spec(
    state: &EditorState,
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
            let next_head = skip_atomic_ranges(state, r.head, raw_head, left);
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
pub fn move_line_boundary_spec(
    state: &EditorState,
    to_end: bool,
    extend: bool,
) -> TransactionSpec {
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

#[cfg(test)]
mod tests {
    use super::*;
    use damirror_state::Text;
    use damirror_view::cursor::word_range_at;

    #[test]
    fn multi_cursor_insert_and_grapheme_backspace() {
        let sel = EditorSelection::create(
            [SelectionRange::cursor(0), SelectionRange::cursor(4)],
            0,
        );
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
}
