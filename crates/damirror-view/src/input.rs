//! Native OS keyboard & IME integration (`EntityInputHandler` for [`EditorView`]).
//!
//! Converts between GPUI's UTF-16 platform ranges and `damirror-state`'s UTF-8
//! byte offsets using [`Text::byte_to_utf16`](damirror_state::Text::byte_to_utf16) and [`Text::utf16_to_byte`](damirror_state::Text::utf16_to_byte).

use std::ops::Range;

use damirror_state::{ChangeSpec, EditorSelection, SelectionRange, TransactionSpec, UserEvent};
use gpui::{Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window, px};

use crate::view::EditorView;

impl EditorView {
    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        let doc = self.state.doc();
        let start = doc.utf16_to_byte(range_utf16.start);
        let end = doc.utf16_to_byte(range_utf16.end);
        start.min(end)..start.max(end)
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let doc = self.state.doc();
        doc.byte_to_utf16(range.start)..doc.byte_to_utf16(range.end)
    }
}

/// Maximum UTF-16 code units returned by [`EntityInputHandler::text_for_range`] so OS
/// text services / Accessibility queries on multi-million-line documents never copy
/// tens of megabytes on the UI thread.
const MAX_TEXT_FOR_RANGE_UTF16: usize = 8_192;

impl EntityInputHandler for EditorView {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let doc = self.state.doc();
        let total_u16 = doc.len_utf16();
        if range_utf16.start >= range_utf16.end || range_utf16.start >= total_u16 {
            *actual_range = None;
            return None;
        }
        // Reject oversized queries (e.g. macOS AppKit / TSM requesting the entire text of a
        // 2M-line / 268M-char selection) with `None` (`nil` NSAttributedString) instead of
        // returning a truncated slice with `actual_range = None`, which breaks the
        // `NSTextInputClient` contract and can make AppKit stall walking multi-hundred-MB ranges.
        if range_utf16.end.saturating_sub(range_utf16.start) > MAX_TEXT_FOR_RANGE_UTF16 {
            *actual_range = None;
            return None;
        }
        let clamped_end = range_utf16.end.min(total_u16);
        let byte_start = doc.utf16_to_byte(range_utf16.start);
        let byte_end = doc.utf16_to_byte(clamped_end);
        if byte_start >= byte_end {
            *actual_range = None;
            return None;
        }
        let resolved_u16 = doc.byte_to_utf16(byte_start)..doc.byte_to_utf16(byte_end);
        // Guard against GPUI 0.3.0's macOS `attributed_substring_for_proposed_range`
        // writing through a nullable `actualRange` pointer whenever `actual_range` differs
        // from the proposed `range_utf16` (causes `EXC_BAD_ACCESS` during AppleSpell /
        // Inline Predictive Text queries near EOF).
        if resolved_u16 == range_utf16 {
            *actual_range = Some(resolved_u16);
        } else {
            *actual_range = None;
        }
        Some(doc.slice_str(byte_start..byte_end).into_owned())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let main = self.state.selection().main();
        let range = self.range_to_utf16(&main.as_range());
        Some(UTF16Selection {
            range,
            reversed: main.head < main.anchor,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.marked_range.take().is_some() {
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Ignore stray raw control characters or macOS Private Use Area function-key codes
        // (`0xF700..=0xF8FF`, e.g. `NSDownArrowFunctionKey`) if AppKit ever forwards them via
        // `insertText:`, so they can never wipe an active selection or corrupt the buffer.
        if !new_text.is_empty()
            && new_text.chars().all(|c| {
                (c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
                    || ('\u{F700}'..='\u{F8FF}').contains(&c)
            })
        {
            return;
        }

        let had_marked = self.marked_range.take();

        // When typing directly with multiple cursors/selections (no explicit IME/UTF-16 range),
        // insert at every selection range instead of collapsing secondary cursors.
        if range_utf16.is_none()
            && had_marked.is_none()
            && self.state.selection().ranges().len() > 1
        {
            let sel = self.state.selection();
            let ranges = sel.ranges();
            let mut specs = Vec::with_capacity(ranges.len());
            let mut new_ranges = Vec::with_capacity(ranges.len());
            let mut delta: isize = 0;

            for r in ranges {
                let span = r.as_range();
                specs.push(ChangeSpec::replace(span.clone(), new_text));
                let new_pos =
                    ((span.start as isize) + delta + (new_text.len() as isize)).max(0) as usize;
                new_ranges.push(SelectionRange::cursor(new_pos));
                delta += (new_text.len() as isize) - ((span.end - span.start) as isize);
            }

            let spec = TransactionSpec::new()
                .changes(specs)
                .selection(EditorSelection::create(new_ranges, sel.main_index()))
                .user_event(UserEvent::input_type())
                .scroll_into_view(true);

            let _ = self.dispatch(spec, cx);
            return;
        }

        let replace_range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(had_marked)
            .unwrap_or_else(|| self.state.selection().main().as_range());

        let new_cursor = replace_range.start + new_text.len();
        let spec = TransactionSpec::new()
            .replace(replace_range, new_text)
            .cursor(new_cursor)
            .user_event(UserEvent::input_type())
            .scroll_into_view(true);

        let _ = self.dispatch(spec, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let replace_range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.state.selection().main().as_range());

        let marked_start = replace_range.start;
        let marked_end = marked_start + new_text.len();

        let selection = if let Some(sel_u16) = new_selected_range_utf16 {
            let start_in_new = utf16_offset_in_str(new_text, sel_u16.start);
            let end_in_new = utf16_offset_in_str(new_text, sel_u16.end);
            EditorSelection::single(marked_start + start_in_new, marked_start + end_in_new)
        } else {
            EditorSelection::cursor(marked_end)
        };

        let had_change = !replace_range.is_empty() || !new_text.is_empty();
        // Clear existing marked_range before dispatch so dispatch won't double-remap it;
        // only restore it if the transaction actually succeeded and wasn't rejected (e.g. ReadOnly).
        self.marked_range = None;

        let spec = TransactionSpec::new()
            .replace(replace_range, new_text)
            .selection(selection)
            .user_event(UserEvent::input_type())
            .scroll_into_view(true);

        if let Ok(tr) = self.dispatch(spec, cx)
            && !new_text.is_empty()
            && (!had_change || tr.doc_changed())
        {
            let doc = tr.state().doc();
            let len = doc.len_bytes();
            let s = doc.floor_char_boundary(marked_start.min(len));
            let e = doc.floor_char_boundary(marked_end.min(len));
            if s < e {
                self.marked_range = Some(s..e);
            }
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let byte_range = self.range_from_utf16(&range_utf16);
        let snap = self.layout_snapshot()?;
        let doc = self.state.doc();
        let affinity = self.state.selection().main().affinity;
        snap.caret_bounds_for_offset(byte_range.start, affinity, doc, px(2.0))
            .or(Some(bounds))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let snap = self.layout_snapshot()?;
        let (byte_offset, _) = snap.doc_offset_for_point(point, self.state.doc());
        Some(self.state.doc().byte_to_utf16(byte_offset))
    }
}

fn utf16_offset_in_str(s: &str, utf16_target: usize) -> usize {
    let mut u16_count = 0usize;
    for (byte_idx, ch) in s.char_indices() {
        if u16_count >= utf16_target {
            return byte_idx;
        }
        u16_count += ch.len_utf16();
    }
    s.len()
}
