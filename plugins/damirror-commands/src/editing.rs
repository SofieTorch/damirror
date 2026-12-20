//! Standard text editing and cursor movement commands producing [`TransactionSpec`]s.

use std::sync::Arc;

use damirror_state::{
    Affinity, ChangeSpec, EditorSelection, EditorState, Extension, Facet, LineInfo, RangeSet,
    SelectionRange, TabSize, Text, TransactionSpec, UserEvent, facet_of,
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
    let ranges = state.selection().ranges();
    let shared: Arc<str> = Arc::from(text);
    let mut changes = Vec::with_capacity(ranges.len());
    let mut new_ranges = Vec::with_capacity(ranges.len());
    let mut delta: isize = 0;

    for range in ranges {
        let from = range.from();
        let to = range.to();
        changes.push(ChangeSpec::replace(from..to, Arc::clone(&shared)));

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

    // 2. Map every original cursor target `from` across the merged deletion set in O(K log K)
    //    via prefix sums + binary search (avoiding O(K^2) with thousands of multi-cursors).
    let mut prefix_removed = Vec::with_capacity(merged.len() + 1);
    prefix_removed.push(0usize);
    let mut acc = 0usize;
    for &(mf, mt) in &merged {
        acc += mt - mf;
        prefix_removed.push(acc);
    }

    let new_ranges: Vec<SelectionRange> = raw_deletes
        .iter()
        .map(|&(from, _)| {
            let k = merged.partition_point(|&(_, mt)| mt <= from);
            let mut removed_before = prefix_removed[k];
            if let Some(&(mf, _)) = merged.get(k)
                && mf < from
            {
                removed_before += from - mf;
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

/// Deletes only non-empty selection ranges while leaving collapsed carets untouched
/// (used by `Mod-x` Cut so multi-cursor cuts never eat unselected characters at empty carets).
pub fn delete_selections_spec(state: &EditorState, event: UserEvent) -> Option<TransactionSpec> {
    let ranges = state.selection().ranges();
    if ranges.iter().all(|r| r.is_empty()) {
        return None;
    }
    let raw_deletes: Vec<(usize, usize)> = ranges
        .iter()
        .map(|r| {
            if r.is_empty() {
                (r.head, r.head)
            } else {
                (r.from(), r.to())
            }
        })
        .collect();
    Some(build_merged_delete_spec(
        raw_deletes,
        state.selection().main_index(),
        event,
    ))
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
    let mut non_empty = state.selection().ranges().iter().filter(|r| !r.is_empty());
    let Some(first) = non_empty.next() else {
        return String::new();
    };
    let Some(second) = non_empty.next() else {
        // Fast path: avoid intermediate Vec + join copy on huge single selections (e.g., Cmd+A).
        return doc.slice_str(first.as_range()).into_owned();
    };
    let mut total_bytes = (first.to() - first.from()) + 1 + (second.to() - second.from());
    for r in state
        .selection()
        .ranges()
        .iter()
        .filter(|r| !r.is_empty())
        .skip(2)
    {
        total_bytes = total_bytes.saturating_add(1 + (r.to() - r.from()));
    }
    let mut out = String::with_capacity(total_bytes);
    out.push_str(&doc.slice_str(first.as_range()));
    out.push('\n');
    out.push_str(&doc.slice_str(second.as_range()));
    for r in non_empty {
        out.push('\n');
        out.push_str(&doc.slice_str(r.as_range()));
    }
    out
}

/// Cuts the entire logical line(s) containing each cursor, returning `(clipboard_text, spec)`.
///
/// Mirrors CodeMirror 6 / VS Code's `Mod-x` behavior when nothing is selected:
/// - Each cut line (or contiguous block of cursors on adjacent lines) includes its trailing
///   line break in `clipboard_text` so pasting inserts whole line(s).
/// - Cutting the last line when it has no trailing newline also removes the preceding line break
///   so no stray blank line is left behind.
/// - Adjacent or same-line cursors are merged into non-overlapping deletions.
/// - Returns `None` if the document is empty.
pub fn cut_line_spec(state: &EditorState) -> Option<(String, TransactionSpec)> {
    let doc = state.doc();
    if doc.is_empty() {
        return None;
    }
    let (ranges, total_lines) = selected_line_ranges(doc, state.selection());
    if total_lines == 0 {
        return None;
    }

    let mut changes = Vec::with_capacity(ranges.len());
    let mut clipboard = String::new();

    for (first, last) in ranges {
        let first_info = doc.line_info(first);
        let last_info = doc.line_info(last);
        let has_trailing_nl = last_info.to_with_newline > last_info.to;

        if has_trailing_nl {
            for chunk in doc
                .rope()
                .byte_slice(first_info.from..last_info.to_with_newline)
                .chunks()
            {
                clipboard.push_str(chunk);
            }
            changes.push(ChangeSpec::delete(
                first_info.from..last_info.to_with_newline,
            ));
        } else {
            let sep = line_break_str(doc, last);
            for chunk in doc
                .rope()
                .byte_slice(first_info.from..last_info.to)
                .chunks()
            {
                clipboard.push_str(chunk);
            }
            clipboard.push_str(&sep);
            let del_from = if first > 0 {
                doc.line_info(first - 1).to
            } else {
                0
            };
            changes.push(ChangeSpec::delete(del_from..last_info.to));
        }
    }

    if changes.is_empty() {
        return None;
    }

    let spec = TransactionSpec::new()
        .changes(changes)
        .user_event(UserEvent::new_static("delete.cut"))
        .scroll_into_view(true);

    Some((clipboard, spec))
}

// ---------------------------------------------------------------------------
// Line Manipulation, Block Indentation & Line Comment Toggling
// ---------------------------------------------------------------------------

/// Contiguous selected line count above which bulk line commands (`indent_more_spec`,
/// `indent_less_spec`, `toggle_line_comment_spec`) coalesce edits into a single
/// `ChangeSpec::replace` per contiguous block instead of emitting one `ChangeSpec` per line.
const COALESCE_BULK_LINES_THRESHOLD: usize = 512;

/// Reproduces `EditorSelection` mapping (`SelectionRange::map(..., Assoc::After)`)
/// across a monotonic sequence of non-overlapping atomic edits `(at, delete_len, insert_len)`
/// in `O(C log C + E)` time so coalesced bulk commands preserve exact cursor/selection positions.
struct SelectionEndpointMapper {
    orig: Vec<SelectionRange>,
    main_index: usize,
    /// `(orig_byte_pos, range_idx, is_head)` sorted ascending by `orig_byte_pos`.
    endpoints: Vec<(usize, usize, bool)>,
    mapped: Vec<(usize, usize)>,
    cursor: usize,
    delta: isize,
}

impl SelectionEndpointMapper {
    fn new(sel: &EditorSelection) -> Self {
        let orig = sel.ranges().to_vec();
        let mut endpoints = Vec::with_capacity(orig.len() * 2);
        for (idx, r) in orig.iter().enumerate() {
            endpoints.push((r.anchor, idx, false));
            endpoints.push((r.head, idx, true));
        }
        endpoints.sort_unstable_by_key(|&(pos, _, _)| pos);
        let mapped = orig.iter().map(|r| (r.anchor, r.head)).collect();
        Self {
            orig,
            main_index: sel.main_index(),
            endpoints,
            mapped,
            cursor: 0,
            delta: 0,
        }
    }

    #[inline]
    fn record(&mut self, idx: usize, is_head: bool, pos: usize) {
        if is_head {
            self.mapped[idx].1 = pos;
        } else {
            self.mapped[idx].0 = pos;
        }
    }

    #[inline]
    fn apply_edit(&mut self, at: usize, delete_len: usize, insert_len: usize) {
        let edit_end = at + delete_len;
        while self.cursor < self.endpoints.len() {
            let (pos, idx, is_head) = self.endpoints[self.cursor];
            if pos < at {
                let mapped = (pos as isize + self.delta) as usize;
                self.record(idx, is_head, mapped);
                self.cursor += 1;
            } else if pos <= edit_end {
                let mapped = (at as isize + self.delta) as usize + insert_len;
                self.record(idx, is_head, mapped);
                self.cursor += 1;
            } else {
                break;
            }
        }
        self.delta += insert_len as isize - delete_len as isize;
    }

    fn finish(mut self) -> EditorSelection {
        while self.cursor < self.endpoints.len() {
            let (pos, idx, is_head) = self.endpoints[self.cursor];
            let mapped = (pos as isize + self.delta) as usize;
            self.record(idx, is_head, mapped);
            self.cursor += 1;
        }
        let ranges: Vec<SelectionRange> = self
            .orig
            .iter()
            .zip(self.mapped)
            .map(|(orig, (anchor, head))| {
                SelectionRange::range(anchor, head).with_affinity(orig.affinity)
            })
            .collect();
        EditorSelection::create(ranges, self.main_index)
    }
}

fn line_dedent_bytes<'a>(chunks: impl Iterator<Item = &'a str>, tab: usize) -> usize {
    let mut spaces = 0usize;
    for chunk in chunks {
        for &b in chunk.as_bytes() {
            if spaces == 0 && b == b'\t' {
                return 1;
            }
            if b == b' ' && spaces < tab {
                spaces += 1;
                if spaces >= tab {
                    return spaces;
                }
            } else {
                return spaces;
            }
        }
    }
    spaces
}

fn push_chunks_skipping<'a>(
    out: &mut String,
    chunks: impl Iterator<Item = &'a str>,
    mut skip: usize,
) {
    for chunk in chunks {
        if skip == 0 {
            out.push_str(chunk);
        } else if skip >= chunk.len() {
            skip -= chunk.len();
        } else {
            out.push_str(&chunk[skip..]);
            skip = 0;
        }
    }
}

/// Computes content byte length of a line excluding any trailing line break recognized by
/// `Text::line_info` (`\r\n`, `\n`, `\r`, `\x0B`, `\x0C`, U+0085, U+2028, U+2029) from its
/// final `<= 3` bytes.
fn trailing_content_len<'a>(tail_chunks: impl Iterator<Item = &'a str>, raw_len: usize) -> usize {
    if raw_len == 0 {
        return 0;
    }
    let mut tail = [0u8; 3];
    let mut tail_len = 0usize;
    for chunk in tail_chunks {
        let bytes = chunk.as_bytes();
        if bytes.len() >= 3 {
            tail.copy_from_slice(&bytes[bytes.len() - 3..]);
            tail_len = 3;
        } else {
            for &b in bytes {
                if tail_len < 3 {
                    tail[tail_len] = b;
                    tail_len += 1;
                } else {
                    tail[0] = tail[1];
                    tail[1] = tail[2];
                    tail[2] = b;
                }
            }
        }
    }
    if tail_len == 0 {
        return raw_len;
    }
    let nl_len = match tail[tail_len - 1] {
        b'\n' => {
            if tail_len >= 2 && tail[tail_len - 2] == b'\r' {
                2
            } else {
                1
            }
        }
        b'\r' | 0x0B | 0x0C => 1,
        0x85 if tail_len >= 2 && tail[tail_len - 2] == 0xC2 => 2,
        0xA8 | 0xA9
            if tail_len >= 3 && tail[tail_len - 2] == 0x80 && tail[tail_len - 3] == 0xE2 =>
        {
            3
        }
        _ => 0,
    };
    raw_len - nl_len
}

struct RopeLineCommentScan {
    content_len: usize,
    is_blank: bool,
    indent_bytes: usize,
    comment_remove_len: usize,
}

fn scan_rope_line_comment<'a>(
    chunks: impl Iterator<Item = &'a str>,
    content_len: usize,
    token: &str,
    token_sp: &str,
) -> RopeLineCommentScan {
    let mut pos = 0usize;
    let mut found_non_ws = false;
    let mut indent_bytes = 0usize;
    let token_sp_bytes = token_sp.as_bytes();
    let mut matched = 0usize;
    let mut matching = true;

    for chunk in chunks {
        if pos >= content_len {
            break;
        }
        let take = chunk.len().min(content_len - pos);
        let slice = &chunk[..take];
        let mut slice_start = 0usize;

        if !found_non_ws {
            for ch in slice.chars() {
                if ch.is_whitespace() {
                    let len = ch.len_utf8();
                    indent_bytes += len;
                    slice_start += len;
                } else {
                    found_non_ws = true;
                    break;
                }
            }
        }

        if found_non_ws && matching {
            for &b in &slice.as_bytes()[slice_start..] {
                if matched < token_sp_bytes.len() && b == token_sp_bytes[matched] {
                    matched += 1;
                    if matched == token_sp_bytes.len() {
                        matching = false;
                        break;
                    }
                } else {
                    matching = false;
                    break;
                }
            }
        }

        pos += take;
        if found_non_ws && !matching {
            break;
        }
    }

    if !found_non_ws {
        return RopeLineCommentScan {
            content_len,
            is_blank: true,
            indent_bytes,
            comment_remove_len: 0,
        };
    }

    let comment_remove_len = if matched == token_sp.len() {
        token_sp.len()
    } else if matched >= token.len() {
        token.len()
    } else {
        0
    };

    RopeLineCommentScan {
        content_len,
        is_blank: false,
        indent_bytes,
        comment_remove_len,
    }
}

fn push_chunks_with_delete<'a>(
    out: &mut String,
    chunks: impl Iterator<Item = &'a str>,
    del_start: usize,
    del_len: usize,
) {
    let del_end = del_start + del_len;
    let mut offset = 0usize;
    for chunk in chunks {
        let chunk_end = offset + chunk.len();
        if chunk_end <= del_start || offset >= del_end {
            out.push_str(chunk);
        } else {
            if offset < del_start {
                out.push_str(&chunk[..del_start - offset]);
            }
            if chunk_end > del_end {
                out.push_str(&chunk[del_end - offset..]);
            }
        }
        offset = chunk_end;
    }
}

