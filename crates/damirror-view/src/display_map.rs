//! Document ↔ Display projection (`LineProjection`, `BlockPlan`) and atomic
//! range skipping for `Decoration::Replace`, `Decoration::Widget`, and `AtomicRanges`.

use std::ops::Range;
use std::sync::Arc;

use damirror_state::{Assoc, AtomicRanges, EditorState, LineInfo, RangeSet, Text};

use crate::decoration::{Decoration, MarkStyle, Widget};

// ---------------------------------------------------------------------------
// Line-Level Inline Projection (Hidden Syntax + Inline Widgets)
// ---------------------------------------------------------------------------

/// One contiguous segment of a logical line after projecting inline `Replace`
/// and `Widget` decorations.
#[derive(Clone)]
pub enum LinePiece {
    /// Visible source bytes `[local_doc_range]` mapped 1-to-1 to `[disp_range]`
    /// inside [`LineProjection::display_text`].
    Text {
        local_doc_range: Range<usize>,
        disp_range: Range<usize>,
    },
    /// Hidden source bytes (`Decoration::Replace { widget: None, block: false }`),
    /// taking 0 bytes in `display_text`.
    Hidden {
        local_doc_range: Range<usize>,
        disp_offset: usize,
    },
    /// Inline GPUI widget (`Decoration::Widget { block: false }` when `local_doc_range`
    /// is empty, or `Decoration::Replace { widget: Some(w), block: false }` replacing
    /// `local_doc_range`).
    Widget {
        local_doc_range: Range<usize>,
        disp_offset: usize,
        widget: Arc<dyn Widget>,
        side: i32,
    },
}

/// Inline decoration spec extracted for a single logical line.
#[derive(Clone)]
pub struct InlineDeco {
    pub local_range: Range<usize>,
    pub side: i32,
    pub widget: Option<Arc<dyn Widget>>,
    pub is_replace: bool,
}

/// Maps local document byte offsets (`0..line_text.len()`) ↔ projected display
/// byte offsets (`0..display_text.len()`) and records inline GPUI widgets.
#[derive(Clone)]
pub struct LineProjection {
    pub is_identity: bool,
    pub has_inline_widgets: bool,
    pub doc_len: usize,
    pub display_text: String,
    pub pieces: Vec<LinePiece>,
}

impl LineProjection {
    /// Fast-path identity projection when no inline `Replace` or `Widget` touches the line.
    pub fn identity(doc_len: usize) -> Self {
        Self {
            is_identity: true,
            has_inline_widgets: false,
            doc_len,
            display_text: String::new(),
            pieces: vec![LinePiece::Text {
                local_doc_range: 0..doc_len,
                disp_range: 0..doc_len,
            }],
        }
    }

    /// Builds a `LineProjection` for `line_text` given all inline `Replace`/`Widget`
    /// decorations intersecting `[0, line_text.len()]`.
    pub fn build(line_text: &str, mut inline_decos: Vec<InlineDeco>) -> Self {
        let len = line_text.len();
        if inline_decos.is_empty() {
            return Self::identity(len);
        }

        // Sort stably by (start, side, end).
        inline_decos.sort_by_key(|d| (d.local_range.start, d.side, d.local_range.end));

        let mut pieces = Vec::new();
        let mut display_text = String::with_capacity(len);
        let mut doc_cursor = 0usize;
        let mut has_inline_widgets = false;

        for deco in inline_decos {
            let start = snap_char(line_text, deco.local_range.start.min(len));
            let end = snap_char(line_text, deco.local_range.end.min(len)).max(start);

            // Skip decorations overlapping an already-consumed replacement range.
            if start < doc_cursor {
                continue;
            }

            if start > doc_cursor {
                let disp_start = display_text.len();
                display_text.push_str(&line_text[doc_cursor..start]);
                let disp_end = display_text.len();
                pieces.push(LinePiece::Text {
                    local_doc_range: doc_cursor..start,
                    disp_range: disp_start..disp_end,
                });
                doc_cursor = start;
            }

            let disp_offset = display_text.len();
            if deco.is_replace {
                if let Some(widget) = deco.widget {
                    has_inline_widgets = true;
                    pieces.push(LinePiece::Widget {
                        local_doc_range: start..end,
                        disp_offset,
                        widget,
                        side: deco.side,
                    });
                } else if start < end {
                    pieces.push(LinePiece::Hidden {
                        local_doc_range: start..end,
                        disp_offset,
                    });
                }
                doc_cursor = end;
            } else if let Some(widget) = deco.widget {
                has_inline_widgets = true;
                pieces.push(LinePiece::Widget {
                    local_doc_range: start..start,
                    disp_offset,
                    widget,
                    side: deco.side,
                });
            }
        }

        if doc_cursor < len {
            let disp_start = display_text.len();
            display_text.push_str(&line_text[doc_cursor..len]);
            let disp_end = display_text.len();
            pieces.push(LinePiece::Text {
                local_doc_range: doc_cursor..len,
                disp_range: disp_start..disp_end,
            });
        }

        let is_identity = !has_inline_widgets
            && pieces.len() <= 1
            && pieces
                .first()
                .map(|p| matches!(p, LinePiece::Text { local_doc_range, .. } if local_doc_range.start == 0 && local_doc_range.end == len))
                .unwrap_or(true);

        Self {
            is_identity,
            has_inline_widgets,
            doc_len: len,
            display_text,
            pieces,
        }
    }

