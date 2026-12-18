//! Native OS keyboard & IME integration (`EntityInputHandler` for [`EditorView`]).
//!
//! Converts between GPUI's UTF-16 platform ranges and `damirror-state`'s UTF-8
//! byte offsets using [`Text::byte_to_utf16`](damirror_state::Text::byte_to_utf16) and [`Text::utf16_to_byte`](damirror_state::Text::utf16_to_byte).

use std::ops::Range;

use damirror_state::{EditorSelection, TransactionSpec, UserEvent};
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

impl EntityInputHandler for EditorView {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let byte_range = self.range_from_utf16(&range_utf16);
        *actual_range = Some(self.range_to_utf16(&byte_range));
        Some(self.state.doc().slice_str(byte_range).into_owned())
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
        let replace_range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.state.selection().main().as_range());

        self.marked_range = None;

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

        self.marked_range = if new_text.is_empty() {
            None
        } else {
            Some(marked_start..marked_end)
        };

        let spec = TransactionSpec::new()
            .replace(replace_range, new_text)
            .selection(selection)
            .user_event(UserEvent::input_type())
            .scroll_into_view(true);

        let _ = self.dispatch(spec, cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let byte_range = self.range_from_utf16(&range_utf16);
        let snap = self.layout_snapshot.as_ref()?;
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
        let snap = self.layout_snapshot.as_ref()?;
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