fn push_chunks_with_insert<'a>(
    out: &mut String,
    chunks: impl Iterator<Item = &'a str>,
    desired_at: usize,
    insert: &str,
) -> usize {
    let mut offset = 0usize;
    let mut inserted_at = None;
    for chunk in chunks {
        let chunk_end = offset + chunk.len();
        if inserted_at.is_none() && desired_at <= chunk_end {
            let mut rel = desired_at - offset;
            while rel > 0 && !chunk.is_char_boundary(rel) {
                rel -= 1;
            }
            out.push_str(&chunk[..rel]);
            out.push_str(insert);
            out.push_str(&chunk[rel..]);
            inserted_at = Some(offset + rel);
        } else {
            out.push_str(chunk);
        }
        offset = chunk_end;
    }
    match inserted_at {
        Some(at) => at,
        None => {
            out.push_str(insert);
            offset
        }
    }
}

fn range_line_span(doc: &Text, range: SelectionRange) -> (usize, usize) {
    let start_line = doc.line_of_byte(range.from());
    let mut end_line = doc.line_of_byte(range.to());
    if !range.is_empty() && end_line > start_line && range.to() == doc.line_info(end_line).from {
        end_line -= 1;
    }
    (start_line, end_line)
}

/// Returns sorted, merged inclusive logical line ranges `(first, last)` plus total unique line
/// count in `O(C log C)` without allocating a `Vec<usize>` proportional to selected lines.
fn selected_line_ranges(doc: &Text, sel: &EditorSelection) -> (Vec<(usize, usize)>, usize) {
    let mut spans: Vec<(usize, usize)> = sel
        .ranges()
        .iter()
        .map(|&r| range_line_span(doc, r))
        .collect();
    spans.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(spans.len());
    let mut total_lines = 0usize;
    for (first, last) in spans {
        if let Some(prev) = merged.last_mut()
            && first <= prev.1.saturating_add(1)
        {
            if last > prev.1 {
                total_lines = total_lines.saturating_add(last - prev.1);
                prev.1 = last;
            }
        } else {
            total_lines = total_lines.saturating_add(last - first + 1);
            merged.push((first, last));
        }
    }
    (merged, total_lines)
}