    /// Maps a local document byte offset (`0..=self.doc_len`) into `display_text` byte space
    /// in `O(log P)` time.
    pub fn local_doc_to_display(&self, local_doc: usize, assoc: Assoc) -> usize {
        if self.is_identity {
            return local_doc.min(self.doc_len);
        }
        let pos = local_doc.min(self.doc_len);
        // Pieces are ordered monotonically by `local_doc_range.end`; find the first piece
        // whose `local_doc_range.end >= pos`.
        let start_idx = self.pieces.partition_point(|p| match p {
            LinePiece::Text {
                local_doc_range, ..
            }
            | LinePiece::Hidden {
                local_doc_range, ..
            }
            | LinePiece::Widget {
                local_doc_range, ..
            } => local_doc_range.end < pos,
        });
        for piece in &self.pieces[start_idx..] {
            match piece {
                LinePiece::Text {
                    local_doc_range,
                    disp_range,
                } => {
                    if pos < local_doc_range.end
                        || (pos == local_doc_range.end && assoc == Assoc::Before)
                    {
                        return disp_range.start
                            + pos
                                .saturating_sub(local_doc_range.start)
                                .min(disp_range.len());
                    }
                }
                LinePiece::Hidden {
                    local_doc_range,
                    disp_offset,
                }
                | LinePiece::Widget {
                    local_doc_range,
                    disp_offset,
                    ..
                } => {
                    if pos <= local_doc_range.end {
                        return *disp_offset;
                    }
                }
            }
        }
        self.display_text.len()
    }

    /// Maps a `display_text` byte offset back to its local document byte offset in `O(log P)` time.
    pub fn display_to_local_doc(&self, disp: usize) -> usize {
        if self.is_identity {
            return disp.min(self.doc_len);
        }
        let target = disp.min(self.display_text.len());
        let idx = self.pieces.partition_point(|p| match p {
            LinePiece::Text { disp_range, .. } => disp_range.end <= target,
            LinePiece::Hidden { disp_offset, .. } | LinePiece::Widget { disp_offset, .. } => {
                *disp_offset <= target
            }
        });
        for piece in &self.pieces[idx..] {
            if let LinePiece::Text {
                local_doc_range,
                disp_range,
            } = piece
                && target < disp_range.end
            {
                return local_doc_range.start + target.saturating_sub(disp_range.start);
            }
        }
        self.doc_len
    }

    /// Projects a local document range `[from, to)` into `display_text` byte offsets.
    pub fn project_range(&self, local_range: Range<usize>) -> Range<usize> {
        if self.is_identity {
            return local_range;
        }
        let a = self.local_doc_to_display(local_range.start, Assoc::After);
        let b = self.local_doc_to_display(local_range.end, Assoc::Before);
        a.min(b)..a.max(b)
    }