/// Streams a single pre-sized copy of `sep + doc[start..end]` directly from rope chunks
/// (half the peak memory of `doc.slice_str(...)` + `format!`).
fn concat_sep_and_slice(doc: &Text, sep: &str, range: std::ops::Range<usize>) -> String {
    let mut out = String::with_capacity(sep.len().saturating_add(range.end - range.start));
    out.push_str(sep);
    for chunk in doc.rope().byte_slice(range).chunks() {
        out.push_str(chunk);
    }
    out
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
        let last_info = doc.line_info(last);
        let block_end = last_info.to;
        let sep = doc.slice_str(above_info.to..above_info.to_with_newline);

        let above_text = doc.line_text(first - 1);
        let shift = block_start - above_info.from;
        let new_block_end_with_nl = (block_end - shift) + sep.len();

        // O(single_line) 2-op swap: delete the single line above the block and re-insert it
        // immediately after `block_end` — moves even a 2,000,000-line (250 MB) selection
        // without copying `block_text`!
        let mut inserted = String::with_capacity(sep.len() + above_text.len());
        inserted.push_str(&sep);
        inserted.push_str(&above_text);
        changes.push(ChangeSpec::delete(above_info.from..block_start));
        changes.push(ChangeSpec::insert(block_end, inserted));
        for idx in members {
            let r = sel.ranges()[idx];
            let map_end = |pos: usize| {
                if pos > block_end {
                    new_block_end_with_nl
                } else {
                    pos.saturating_sub(shift)
                }
            };
            next_ranges[idx] = SelectionRange::range(map_end(r.anchor), map_end(r.head));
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

        let below_text = doc.line_text(last + 1);
        let shift = below_text.len() + sep.len();
        let new_block_end_with_nl = below_info.to_with_newline;

        // O(single_line) 2-op swap: insert the single line below before `block_start` and
        // delete its old copy at `block_end..below_info.to` — zero copy of `block_text`!
        let mut inserted = String::with_capacity(below_text.len() + sep.len());
        inserted.push_str(&below_text);
        inserted.push_str(&sep);
        changes.push(ChangeSpec::insert(block_start, inserted));
        changes.push(ChangeSpec::delete(block_end..below_info.to));
        for idx in members {
            let r = sel.ranges()[idx];
            let map_pos = |pos: usize| {
                if pos > block_end {
                    new_block_end_with_nl
                } else {
                    pos + shift
                }
            };
            next_ranges[idx] = SelectionRange::range(map_pos(r.anchor), map_pos(r.head));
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
        let inserted = concat_sep_and_slice(doc, &sep, block_start..block_end);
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
        let inserted = concat_sep_and_slice(doc, &sep, block_start..block_end);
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
    let (ranges, total_lines) = selected_line_ranges(doc, state.selection());
    let tab = *state.facet::<TabSize>();
    if total_lines == 0 || tab == 0 {
        return TransactionSpec::new();
    }
    let indent: Arc<str> = Arc::from(" ".repeat(tab));
    let rope = doc.rope();

    if total_lines > COALESCE_BULK_LINES_THRESHOLD {
        let mut changes = Vec::with_capacity(ranges.len());
        let mut mapper = SelectionEndpointMapper::new(state.selection());
        for (first, last) in ranges {
            let line_count = last - first + 1;
            let span_start = rope.line_to_byte(first);
            let span_end = if last + 1 < doc.len_lines() {
                rope.line_to_byte(last + 1)
            } else {
                doc.len_bytes()
            };
            let extra = line_count.saturating_mul(indent.len());
            let mut out = String::with_capacity((span_end - span_start).saturating_add(extra));
            let mut byte_pos = span_start;
            for rope_line in rope.lines_at(first).take(line_count) {
                mapper.apply_edit(byte_pos, 0, indent.len());
                out.push_str(&indent);
                for chunk in rope_line.chunks() {
                    out.push_str(chunk);
                }
                byte_pos += rope_line.len_bytes();
            }
            changes.push(ChangeSpec::replace(span_start..span_end, out));
        }
        return TransactionSpec::new()
            .changes(changes)
            .selection(mapper.finish())
            .user_event(UserEvent::new_static("input.indent"))
            .scroll_into_view(true);
    }

    let mut changes = Vec::with_capacity(total_lines);
    for (first, last) in ranges {
        let mut byte_pos = rope.line_to_byte(first);
        for rope_line in rope.lines_at(first).take(last - first + 1) {
            changes.push(ChangeSpec::insert(byte_pos, Arc::clone(&indent)));
            byte_pos += rope_line.len_bytes();
        }
    }

    TransactionSpec::new()
        .changes(changes)
        .user_event(UserEvent::new_static("input.indent"))
        .scroll_into_view(true)
}

/// Inspects a line's leading whitespace directly from rope chunks without allocating the full line.
struct LineLeadScan {
    info: LineInfo,
    is_blank: bool,
    indent_bytes: usize,
    comment_remove_len: usize,
}

fn scan_line_lead(doc: &Text, info: LineInfo, token: &str, token_sp: &str) -> LineLeadScan {
    let mut pos = info.from;
    let mut indent_bytes = 0usize;
    let rope = doc.rope();

    while pos < info.to {
        let (chunk, chunk_start, _, _) = rope.chunk_at_byte(pos);
        let rel = pos - chunk_start;
        let avail_end = chunk.len().min(info.to - chunk_start);
        let slice = &chunk[rel..avail_end];
        let mut found_non_ws = false;
        for ch in slice.chars() {
            if ch.is_whitespace() {
                let len = ch.len_utf8();
                indent_bytes += len;
                pos += len;
            } else {
                found_non_ws = true;
                break;
            }
        }
        if found_non_ws {
            break;
        }
    }

    if pos >= info.to {
        return LineLeadScan {
            info,
            is_blank: true,
            indent_bytes,
            comment_remove_len: 0,
        };
    }

    let check_end = pos.saturating_add(token_sp.len()).min(info.to);
    let prefix = doc.slice_str(pos..check_end);
    let comment_remove_len = if prefix.as_ref() == token_sp {
        token_sp.len()
    } else if prefix.starts_with(token) {
        token.len()
    } else {
        0
    };

    LineLeadScan {
        info,
        is_blank: false,
        indent_bytes,
        comment_remove_len,
    }
}

/// Dedents every line touched by the active selection(s) by up to [`TabSize`] leading spaces
/// or one leading tab (`Mod-[` / `Shift-Tab`). Returns `None` if no line can be dedented.
pub fn indent_less_spec(state: &EditorState) -> Option<TransactionSpec> {
    let doc = state.doc();
    let tab = *state.facet::<TabSize>();
    let (ranges, total_lines) = selected_line_ranges(doc, state.selection());
    if total_lines == 0 {
        return None;
    }
    let rope = doc.rope();

    if total_lines > COALESCE_BULK_LINES_THRESHOLD {
        let mut changes = Vec::with_capacity(ranges.len());
        let mut mapper = SelectionEndpointMapper::new(state.selection());
        for (first, last) in ranges {
            let line_count = last - first + 1;
            let any_dedent = rope
                .lines_at(first)
                .take(line_count)
                .any(|rope_line| line_dedent_bytes(rope_line.chunks(), tab) > 0);
            if !any_dedent {
                continue;
            }
            let span_start = rope.line_to_byte(first);
            let span_end = if last + 1 < doc.len_lines() {
                rope.line_to_byte(last + 1)
            } else {
                doc.len_bytes()
            };
            let mut out = String::with_capacity(span_end - span_start);
            let mut byte_pos = span_start;
            for rope_line in rope.lines_at(first).take(line_count) {
                let del = line_dedent_bytes(rope_line.chunks(), tab);
                if del > 0 {
                    mapper.apply_edit(byte_pos, del, 0);
                    push_chunks_skipping(&mut out, rope_line.chunks(), del);
                } else {
                    for chunk in rope_line.chunks() {
                        out.push_str(chunk);
                    }
                }
                byte_pos += rope_line.len_bytes();
            }
            changes.push(ChangeSpec::replace(span_start..span_end, out));
        }
        if changes.is_empty() {
            return None;
        }
        return Some(
            TransactionSpec::new()
                .changes(changes)
                .selection(mapper.finish())
                .user_event(UserEvent::new_static("delete.dedent"))
                .scroll_into_view(true),
        );
    }

    let mut changes = Vec::new();
    for (first, last) in ranges {
        let mut byte_pos = rope.line_to_byte(first);
        for rope_line in rope.lines_at(first).take(last - first + 1) {
            let del = line_dedent_bytes(rope_line.chunks(), tab);
            if del > 0 {
                changes.push(ChangeSpec::delete(byte_pos..byte_pos + del));
            }
            byte_pos += rope_line.len_bytes();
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
    let (ranges, total_lines) = selected_line_ranges(doc, state.selection());
    if total_lines == 0 {
        return TransactionSpec::new();
    }
    let token = state.facet::<CommentTokensFacet>().clone();
    let token_str: &str = token.as_ref();
    let token_sp_str = format!("{token} ");

    if total_lines > COALESCE_BULK_LINES_THRESHOLD {
        let rope = doc.rope();
        let mut has_non_blank = false;
        let mut all_non_blank_commented = true;
        let mut all_blank_commented = true;
        let mut min_non_blank_indent = usize::MAX;
        let mut min_blank_indent = usize::MAX;

        for &(first, last) in &ranges {
            for rope_line in rope.lines_at(first).take(last - first + 1) {
                let raw_len = rope_line.len_bytes();
                let tail_start = raw_len.saturating_sub(3);
                let content_len = trailing_content_len(
                    rope_line.byte_slice(tail_start..raw_len).chunks(),
                    raw_len,
                );
                let scan = scan_rope_line_comment(
                    rope_line.chunks(),
                    content_len,
                    token_str,
                    &token_sp_str,
                );
                if scan.is_blank {
                    if scan.comment_remove_len == 0 {
                        all_blank_commented = false;
                    }
                    min_blank_indent = min_blank_indent.min(scan.indent_bytes);
                } else {
                    has_non_blank = true;
                    if scan.comment_remove_len == 0 {
                        all_non_blank_commented = false;
                    }
                    min_non_blank_indent = min_non_blank_indent.min(scan.indent_bytes);
                }
            }
        }

        let uncomment = if has_non_blank {
            all_non_blank_commented
        } else {
            all_blank_commented
        };
        let min_indent = if has_non_blank {
            min_non_blank_indent
        } else if min_blank_indent == usize::MAX {
            0
        } else {
            min_blank_indent
        };

        let mut changes = Vec::with_capacity(ranges.len());
        let mut mapper = SelectionEndpointMapper::new(state.selection());
        for (first, last) in ranges {
            let line_count = last - first + 1;
            let span_start = rope.line_to_byte(first);
            let span_end = if last + 1 < doc.len_lines() {
                rope.line_to_byte(last + 1)
            } else {
                doc.len_bytes()
            };
            let approx_cap = if uncomment {
                span_end - span_start
            } else {
                (span_end - span_start)
                    .saturating_add(line_count.saturating_mul(token_sp_str.len()))
            };
            let mut out = String::with_capacity(approx_cap);
            let mut byte_pos = span_start;
            for rope_line in rope.lines_at(first).take(line_count) {
                let raw_len = rope_line.len_bytes();
                let tail_start = raw_len.saturating_sub(3);
                let content_len = trailing_content_len(
                    rope_line.byte_slice(tail_start..raw_len).chunks(),
                    raw_len,
                );
                let scan = scan_rope_line_comment(
                    rope_line.chunks(),
                    content_len,
                    token_str,
                    &token_sp_str,
                );
                let is_target = !has_non_blank || !scan.is_blank;
                if !is_target {
                    for chunk in rope_line.chunks() {
                        out.push_str(chunk);
                    }
                } else if uncomment {
                    if scan.comment_remove_len > 0 {
                        mapper.apply_edit(byte_pos + scan.indent_bytes, scan.comment_remove_len, 0);
                        push_chunks_with_delete(
                            &mut out,
                            rope_line.chunks(),
                            scan.indent_bytes,
                            scan.comment_remove_len,
                        );
                    } else {
                        for chunk in rope_line.chunks() {
                            out.push_str(chunk);
                        }
                    }
                } else {
                    let desired_at = min_indent.min(scan.content_len);
                    let actual_at = push_chunks_with_insert(
                        &mut out,
                        rope_line.chunks(),
                        desired_at,
                        &token_sp_str,
                    );
                    mapper.apply_edit(byte_pos + actual_at, 0, token_sp_str.len());
                }
                byte_pos += raw_len;
            }
            changes.push(ChangeSpec::replace(span_start..span_end, out));
        }

        return TransactionSpec::new()
            .changes(changes)
            .selection(mapper.finish())
            .user_event(UserEvent::new_static("input.comment"))
            .scroll_into_view(true);
    }

    let token_sp_arc: Arc<str> = Arc::from(token_sp_str.as_str());

    // Single zero-full-line-allocation scan over selected lines.
    let mut scans = Vec::with_capacity(total_lines);
    for (first, last) in ranges {
        for l in first..=last {
            scans.push(scan_line_lead(
                doc,
                doc.line_info(l),
                token_str,
                &token_sp_str,
            ));
        }
    }

    let has_non_blank = scans.iter().any(|s| !s.is_blank);
    let targets: Vec<&LineLeadScan> = if has_non_blank {
        scans.iter().filter(|s| !s.is_blank).collect()
    } else {
        scans.iter().collect()
    };

    let all_commented = !targets.is_empty() && targets.iter().all(|s| s.comment_remove_len > 0);

    let mut changes = Vec::with_capacity(targets.len());
    if all_commented {
        for s in targets {
            changes.push(ChangeSpec::delete(
                s.info.from + s.indent_bytes..s.info.from + s.indent_bytes + s.comment_remove_len,
            ));
        }
    } else {
        let min_indent = targets.iter().map(|s| s.indent_bytes).min().unwrap_or(0);
        for s in targets {
            let target_pos =
                doc.floor_char_boundary(s.info.from.saturating_add(min_indent).min(s.info.to));
            changes.push(ChangeSpec::insert(target_pos, Arc::clone(&token_sp_arc)));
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

        // Empty-line & CRLF 2-op O(1) swaps match exact byte-for-byte line reordering.
        let empty_mid =
            EditorState::create_with_selection("top\r\n\r\nbot", EditorSelection::cursor(5), ());
        let empty_up = empty_mid
            .update(move_line_up_spec(&empty_mid).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(empty_up.doc().to_string(), "\r\ntop\r\nbot");
        let empty_down = empty_up
            .update(move_line_down_spec(&empty_up).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(empty_down.doc().to_string(), "top\r\n\r\nbot");

        // Multi-line block swap up/down.
        let block = EditorState::create_with_selection(
            "L0\nL1\nL2\nL3",
            EditorSelection::single(3, 8), // selects L1..=L2
            (),
        );
        let b_down = block
            .update(move_line_down_spec(&block).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(b_down.doc().to_string(), "L0\nL3\nL1\nL2");
        let b_up = b_down
            .update(move_line_up_spec(&b_down).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(b_up.doc().to_string(), "L0\nL1\nL2\nL3");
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

    #[test]
    fn coalesced_bulk_indent_dedent_and_comment_match_exact_semantics() {
        // Build a 1,000-line (> COALESCE_BULK_LINES_THRESHOLD) mixed document containing:
        // blank lines, indented lines, tabbed lines, CRLF endings, and multi-byte Unicode
        // whitespace (U+3000) to exercise every branch of the coalesced fast path.
        let mut src = String::new();
        for i in 0..1_000usize {
            match i % 5 {
                0 => src.push_str(&format!("  let x_{i} = {i};\n")),
                1 => src.push_str("\t// already commented\r\n"),
                2 => src.push_str("   \n"),
                3 => src.push_str(&format!("\u{3000}let uni_{i} = {i};\n")),
                _ => src.push_str(&format!("    let z_{i} = {i};\r\n")),
            }
        }
        src.push_str("  tail_without_newline");

        // Reversed multi-cursor selection spanning both a small and large block.
        let line10_mid = Text::from(src.as_str()).line_info(10).from + 4;
        let line900_mid = Text::from(src.as_str()).line_info(900).from + 2;
        let line990_from = Text::from(src.as_str()).line_info(990).from;
        let doc_len = src.len();
        let sel = EditorSelection::create(
            [
                SelectionRange::range(line900_mid, line10_mid), // reversed >512-line block
                SelectionRange::range(line990_from, doc_len),   // second block to EOF
            ],
            0,
        );
        let state = EditorState::create_with_selection(src.as_str(), sel, ());

        // 1. Coalesced indent_more adds 4 spaces to every line in lines 10..=900 and 990..=1000.
        let indented_tx = state.update(indent_more_spec(&state)).unwrap();
        assert_eq!(indented_tx.changes().len_before(), doc_len);
        let indented = indented_tx.into_state();
        let expected_added_lines = (900 - 10 + 1) + (1000 - 990 + 1);
        assert_eq!(
            indented.doc().len_bytes(),
            doc_len + expected_added_lines * 4
        );
        // Line 9 untouched; line 10 indented by 4 spaces; line 901 untouched; line 1000 indented.
        assert_eq!(indented.doc().line_text(9), state.doc().line_text(9));
        assert_eq!(
            indented.doc().line_text(10),
            format!("    {}", state.doc().line_text(10))
        );
        assert_eq!(indented.doc().line_text(901), state.doc().line_text(901));
        assert_eq!(indented.doc().line_text(1000), "      tail_without_newline");
        // Selection mapping matches Assoc::After:
        // - head at line10_mid shifts +4 (only line 10 was inserted before it)
        // - anchor at line900_mid shifts +(900-10+1)*4 = +3564
        // - second range anchor at line990_from shifts +(891+1)*4 (Assoc::After at edit_at!)
        // - second range head at doc_len shifts +expected_added_lines*4
        let r0 = indented.selection().ranges()[0];
        let r1 = indented.selection().ranges()[1];
        assert_eq!(r0.head, line10_mid + 4);
        assert_eq!(r0.anchor, line900_mid + (900 - 10 + 1) * 4);
        assert_eq!(r1.anchor, line990_from + (900 - 10 + 2) * 4);
        assert_eq!(r1.head, doc_len + expected_added_lines * 4);

        // 2. Coalesced indent_less restores the exact original document and selection!
        let dedented = indented
            .update(indent_less_spec(&indented).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(dedented.doc().to_string(), src);
        assert_eq!(
            dedented.selection().ranges()[0],
            SelectionRange::range(line900_mid, line10_mid)
        );
        assert_eq!(
            dedented.selection().ranges()[1],
            SelectionRange::range(line990_from, doc_len)
        );

        // 3. Coalesced toggle_line_comment comments every non-blank selected line (leaving blank
        //    lines untouched) and a second toggle restores the exact original document!
        //    `min_indent` across non-blank selected lines is 1 (the leading `\t` on line 11).
        let commented = dedented
            .update(toggle_line_comment_spec(&dedented))
            .unwrap()
            .into_state();
        assert_eq!(commented.doc().line_text(10), " //  let x_10 = 10;");
        assert_eq!(commented.doc().line_text(11), "\t// // already commented");
        // Line 12 (12 % 5 == 2) is blank ("   "), so it stays untouched!
        assert_eq!(commented.doc().line_text(12), "   ");
        // Line 13 (13 % 5 == 3) starts with 3-byte U+3000; min_indent is 1, floored to byte 0
        // so "// " is inserted cleanly before U+3000 without splitting a UTF-8 char!
        assert!(
            commented
                .doc()
                .line_text(13)
                .starts_with("// \u{3000}let uni_13")
        );
        assert_eq!(commented.doc().line_text(1000), " //  tail_without_newline");

        let uncommented = commented
            .update(toggle_line_comment_spec(&commented))
            .unwrap()
            .into_state();
        assert_eq!(uncommented.doc().to_string(), src);
        assert_eq!(
            uncommented.selection().ranges()[0],
            SelectionRange::range(line900_mid, line10_mid)
        );
        assert_eq!(
            uncommented.selection().ranges()[1],
            SelectionRange::range(line990_from, doc_len)
        );

        // 4. All-blank >512-line selection comments and uncomments cleanly.
        let all_blank = "  \n".repeat(600);
        let blank_state = EditorState::create_with_selection(
            all_blank.as_str(),
            EditorSelection::single(0, all_blank.len()),
            (),
        );
        let blank_commented = blank_state
            .update(toggle_line_comment_spec(&blank_state))
            .unwrap()
            .into_state();
        // Selection ends at line 600's start so `range_line_span` covers lines 0..=599 (`min_indent == 2`).
        assert_eq!(blank_commented.doc().line_text(0), "  // ");
        assert_eq!(blank_commented.doc().line_text(599), "  // ");
        assert_eq!(blank_commented.doc().line_text(600), "");
        let blank_restored = blank_commented
            .update(toggle_line_comment_spec(&blank_commented))
            .unwrap()
            .into_state();
        assert_eq!(blank_restored.doc().to_string(), all_blank);
    }

    #[test]
    fn cut_line_handles_middle_last_crlf_empty_and_multicursor() {
        // Empty document returns None (does not overwrite clipboard).
        let empty = EditorState::create("", ());
        assert!(cut_line_spec(&empty).is_none());

        // Middle line in LF document.
        let state = EditorState::create_with_selection(
            "alpha\nbeta\ngamma",
            EditorSelection::cursor(7), // inside "beta"
            (),
        );
        let (clip, spec) = cut_line_spec(&state).unwrap();
        assert_eq!(clip, "beta\n");
        let next = state.update(spec).unwrap().into_state();
        assert_eq!(next.doc().to_string(), "alpha\ngamma");
        assert_eq!(next.selection().main(), SelectionRange::cursor(6));

        // Last line without trailing newline removes preceding newline too.
        let last =
            EditorState::create_with_selection("alpha\nbeta", EditorSelection::cursor(8), ());
        let (clip, spec) = cut_line_spec(&last).unwrap();
        assert_eq!(clip, "beta\n");
        let next = last.update(spec).unwrap().into_state();
        assert_eq!(next.doc().to_string(), "alpha");
        assert_eq!(next.selection().main(), SelectionRange::cursor(5));

        // Single-line document.
        let single = EditorState::create_with_selection("solo", EditorSelection::cursor(2), ());
        let (clip, spec) = cut_line_spec(&single).unwrap();
        assert_eq!(clip, "solo\n");
        let next = single.update(spec).unwrap().into_state();
        assert_eq!(next.doc().to_string(), "");
        assert_eq!(next.selection().main(), SelectionRange::cursor(0));

        // CRLF last line preserves `\r\n` on clipboard and deletes `\r\n` cleanly.
        let crlf = EditorState::create_with_selection(
            "one\r\ntwo\r\nthree",
            EditorSelection::cursor(12), // inside "three"
            (),
        );
        let (clip, spec) = cut_line_spec(&crlf).unwrap();
        assert_eq!(clip, "three\r\n");
        let next = crlf.update(spec).unwrap().into_state();
        assert_eq!(next.doc().to_string(), "one\r\ntwo");

        // Multi-cursor: two carets on same line + adjacent last line without newline.
        let multi = EditorState::create_with_selection(
            "a\nb\nc\nd",
            EditorSelection::create(
                [
                    SelectionRange::cursor(0), // line 0 ("a")
                    SelectionRange::cursor(1), // also line 0 ("a")
                    SelectionRange::cursor(4), // line 2 ("c")
                    SelectionRange::cursor(6), // line 3 ("d", no trailing newline)
                ],
                0,
            ),
            (),
        );
        let (clip, spec) = cut_line_spec(&multi).unwrap();
        assert_eq!(clip, "a\nc\nd\n");
        let next = multi.update(spec).unwrap().into_state();
        assert_eq!(next.doc().to_string(), "b");
    }
}