    /// Projects mark spans from local document offsets into `display_text` offsets.
    pub fn project_marks<'a>(
        &self,
        marks: &[(Range<usize>, &'a MarkStyle)],
    ) -> Vec<(Range<usize>, &'a MarkStyle)> {
        if self.is_identity {
            return marks.to_vec();
        }
        marks
            .iter()
            .filter_map(|(r, ms)| {
                let pr = self.project_range(r.clone());
                if pr.start < pr.end {
                    Some((pr, *ms))
                } else {
                    None
                }
            })
            .collect()
    }
}

fn snap_char(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

// ---------------------------------------------------------------------------
// Block-Level Projection (Block Widgets & Multi-Line Block Replacements/Folds)
// ---------------------------------------------------------------------------

/// A multi-line (or single-line) block replacement (`Decoration::Replace { block: true }`).
#[derive(Clone)]
pub struct BlockReplacement {
    pub doc_range: Range<usize>,
    pub start_line: usize,
    pub end_line: usize,
    pub widget: Option<Arc<dyn Widget>>,
}

/// An attached block widget (`Decoration::Widget { block: true }`) rendered above or below a line.
#[derive(Clone)]
pub struct AttachedBlockWidget {
    pub doc_pos: usize,
    pub line_index: usize,
    /// `< 0` renders above `line_index`; `>= 0` renders below `line_index`.
    pub side: i32,
    pub widget: Arc<dyn Widget>,
}

/// Summary of all `block: true` decorations active across a document.
#[derive(Clone, Default)]
pub struct BlockPlan {
    pub replacements: Vec<BlockReplacement>,
    pub attached: Vec<AttachedBlockWidget>,
}

impl BlockPlan {
    /// Collects and normalizes all `block: true` `Replace` and `Widget` decorations.
    pub fn build(doc: &Text, decorations: &[RangeSet<Decoration>]) -> Self {
        Self::build_opt_range(doc, decorations, None)
    }

    /// Collects and normalizes only `block: true` decorations overlapping `byte_range`,
    /// keeping viewport rendering `O(log F + visible_blocks)` even with 50,000+ folds.
    pub fn build_in_range(
        doc: &Text,
        decorations: &[RangeSet<Decoration>],
        byte_range: Range<usize>,
    ) -> Self {
        Self::build_opt_range(doc, decorations, Some(byte_range))
    }

    fn build_opt_range(
        doc: &Text,
        decorations: &[RangeSet<Decoration>],
        byte_range: Option<Range<usize>>,
    ) -> Self {
        let mut raw_replacements: Vec<BlockReplacement> = Vec::new();
        let mut attached: Vec<AttachedBlockWidget> = Vec::new();

        for set in decorations {
            if set.is_empty() {
                continue;
            }
            let has_blocks = set.cached_flag(0, || {
                set.iter().any(|e| {
                    matches!(
                        e.value,
                        Decoration::Replace { block: true, .. }
                            | Decoration::Widget { block: true, .. }
                    )
                })
            });
            if !has_blocks {
                continue;
            }
            let mut push_entry = |entry: &damirror_state::RangeEntry<Decoration>| match &entry.value
            {
                Decoration::Replace {
                    widget,
                    block: true,
                    ..
                } => {
                    let start_line = doc.line_of_byte(entry.from);
                    let end_byte = if entry.to > entry.from {
                        entry.to.saturating_sub(1).max(entry.from)
                    } else {
                        entry.from
                    };
                    let end_line = doc.line_of_byte(end_byte);
                    raw_replacements.push(BlockReplacement {
                        doc_range: entry.from..entry.to,
                        start_line,
                        end_line,
                        widget: widget.clone(),
                    });
                }
                Decoration::Widget {
                    widget,
                    side,
                    block: true,
                } => {
                    let line_index = doc.line_of_byte(entry.from);
                    attached.push(AttachedBlockWidget {
                        doc_pos: entry.from,
                        line_index,
                        side: *side,
                        widget: Arc::clone(widget),
                    });
                }
                _ => {}
            };

            if let Some(ref r) = byte_range {
                for entry in set.iter_between(r.start, r.end) {
                    push_entry(entry);
                }
            } else {
                for entry in set.iter() {
                    push_entry(entry);
                }
            }
        }

        // Sort & deduplicate overlapping block replacements (earlier start wins).
        raw_replacements.sort_by_key(|r| (r.start_line, r.end_line));
        let mut replacements: Vec<BlockReplacement> = Vec::new();
        for rep in raw_replacements {
            if let Some(prev) = replacements.last()
                && rep.start_line <= prev.end_line
            {
                continue;
            }
            replacements.push(rep);
        }

        attached.sort_by_key(|w| (w.line_index, w.side));

        Self {
            replacements,
            attached,
        }
    }

    /// Returns the [`BlockReplacement`] whose `start_line..=end_line` covers `line_index`, if any.
    pub fn replacement_at_line(&self, line_index: usize) -> Option<&BlockReplacement> {
        let idx = self
            .replacements
            .partition_point(|r| r.end_line < line_index);
        self.replacements
            .get(idx)
            .filter(|r| r.start_line <= line_index && line_index <= r.end_line)
    }

    /// Returns `true` if `line_index` is hidden as a continuation line inside a multi-line block replacement.
    pub fn is_hidden_continuation(&self, line_index: usize) -> bool {
        self.replacement_at_line(line_index)
            .map(|r| line_index > r.start_line)
            .unwrap_or(false)
    }

    /// Iterates over attached block widgets rendered **above** `line_index` (`side < 0`).
    pub fn widgets_above(&self, line_index: usize) -> impl Iterator<Item = &AttachedBlockWidget> {
        let start = self.attached.partition_point(|w| w.line_index < line_index);
        self.attached[start..]
            .iter()
            .take_while(move |w| w.line_index == line_index)
            .filter(|w| w.side < 0)
    }

    /// Iterates over attached block widgets rendered **below** `line_index` (`side >= 0`).
    pub fn widgets_below(&self, line_index: usize) -> impl Iterator<Item = &AttachedBlockWidget> {
        let start = self.attached.partition_point(|w| w.line_index < line_index);
        self.attached[start..]
            .iter()
            .take_while(move |w| w.line_index == line_index)
            .filter(|w| w.side >= 0)
    }
}

/// Extracts all inline `Replace` / `Widget` decorations intersecting `line_info`.
pub fn collect_inline_decorations(
    decorations: &[RangeSet<Decoration>],
    line_info: LineInfo,
) -> Vec<InlineDeco> {
    let mut out = Vec::new();
    for set in decorations {
        for entry in set.iter_between(line_info.from, line_info.to) {
            match &entry.value {
                Decoration::Replace {
                    widget,
                    block: false,
                    ..
                } => {
                    let start = entry.from.max(line_info.from) - line_info.from;
                    let end = entry.to.min(line_info.to) - line_info.from;
                    let line_widget = if entry.from >= line_info.from {
                        widget.clone()
                    } else {
                        None
                    };
                    if start < end || line_widget.is_some() {
                        out.push(InlineDeco {
                            local_range: start..end,
                            side: entry.start_side,
                            widget: line_widget,
                            is_replace: true,
                        });
                    }
                }
                Decoration::Widget {
                    widget,
                    side,
                    block: false,
                } if entry.from >= line_info.from && entry.from <= line_info.to => {
                    let pos = entry.from - line_info.from;
                    out.push(InlineDeco {
                        local_range: pos..pos,
                        side: *side,
                        widget: Some(Arc::clone(widget)),
                        is_replace: false,
                    });
                }
                _ => {}
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// AtomicRanges Cursor Skipping
// ---------------------------------------------------------------------------

/// Adjusts a horizontal cursor movement from `prev_pos` to `target_pos` so it skips
/// cleanly across any active [`AtomicRanges`] or non-empty `Decoration::Replace` spans
/// (from both state-level [`DecorationsFacet`](crate::decoration::DecorationsFacet) and
/// any view-scoped `extra_decorations` emitted by [`ViewPlugin`](crate::plugin::ViewPlugin)s).
pub fn skip_atomic_ranges_with(
    state: &EditorState,
    extra_decorations: &[RangeSet<Decoration>],
    _prev_pos: usize,
    target_pos: usize,
    moving_left: bool,
) -> usize {
    let deco_sets = state.facet::<crate::decoration::DecorationsFacet>();
    skip_atomic_ranges_iter(
        state,
        deco_sets.iter().chain(extra_decorations.iter()),
        target_pos,
        moving_left,
    )
}

/// Same as [`skip_atomic_ranges_with`], when `all_decorations` already includes `DecorationsFacet`.
pub(crate) fn skip_atomic_ranges_in_sets(
    state: &EditorState,
    all_decorations: &[RangeSet<Decoration>],
    target_pos: usize,
    moving_left: bool,
) -> usize {
    skip_atomic_ranges_iter(state, all_decorations.iter(), target_pos, moving_left)
}

fn skip_atomic_ranges_iter<'a>(
    state: &EditorState,
    deco_sets: impl Iterator<Item = &'a RangeSet<Decoration>> + Clone,
    mut target_pos: usize,
    moving_left: bool,
) -> usize {
    let atomic_sets = state.facet::<AtomicRanges>();

    // Iterate to handle adjacent or overlapping atomic ranges cleanly.
    // Query strictly at `target_pos..=target_pos` (`O(log D)`) rather than `prev_pos..target_pos`
    // so long jumps across large documents never scan intervening decorations.
    for _ in 0..16 {
        let mut jumped = false;

        for set in atomic_sets.iter() {
            for entry in set.iter_between(target_pos, target_pos) {
                if entry.from < entry.to && is_strictly_inside(target_pos, entry.from, entry.to) {
                    target_pos = if moving_left { entry.from } else { entry.to };
                    jumped = true;
                }
            }
        }

        for set in deco_sets.clone() {
            if set.is_empty() {
                continue;
            }
            let has_replace = set.cached_flag(1, || {
                set.iter()
                    .any(|e| matches!(e.value, Decoration::Replace { .. }))
            });
            if !has_replace {
                continue;
            }
            for entry in set.iter_between(target_pos, target_pos) {
                if matches!(entry.value, Decoration::Replace { .. })
                    && entry.from < entry.to
                    && is_strictly_inside(target_pos, entry.from, entry.to)
                {
                    target_pos = if moving_left { entry.from } else { entry.to };
                    jumped = true;
                }
            }
        }

        if !jumped {
            break;
        }
    }

    target_pos
}

/// Adjusts a horizontal cursor movement from `prev_pos` to `target_pos` so it skips
/// cleanly across any active [`AtomicRanges`] or state-level `Decoration::Replace` spans.
///
/// When moving inside an [`EditorView`](crate::view::EditorView) that may have active
/// [`ViewPlugin`](crate::plugin::ViewPlugin) replacement decorations, prefer
/// [`EditorView::skip_atomic_ranges`](crate::view::EditorView::skip_atomic_ranges) or
/// [`skip_atomic_ranges_with`].
pub fn skip_atomic_ranges(
    state: &EditorState,
    prev_pos: usize,
    target_pos: usize,
    moving_left: bool,
) -> usize {
    skip_atomic_ranges_with(state, &[], prev_pos, target_pos, moving_left)
}

#[inline]
fn is_strictly_inside(target: usize, from: usize, to: usize) -> bool {
    target > from && target < to
}

#[cfg(test)]
mod tests {
    use super::*;
    use damirror_state::RangeEntry;

    #[test]
    fn line_projection_maps_hidden_syntax_bidirectionally() {
        // "= Hello *world*!" (len 16)
        // Hide "= " (0..2), hide "*" (8..9), hide "*" (14..15)
        // Visible display text: "Hello world!" (len 12)
        let proj = LineProjection::build(
            "= Hello *world*!",
            vec![
                InlineDeco {
                    local_range: 0..2,
                    side: 0,
                    widget: None,
                    is_replace: true,
                },
                InlineDeco {
                    local_range: 8..9,
                    side: 0,
                    widget: None,
                    is_replace: true,
                },
                InlineDeco {
                    local_range: 14..15,
                    side: 0,
                    widget: None,
                    is_replace: true,
                },
            ],
        );

        assert!(!proj.is_identity);
        assert_eq!(proj.display_text, "Hello world!");

        // "H" at doc 2 -> disp 0; "w" at doc 9 -> disp 6; "!" at doc 15 -> disp 11
        assert_eq!(proj.local_doc_to_display(2, Assoc::After), 0);
        assert_eq!(proj.local_doc_to_display(9, Assoc::After), 6);
        assert_eq!(proj.local_doc_to_display(15, Assoc::After), 11);

        // Reverse mapping
        assert_eq!(proj.display_to_local_doc(0), 2);
        assert_eq!(proj.display_to_local_doc(6), 9);
        assert_eq!(proj.display_to_local_doc(11), 15);
        assert_eq!(proj.display_to_local_doc(12), 16);
    }

    #[test]
    fn block_plan_identifies_replaced_and_continuation_lines() {
        let doc = Text::from("line 0\n#flashcard(\n  q: \"a\",\n  a: \"b\"\n)\nline 5");
        let rep_from = doc.line_info(1).from;
        let rep_to = doc.line_info(4).to;
        let decs = vec![RangeSet::of([RangeEntry::new(
            rep_from,
            rep_to,
            Decoration::Replace {
                widget: None,
                inclusive: true,
                block: true,
            },
        )])];

        let plan = BlockPlan::build(&doc, &decs);
        assert!(plan.replacement_at_line(0).is_none());
        assert_eq!(plan.replacement_at_line(1).unwrap().end_line, 4);
        assert!(!plan.is_hidden_continuation(1));
        assert!(plan.is_hidden_continuation(2));
        assert!(plan.is_hidden_continuation(3));
        assert!(plan.is_hidden_continuation(4));
        assert!(plan.replacement_at_line(5).is_none());
    }

    #[test]
    fn skip_atomic_ranges_jumps_over_atomic_and_replace_spans() {
        use crate::decoration::DecorationsFacet;
        use damirror_state::facet_of;

        // "ab[___][___]cd"
        // AtomicRanges on 2..7, Replace on 7..12 (adjacent atomic spans), plus overlapping 4..9
        let state = EditorState::create(
            "ab[___][___]cd",
            (
                facet_of::<AtomicRanges>(RangeSet::of([RangeEntry::new(2, 7, ())])),
                facet_of::<DecorationsFacet>(RangeSet::of([RangeEntry::new(
                    7,
                    12,
                    Decoration::replace(None),
                )])),
            ),
        );

        // Moving right from 2 -> raw target 3 lands strictly inside 2..7 -> jumps to 7 (stops before adjacent 7..12)
        assert_eq!(skip_atomic_ranges(&state, 2, 3, false), 7);
        // Next right press from 7 -> raw target 8 lands strictly inside 7..12 -> jumps to 12
        assert_eq!(skip_atomic_ranges(&state, 7, 8, false), 12);
        // Moving left from 12 -> raw target 11 lands strictly inside 7..12 -> jumps to 7
        assert_eq!(skip_atomic_ranges(&state, 12, 11, true), 7);
        // Next left press from 7 -> raw target 6 lands strictly inside 2..7 -> jumps to 2
        assert_eq!(skip_atomic_ranges(&state, 7, 6, true), 2);
        // Normal movement outside atomic ranges stays untouched
        assert_eq!(skip_atomic_ranges(&state, 0, 1, false), 1);
        assert_eq!(skip_atomic_ranges(&state, 1, 2, false), 2);

        // Overlapping atomic spans (2..7 and 5..10) jump across the union in one step.
        let overlap_state = EditorState::create(
            "0123456789ab",
            (
                facet_of::<AtomicRanges>(RangeSet::of([RangeEntry::new(2, 7, ())])),
                facet_of::<DecorationsFacet>(RangeSet::of([RangeEntry::new(
                    5,
                    10,
                    Decoration::replace(None),
                )])),
            ),
        );
        assert_eq!(skip_atomic_ranges(&overlap_state, 2, 3, false), 10);
        assert_eq!(skip_atomic_ranges(&overlap_state, 10, 9, true), 2);

        // ViewPlugin-supplied Decoration::Replace ranges (not in AtomicRanges or DecorationsFacet)
        // must also be skipped via `skip_atomic_ranges_with`.
        let plain_state = EditorState::create("0123456789abcdef", ());
        let plugin_decos = vec![RangeSet::of([RangeEntry::new(
            3,
            8,
            Decoration::replace(None),
        )])];
        assert_eq!(
            skip_atomic_ranges_with(&plain_state, &plugin_decos, 3, 4, false),
            8
        );
        assert_eq!(
            skip_atomic_ranges_with(&plain_state, &plugin_decos, 8, 7, true),
            3
        );
    }
}
