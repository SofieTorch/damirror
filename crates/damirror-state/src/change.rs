//! Normalized, composable, invertible document changes (`ChangeSet`) and
//! position mapping (`ChangeDesc`, `Assoc`, `MapMode`).

use std::fmt;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use crate::text::Text;

#[inline]
fn empty_arc_str() -> Arc<str> {
    static EMPTY: OnceLock<Arc<str>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::from("")))
}

/// Association bias when mapping a position across a change boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Assoc {
    /// Stick to the content immediately *before* the position (`-1` in CodeMirror).
    Before,
    /// Stick to the content immediately *after* the position (`+1` in CodeMirror).
    After,
}

/// Controls how [`ChangeDesc::map_pos_opt`] treats positions touching or inside deletions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MapMode {
    /// Always return a mapped position.
    Simple,
    /// Return `None` if the position fell strictly inside a deleted range.
    TrackDel,
    /// Return `None` if a deletion touches or covers the character *before* the position.
    TrackBefore,
    /// Return `None` if a deletion touches or covers the character *after* the position.
    TrackAfter,
}

/// Errors produced when constructing or applying a [`ChangeSet`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangeError {
    /// A change range had `from > to`.
    InvertedRange { from: usize, to: usize },
    /// A change range exceeded the document byte length.
    OutOfBounds { to: usize, doc_len: usize },
    /// Two change specs overlapped.
    Overlapping { prev_to: usize, next_from: usize },
    /// A change boundary did not fall on a UTF-8 character boundary.
    NotCharBoundary { offset: usize },
    /// Document length mismatch when applying or composing changes.
    LengthMismatch { expected: usize, actual: usize },
    /// Byte length arithmetic overflowed `usize`.
    LengthOverflow,
}

impl fmt::Display for ChangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvertedRange { from, to } => {
                write!(f, "inverted change range: {from}..{to}")
            }
            Self::OutOfBounds { to, doc_len } => {
                write!(f, "change end {to} exceeds document length {doc_len}")
            }
            Self::Overlapping { prev_to, next_from } => {
                write!(
                    f,
                    "overlapping changes: previous ended at {prev_to}, next started at {next_from}"
                )
            }
            Self::NotCharBoundary { offset } => {
                write!(f, "offset {offset} is not a UTF-8 character boundary")
            }
            Self::LengthMismatch { expected, actual } => {
                write!(
                    f,
                    "document length mismatch: expected {expected}, got {actual}"
                )
            }
            Self::LengthOverflow => {
                write!(f, "document byte length overflowed usize")
            }
        }
    }
}

impl std::error::Error for ChangeError {}

/// User-facing specification for a single text replacement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeSpec {
    pub from: usize,
    pub to: usize,
    pub insert: Arc<str>,
}

impl ChangeSpec {
    /// Replaces `range` with `insert`.
    pub fn replace(range: Range<usize>, insert: impl Into<Arc<str>>) -> Self {
        Self {
            from: range.start,
            to: range.end,
            insert: insert.into(),
        }
    }

    /// Inserts `insert` at `pos` without deleting anything.
    pub fn insert(pos: usize, insert: impl Into<Arc<str>>) -> Self {
        Self {
            from: pos,
            to: pos,
            insert: insert.into(),
        }
    }

    /// Deletes `range`.
    pub fn delete(range: Range<usize>) -> Self {
        Self {
            from: range.start,
            to: range.end,
            insert: empty_arc_str(),
        }
    }
}

/// Canonical operation inside a [`ChangeSet`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangeOp {
    /// Retain `usize` unchanged bytes from the input document.
    Retain(usize),
    /// Delete `delete` bytes from the input document and insert `insert`.
    Replace { delete: usize, insert: Arc<str> },
}

/// Lightweight structural description of a [`ChangeSet`] without inserted strings,
/// used for position mapping (`map_pos`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeDesc {
    len_before: usize,
    len_after: usize,
    /// `(old_len, new_len)` sections; `new_len == None` means unchanged retain.
    sections: Arc<[(usize, Option<usize>)]>,
}

impl ChangeDesc {
    /// Creates an identity `ChangeDesc` for a document of `doc_len` bytes.
    pub fn empty(doc_len: usize) -> Self {
        let sections: Vec<(usize, Option<usize>)> = if doc_len == 0 {
            Vec::new()
        } else {
            vec![(doc_len, None)]
        };
        Self {
            len_before: doc_len,
            len_after: doc_len,
            sections: sections.into(),
        }
    }

    /// Byte length of the document before the change.
    #[inline]
    pub fn len_before(&self) -> usize {
        self.len_before
    }

    /// Byte length of the document after the change.
    #[inline]
    pub fn len_after(&self) -> usize {
        self.len_after
    }

    /// Returns `true` if no bytes were deleted or inserted.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.sections.iter().all(|(_, ins)| ins.is_none())
    }

    /// Maps `pos` from the old document to the new document.
    pub fn map_pos(&self, pos: usize, assoc: Assoc) -> usize {
        self.map_pos_opt(pos, assoc, MapMode::Simple)
            .expect("MapMode::Simple always yields Some")
    }

    /// Maps `pos` with deletion tracking according to `mode`.
    pub fn map_pos_opt(&self, pos: usize, assoc: Assoc, mode: MapMode) -> Option<usize> {
        let pos = pos.min(self.len_before);
        let mut old_pos = 0usize;
        let mut new_pos = 0usize;

        for (idx, &(old_len, ins_opt)) in self.sections.iter().enumerate() {
            match ins_opt {
                None => {
                    // Retain(old_len)
                    let next_old = old_pos + old_len;
                    if pos < next_old {
                        return Some(new_pos + (pos - old_pos));
                    }
                    if pos == next_old && assoc == Assoc::Before {
                        if matches!(mode, MapMode::TrackAfter)
                            && let Some(&(next_del, Some(_))) = self.sections.get(idx + 1)
                            && next_del > 0
                        {
                            return None;
                        }
                        return Some(new_pos + (pos - old_pos));
                    }
                    old_pos = next_old;
                    new_pos += old_len;
                }
                Some(ins_len) => {
                    let next_old = old_pos + old_len;
                    if pos < next_old {
                        // Either strictly inside a deletion (old_pos < pos < next_old)
                        // or at old_pos with Assoc::After (when old_len > 0).
                        if old_len > 0 {
                            match mode {
                                MapMode::Simple => {}
                                MapMode::TrackDel => {
                                    if pos > old_pos {
                                        return None;
                                    }
                                }
                                MapMode::TrackBefore => {
                                    if pos > old_pos {
                                        return None;
                                    }
                                }
                                MapMode::TrackAfter => {
                                    return None;
                                }
                            }
                        }
                        return Some(match assoc {
                            Assoc::Before => new_pos,
                            Assoc::After => new_pos + ins_len,
                        });
                    }
                    if pos == next_old {
                        if old_len == 0 {
                            // Pure insertion right at `pos`.
                            return Some(match assoc {
                                Assoc::Before => new_pos,
                                Assoc::After => new_pos + ins_len,
                            });
                        } else {
                            // At the right boundary of a deletion/replacement.
                            if matches!(mode, MapMode::TrackBefore) {
                                return None;
                            }
                            return Some(new_pos + ins_len);
                        }
                    }
                    old_pos = next_old;
                    new_pos += ins_len;
                }
            }
        }

        Some(new_pos)
    }

    /// Calls `f(from_a, to_a, from_b, to_b)` for each changed span.
    pub fn iter_changed_ranges(&self, mut f: impl FnMut(usize, usize, usize, usize)) {
        let mut old_pos = 0usize;
        let mut new_pos = 0usize;
        for &(old_len, ins_opt) in self.sections.iter() {
            match ins_opt {
                None => {
                    old_pos += old_len;
                    new_pos += old_len;
                }
                Some(ins_len) => {
                    f(old_pos, old_pos + old_len, new_pos, new_pos + ins_len);
                    old_pos += old_len;
                    new_pos += ins_len;
                }
            }
        }
    }

    /// Builds a prefix-indexed lookup table over this `ChangeDesc` so bulk mapping
    /// (such as [`RangeSet::map`](crate::RangeSet::map), multi-cursor selection mapping,
    /// and plugin diagnostic/fold remapping) runs in `O(N + C)` / `O(N log C)` instead
    /// of `O(N * C)`.
    pub fn build_map_table(&self) -> ChangeDescTable {
        let mut rows = Vec::with_capacity(self.sections.len());
        let mut old_pos = 0usize;
        let mut new_pos = 0usize;
        for &(old_len, ins_opt) in self.sections.iter() {
            let next_old = old_pos + old_len;
            rows.push(ChangeSectionRow {
                old_start: old_pos,
                old_end: next_old,
                new_start: new_pos,
                ins_opt,
            });
            old_pos = next_old;
            new_pos += ins_opt.unwrap_or(old_len);
        }
        ChangeDescTable {
            rows,
            len_before: self.len_before,
            len_after: self.len_after,
        }
    }
}

#[derive(Clone, Copy)]
struct ChangeSectionRow {
    old_start: usize,
    old_end: usize,
    new_start: usize,
    ins_opt: Option<usize>,
}

/// Precomputed prefix-offset table for fast `O(1)` amortized / `O(log C)` position mapping
/// across large [`ChangeDesc`]s.
pub struct ChangeDescTable {
    rows: Vec<ChangeSectionRow>,
    len_before: usize,
    len_after: usize,
}

impl ChangeDescTable {
    /// Maps any position in `O(log C)` time via binary search.
    pub fn map_pos(&self, pos: usize, assoc: Assoc) -> usize {
        self.map_pos_from(0, pos, assoc, MapMode::Simple)
            .expect("MapMode::Simple always yields Some")
    }

    /// Maps `pos` starting from monotonic cursor `hint` (`O(1)` amortized for sorted positions).
    /// Safely falls back to binary search from index `0` if `pos` moves backward.
    pub fn map_pos_monotonic(
        &self,
        hint: &mut usize,
        pos: usize,
        assoc: Assoc,
        mode: MapMode,
    ) -> Option<usize> {
        let pos = pos.min(self.len_before);
        let len = self.rows.len();
        if *hint < len && pos < self.rows[*hint].old_start {
            *hint = self.rows[..*hint].partition_point(|r| r.old_end < pos);
        }
        while *hint < len && self.rows[*hint].old_end < pos {
            *hint += 1;
        }
        self.map_from_idx(*hint, pos, assoc, mode)
    }

    /// Maps `pos` using `O(1)` fast path when `pos` falls inside `rows[min_idx]`, or
    /// `O(log C)` binary search otherwise (safe even if `pos < rows[min_idx].old_start`).
    pub fn map_pos_from(
        &self,
        min_idx: usize,
        pos: usize,
        assoc: Assoc,
        mode: MapMode,
    ) -> Option<usize> {
        let pos = pos.min(self.len_before);
        let len = self.rows.len();
        if min_idx < len {
            let row = self.rows[min_idx];
            if pos >= row.old_start && pos <= row.old_end {
                return self.map_from_idx(min_idx, pos, assoc, mode);
            }
            if pos < row.old_start {
                let idx = self.rows[..min_idx].partition_point(|r| r.old_end < pos);
                return self.map_from_idx(idx, pos, assoc, mode);
            }
        }
        let start = min_idx.min(len);
        let rel = self.rows[start..].partition_point(|r| r.old_end < pos);
        self.map_from_idx(start + rel, pos, assoc, mode)
    }

    fn map_from_idx(
        &self,
        start_idx: usize,
        pos: usize,
        assoc: Assoc,
        mode: MapMode,
    ) -> Option<usize> {
        for idx in start_idx..self.rows.len() {
            let row = self.rows[idx];
            match row.ins_opt {
                None => {
                    if pos < row.old_end {
                        return Some(row.new_start + (pos - row.old_start));
                    }
                    if pos == row.old_end && assoc == Assoc::Before {
                        if matches!(mode, MapMode::TrackAfter)
                            && let Some(next) = self.rows.get(idx + 1)
                            && next.ins_opt.is_some()
                            && next.old_end > next.old_start
                        {
                            return None;
                        }
                        return Some(row.new_start + (pos - row.old_start));
                    }
                }
                Some(ins_len) => {
                    let old_len = row.old_end - row.old_start;
                    if pos < row.old_end {
                        if old_len > 0 {
                            match mode {
                                MapMode::Simple => {}
                                MapMode::TrackDel | MapMode::TrackBefore => {
                                    if pos > row.old_start {
                                        return None;
                                    }
                                }
                                MapMode::TrackAfter => return None,
                            }
                        }
                        return Some(match assoc {
                            Assoc::Before => row.new_start,
                            Assoc::After => row.new_start + ins_len,
                        });
                    }
                    if pos == row.old_end {
                        if old_len == 0 {
                            return Some(match assoc {
                                Assoc::Before => row.new_start,
                                Assoc::After => row.new_start + ins_len,
                            });
                        } else {
                            if matches!(mode, MapMode::TrackBefore) {
                                return None;
                            }
                            return Some(row.new_start + ins_len);
                        }
                    }
                }
            }
        }
        Some(self.len_after)
    }
}

/// An immutable, normalized set of edits transforming a document of length
/// `len_before` into a document of length `len_after`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeSet {
    len_before: usize,
    len_after: usize,
    ops: Arc<[ChangeOp]>,
}

impl ChangeSet {
    /// Creates an empty (no-op) change set for a document of `doc_len` bytes.
    pub fn empty(doc_len: usize) -> Self {
        let ops = if doc_len == 0 {
            Vec::new()
        } else {
            vec![ChangeOp::Retain(doc_len)]
        };
        Self {
            len_before: doc_len,
            len_after: doc_len,
            ops: ops.into(),
        }
    }

    /// Builds a normalized [`ChangeSet`] from one or more [`ChangeSpec`]s.
    ///
    /// Specs may be provided in any order; non-overlapping ranges are sorted and
    /// validated against `doc_len`. Multiple insertions at the same position are
    /// preserved in input order.
    pub fn from_specs(
        doc_len: usize,
        specs: impl IntoIterator<Item = ChangeSpec>,
    ) -> Result<Self, ChangeError> {
        let mut specs: Vec<ChangeSpec> = specs.into_iter().collect();
        for s in &specs {
            if s.from > s.to {
                return Err(ChangeError::InvertedRange {
                    from: s.from,
                    to: s.to,
                });
            }
            if s.to > doc_len {
                return Err(ChangeError::OutOfBounds { to: s.to, doc_len });
            }
        }

        // Stable sort by (from, to) preserves order of concurrent insertions at the same pos.
        specs.sort_by_key(|s| (s.from, s.to));

        let mut builder = ChangeBuilder::new();
        let mut cursor = 0usize;

        for spec in specs {
            if spec.from < cursor {
                return Err(ChangeError::Overlapping {
                    prev_to: cursor,
                    next_from: spec.from,
                });
            }
            if spec.from > cursor {
                builder.retain(spec.from - cursor)?;
            }
            builder.replace_arc(spec.to - spec.from, spec.insert)?;
            cursor = spec.to;
        }

        if cursor < doc_len {
            builder.retain(doc_len - cursor)?;
        }

        Ok(builder.finish())
    }

    /// Byte length of the document before this change set.
    #[inline]
    pub fn len_before(&self) -> usize {
        self.len_before
    }

    /// Byte length of the document after this change set.
    #[inline]
    pub fn len_after(&self) -> usize {
        self.len_after
    }

    /// Returns `true` if this change set makes no edits.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.ops.iter().all(|op| matches!(op, ChangeOp::Retain(_)))
    }

    /// Returns the normalized sequence of operations.
    #[inline]
    pub fn ops(&self) -> &[ChangeOp] {
        &self.ops
    }

    /// Extracts a [`ChangeDesc`] for position mapping.
    pub fn desc(&self) -> ChangeDesc {
        let sections: Vec<(usize, Option<usize>)> = self
            .ops
            .iter()
            .map(|op| match op {
                ChangeOp::Retain(n) => (*n, None),
                ChangeOp::Replace { delete, insert } => (*delete, Some(insert.len())),
            })
            .collect();
        ChangeDesc {
            len_before: self.len_before,
            len_after: self.len_after,
            sections: sections.into(),
        }
    }

    /// Zero-allocation position mapping directly over `self.ops`.
    pub fn map_pos(&self, pos: usize, assoc: Assoc) -> usize {
        self.map_pos_opt(pos, assoc, MapMode::Simple)
            .expect("MapMode::Simple always yields Some")
    }

    /// Zero-allocation position mapping with deletion tracking directly over `self.ops`.
    pub fn map_pos_opt(&self, pos: usize, assoc: Assoc, mode: MapMode) -> Option<usize> {
        let pos = pos.min(self.len_before);
        let mut old_pos = 0usize;
        let mut new_pos = 0usize;

        for (idx, op) in self.ops.iter().enumerate() {
            match op {
                ChangeOp::Retain(old_len) => {
                    let next_old = old_pos + *old_len;
                    if pos < next_old {
                        return Some(new_pos + (pos - old_pos));
                    }
                    if pos == next_old && assoc == Assoc::Before {
                        if matches!(mode, MapMode::TrackAfter)
                            && let Some(ChangeOp::Replace { delete, .. }) = self.ops.get(idx + 1)
                            && *delete > 0
                        {
                            return None;
                        }
                        return Some(new_pos + (pos - old_pos));
                    }
                    old_pos = next_old;
                    new_pos += *old_len;
                }
                ChangeOp::Replace { delete, insert } => {
                    let old_len = *delete;
                    let ins_len = insert.len();
                    let next_old = old_pos + old_len;
                    if pos < next_old {
                        if old_len > 0 {
                            match mode {
                                MapMode::Simple => {}
                                MapMode::TrackDel | MapMode::TrackBefore => {
                                    if pos > old_pos {
                                        return None;
                                    }
                                }
                                MapMode::TrackAfter => return None,
                            }
                        }
                        return Some(match assoc {
                            Assoc::Before => new_pos,
                            Assoc::After => new_pos + ins_len,
                        });
                    }
                    if pos == next_old {
                        if old_len == 0 {
                            return Some(match assoc {
                                Assoc::Before => new_pos,
                                Assoc::After => new_pos + ins_len,
                            });
                        } else {
                            if matches!(mode, MapMode::TrackBefore) {
                                return None;
                            }
                            return Some(new_pos + ins_len);
                        }
                    }
                    old_pos = next_old;
                    new_pos += ins_len;
                }
            }
        }

        Some(new_pos)
    }

    /// Calls `f(from_a, to_a, from_b, to_b, inserted)` for each replaced span.
    pub fn iter_changes(&self, mut f: impl FnMut(usize, usize, usize, usize, &str)) {
        let mut old_pos = 0usize;
        let mut new_pos = 0usize;
        for op in self.ops.iter() {
            match op {
                ChangeOp::Retain(n) => {
                    old_pos += *n;
                    new_pos += *n;
                }
                ChangeOp::Replace { delete, insert } => {
                    f(
                        old_pos,
                        old_pos + *delete,
                        new_pos,
                        new_pos + insert.len(),
                        insert,
                    );
                    old_pos += *delete;
                    new_pos += insert.len();
                }
            }
        }
    }

    /// Applies this change set to `doc`, returning a new immutable [`Text`].
    pub fn apply(&self, doc: &Text) -> Result<Text, ChangeError> {
        if doc.len_bytes() != self.len_before {
            return Err(ChangeError::LengthMismatch {
                expected: self.len_before,
                actual: doc.len_bytes(),
            });
        }
        if self.is_empty() {
            return Ok(doc.clone());
        }

        // Validate UTF-8 char boundaries on `doc` before mutating.
        let mut check_pos = 0usize;
        for op in self.ops.iter() {
            match op {
                ChangeOp::Retain(n) => {
                    check_pos += *n;
                }
                ChangeOp::Replace { delete, .. } => {
                    if !doc.is_char_boundary(check_pos) {
                        return Err(ChangeError::NotCharBoundary { offset: check_pos });
                    }
                    if *delete > 0 {
                        check_pos += *delete;
                        if !doc.is_char_boundary(check_pos) {
                            return Err(ChangeError::NotCharBoundary { offset: check_pos });
                        }
                    }
                }
            }
        }

        let mut rope = doc.rope().clone();
        let mut byte_offset = 0usize;

        for op in self.ops.iter() {
            match op {
                ChangeOp::Retain(n) => {
                    byte_offset += *n;
                }
                ChangeOp::Replace { delete, insert } => {
                    if *delete > 0 {
                        let start_char = rope.byte_to_char(byte_offset);
                        let end_char = rope.byte_to_char(byte_offset + *delete);
                        rope.remove(start_char..end_char);
                        if !insert.is_empty() {
                            rope.insert(start_char, insert);
                            byte_offset += insert.len();
                        }
                    } else if !insert.is_empty() {
                        let start_char = rope.byte_to_char(byte_offset);
                        rope.insert(start_char, insert);
                        byte_offset += insert.len();
                    }
                }
            }
        }

        Ok(Text::from_rope(rope))
    }

    /// Produces the inverse [`ChangeSet`] such that `self.invert(old_doc).apply(&self.apply(old_doc)) == old_doc`.
    pub fn invert(&self, old_doc: &Text) -> Result<ChangeSet, ChangeError> {
        if old_doc.len_bytes() != self.len_before {
            return Err(ChangeError::LengthMismatch {
                expected: self.len_before,
                actual: old_doc.len_bytes(),
            });
        }

        let mut builder = ChangeBuilder::new();
        let mut old_pos = 0usize;

        for op in self.ops.iter() {
            match op {
                ChangeOp::Retain(n) => {
                    builder.retain(*n)?;
                    old_pos += *n;
                }
                ChangeOp::Replace { delete, insert } => {
                    if *delete == 0 {
                        if !old_doc.is_char_boundary(old_pos) {
                            return Err(ChangeError::NotCharBoundary { offset: old_pos });
                        }
                        builder.replace_arc(insert.len(), empty_arc_str())?;
                    } else {
                        if !old_doc.is_char_boundary(old_pos) {
                            return Err(ChangeError::NotCharBoundary { offset: old_pos });
                        }
                        if !old_doc.is_char_boundary(old_pos + *delete) {
                            return Err(ChangeError::NotCharBoundary {
                                offset: old_pos + *delete,
                            });
                        }
                        let deleted_text = old_doc.slice_str(old_pos..old_pos + *delete);
                        builder.replace(insert.len(), &deleted_text)?;
                        old_pos += *delete;
                    }
                }
            }
        }

        Ok(builder.finish())
    }

    /// Composes `self` followed by `other` into a single equivalent [`ChangeSet`].
    ///
    /// Requires `self.len_after() == other.len_before()`.
    pub fn compose(&self, other: &ChangeSet) -> Result<ChangeSet, ChangeError> {
        if self.len_after != other.len_before {
            return Err(ChangeError::LengthMismatch {
                expected: self.len_after,
                actual: other.len_before,
            });
        }

        #[derive(Clone)]
        enum CursorA<'a> {
            Retain(usize),
            Replace {
                delete: usize,
                insert: &'a str,
                offset: usize,
            },
        }

        #[derive(Clone)]
        enum CursorB<'a> {
            Retain(usize),
            Replace { delete: usize, insert: &'a str },
        }

        fn next_a<'a>(iter: &mut std::slice::Iter<'a, ChangeOp>) -> Option<CursorA<'a>> {
            iter.next().map(|op| match op {
                ChangeOp::Retain(n) => CursorA::Retain(*n),
                ChangeOp::Replace { delete, insert } => CursorA::Replace {
                    delete: *delete,
                    insert,
                    offset: 0,
                },
            })
        }

        fn next_b<'a>(iter: &mut std::slice::Iter<'a, ChangeOp>) -> Option<CursorB<'a>> {
            iter.next().map(|op| match op {
                ChangeOp::Retain(n) => CursorB::Retain(*n),
                ChangeOp::Replace { delete, insert } => CursorB::Replace {
                    delete: *delete,
                    insert,
                },
            })
        }

        let mut iter_a = self.ops.iter();
        let mut iter_b = other.ops.iter();
        let mut cur_a = next_a(&mut iter_a);
        let mut cur_b = next_b(&mut iter_b);

        let mut builder = ChangeBuilder::new();

        loop {
            // 1. Pure insertion in B consumes 0 bytes from A -> emit immediately.
            if let Some(CursorB::Replace { delete: 0, insert }) = cur_b {
                builder.replace(0, insert)?;
                cur_b = next_b(&mut iter_b);
                continue;
            }

            // 2. Pure deletion in A produces 0 bytes for B -> emit immediately.
            if let Some(CursorA::Replace {
                delete,
                insert,
                offset,
            }) = cur_a
                && offset == insert.len()
            {
                if delete > 0 {
                    builder.replace(delete, "")?;
                }
                cur_a = next_a(&mut iter_a);
                continue;
            }

            match (cur_a.clone(), cur_b.clone()) {
                (None, None) => break,
                (Some(CursorA::Retain(a_rem)), Some(CursorB::Retain(b_rem))) => {
                    let take = a_rem.min(b_rem);
                    builder.retain(take)?;
                    cur_a = if a_rem > take {
                        Some(CursorA::Retain(a_rem - take))
                    } else {
                        next_a(&mut iter_a)
                    };
                    cur_b = if b_rem > take {
                        Some(CursorB::Retain(b_rem - take))
                    } else {
                        next_b(&mut iter_b)
                    };
                }
                (
                    Some(CursorA::Retain(a_rem)),
                    Some(CursorB::Replace {
                        delete: b_del,
                        insert: b_ins,
                    }),
                ) => {
                    let take = a_rem.min(b_del);
                    let emit_ins = if b_del == take { b_ins } else { "" };
                    builder.replace(take, emit_ins)?;
                    cur_a = if a_rem > take {
                        Some(CursorA::Retain(a_rem - take))
                    } else {
                        next_a(&mut iter_a)
                    };
                    cur_b = if b_del > take {
                        Some(CursorB::Replace {
                            delete: b_del - take,
                            insert: b_ins,
                        })
                    } else {
                        next_b(&mut iter_b)
                    };
                }
                (
                    Some(CursorA::Replace {
                        delete: a_del,
                        insert: a_ins,
                        offset: a_off,
                    }),
                    Some(CursorB::Retain(b_rem)),
                ) => {
                    let a_rem = a_ins.len() - a_off;
                    let take = a_rem.min(b_rem);
                    if !a_ins.is_char_boundary(a_off) {
                        return Err(ChangeError::NotCharBoundary { offset: a_off });
                    }
                    if !a_ins.is_char_boundary(a_off + take) {
                        return Err(ChangeError::NotCharBoundary {
                            offset: a_off + take,
                        });
                    }
                    builder.replace(a_del, &a_ins[a_off..a_off + take])?;
                    cur_a = if a_rem > take {
                        Some(CursorA::Replace {
                            delete: 0,
                            insert: a_ins,
                            offset: a_off + take,
                        })
                    } else {
                        next_a(&mut iter_a)
                    };
                    cur_b = if b_rem > take {
                        Some(CursorB::Retain(b_rem - take))
                    } else {
                        next_b(&mut iter_b)
                    };
                }
                (
                    Some(CursorA::Replace {
                        delete: a_del,
                        insert: a_ins,
                        offset: a_off,
                    }),
                    Some(CursorB::Replace {
                        delete: b_del,
                        insert: b_ins,
                    }),
                ) => {
                    let a_rem = a_ins.len() - a_off;
                    let take = a_rem.min(b_del);
                    if !a_ins.is_char_boundary(a_off) {
                        return Err(ChangeError::NotCharBoundary { offset: a_off });
                    }
                    if !a_ins.is_char_boundary(a_off + take) {
                        return Err(ChangeError::NotCharBoundary {
                            offset: a_off + take,
                        });
                    }
                    let emit_ins = if b_del == take { b_ins } else { "" };
                    builder.replace(a_del, emit_ins)?;
                    cur_a = if a_rem > take {
                        Some(CursorA::Replace {
                            delete: 0,
                            insert: a_ins,
                            offset: a_off + take,
                        })
                    } else {
                        next_a(&mut iter_a)
                    };
                    cur_b = if b_del > take {
                        Some(CursorB::Replace {
                            delete: b_del - take,
                            insert: b_ins,
                        })
                    } else {
                        next_b(&mut iter_b)
                    };
                }
                _ => {
                    return Err(ChangeError::LengthMismatch {
                        expected: self.len_after,
                        actual: other.len_before,
                    });
                }
            }
        }

        Ok(builder.finish())
    }
}

enum PendingInsert {
    Empty,
    Shared(Arc<str>),
    Owned(String),
}

impl PendingInsert {
    fn push_str(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        match self {
            Self::Empty => *self = Self::Owned(s.to_owned()),
            Self::Shared(arc) => {
                let mut owned = String::with_capacity(arc.len() + s.len());
                owned.push_str(arc);
                owned.push_str(s);
                *self = Self::Owned(owned);
            }
            Self::Owned(buf) => buf.push_str(s),
        }
    }

    fn into_arc(self) -> Arc<str> {
        match self {
            Self::Empty => empty_arc_str(),
            Self::Shared(arc) => arc,
            Self::Owned(buf) => Arc::from(buf),
        }
    }
}

struct PendingReplace {
    delete: usize,
    insert: PendingInsert,
}

/// Internal builder that maintains canonical normalization invariants with `O(total_bytes)`
/// amortized merging (no `O(K^2)` `Arc<str>` reallocations on adjacent edits).
struct ChangeBuilder {
    len_before: usize,
    len_after: usize,
    ops: Vec<ChangeOp>,
    pending_replace: Option<PendingReplace>,
}

impl ChangeBuilder {
    fn new() -> Self {
        Self {
            len_before: 0,
            len_after: 0,
            ops: Vec::new(),
            pending_replace: None,
        }
    }

    fn flush_replace(&mut self) {
        if let Some(pr) = self.pending_replace.take() {
            self.ops.push(ChangeOp::Replace {
                delete: pr.delete,
                insert: pr.insert.into_arc(),
            });
        }
    }

    fn retain(&mut self, n: usize) -> Result<(), ChangeError> {
        if n == 0 {
            return Ok(());
        }
        self.flush_replace();
        self.len_before = self
            .len_before
            .checked_add(n)
            .ok_or(ChangeError::LengthOverflow)?;
        self.len_after = self
            .len_after
            .checked_add(n)
            .ok_or(ChangeError::LengthOverflow)?;
        if let Some(ChangeOp::Retain(prev)) = self.ops.last_mut() {
            *prev = prev.checked_add(n).ok_or(ChangeError::LengthOverflow)?;
        } else {
            self.ops.push(ChangeOp::Retain(n));
        }
        Ok(())
    }

    fn replace(&mut self, delete: usize, insert: &str) -> Result<(), ChangeError> {
        if delete == 0 && insert.is_empty() {
            return Ok(());
        }
        self.len_before = self
            .len_before
            .checked_add(delete)
            .ok_or(ChangeError::LengthOverflow)?;
        self.len_after = self
            .len_after
            .checked_add(insert.len())
            .ok_or(ChangeError::LengthOverflow)?;
        if let Some(pr) = &mut self.pending_replace {
            pr.delete = pr
                .delete
                .checked_add(delete)
                .ok_or(ChangeError::LengthOverflow)?;
            pr.insert.push_str(insert);
        } else {
            self.pending_replace = Some(PendingReplace {
                delete,
                insert: if insert.is_empty() {
                    PendingInsert::Empty
                } else {
                    PendingInsert::Owned(insert.to_owned())
                },
            });
        }
        Ok(())
    }

    fn replace_arc(&mut self, delete: usize, insert: Arc<str>) -> Result<(), ChangeError> {
        if delete == 0 && insert.is_empty() {
            return Ok(());
        }
        self.len_before = self
            .len_before
            .checked_add(delete)
            .ok_or(ChangeError::LengthOverflow)?;
        self.len_after = self
            .len_after
            .checked_add(insert.len())
            .ok_or(ChangeError::LengthOverflow)?;
        if let Some(pr) = &mut self.pending_replace {
            pr.delete = pr
                .delete
                .checked_add(delete)
                .ok_or(ChangeError::LengthOverflow)?;
            pr.insert.push_str(&insert);
        } else {
            self.pending_replace = Some(PendingReplace {
                delete,
                insert: if insert.is_empty() {
                    PendingInsert::Empty
                } else {
                    PendingInsert::Shared(insert)
                },
            });
        }
        Ok(())
    }

    fn finish(mut self) -> ChangeSet {
        self.flush_replace();
        ChangeSet {
            len_before: self.len_before,
            len_after: self.len_after,
            ops: self.ops.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_and_invert_multiple_edits() {
        let doc = Text::from("hello beautiful world");
        let cs = ChangeSet::from_specs(
            doc.len_bytes(),
            [
                ChangeSpec::replace(16..21, "rust"),
                ChangeSpec::replace(0..5, "hi"),
                ChangeSpec::delete(6..16),
            ],
        )
        .unwrap();

        let next = cs.apply(&doc).unwrap();
        assert_eq!(next.to_string(), "hi rust");

        let inv = cs.invert(&doc).unwrap();
        let restored = inv.apply(&next).unwrap();
        assert_eq!(restored, doc);
    }

    #[test]
    fn compose_matches_sequential_apply() {
        let doc = Text::from("abcdef");
        let c1 = ChangeSet::from_specs(
            doc.len_bytes(),
            [
                ChangeSpec::replace(1..3, "HELLO"), // aHELLOdef
                ChangeSpec::insert(6, "!"),         // aHELLOdef!
            ],
        )
        .unwrap();
        let d1 = c1.apply(&doc).unwrap();
        assert_eq!(d1.to_string(), "aHELLOdef!");

        let c2 = ChangeSet::from_specs(
            d1.len_bytes(),
            [
                ChangeSpec::insert(0, ">>"),    // >>aHELLOdef!
                ChangeSpec::replace(3..7, "i"), // >>aHEi... wait: "aHELLOdef!"[3..7] = "LLOd"
                ChangeSpec::delete(9..10),      // remove "!"
            ],
        )
        .unwrap();
        let d2 = c2.apply(&d1).unwrap();

        let composed = c1.compose(&c2).unwrap();
        let d2_composed = composed.apply(&doc).unwrap();
        assert_eq!(d2_composed, d2);

        // And invert of composed restores doc.
        assert_eq!(
            composed.invert(&doc).unwrap().apply(&d2_composed).unwrap(),
            doc
        );
    }

    #[test]
    fn map_pos_assoc_and_modes() {
        // "abcd" -> replace 1..3 ("bc") with "XYZ" -> "aXYZd"
        let cs = ChangeSet::from_specs(4, [ChangeSpec::replace(1..3, "XYZ")]).unwrap();
        let desc = cs.desc();

        assert_eq!(desc.map_pos(0, Assoc::Before), 0);
        assert_eq!(desc.map_pos(0, Assoc::After), 0);
        assert_eq!(desc.map_pos(1, Assoc::Before), 1);
        assert_eq!(desc.map_pos(1, Assoc::After), 4);
        assert_eq!(desc.map_pos(2, Assoc::Before), 1);
        assert_eq!(desc.map_pos(2, Assoc::After), 4);
        assert_eq!(desc.map_pos(3, Assoc::Before), 4);
        assert_eq!(desc.map_pos(3, Assoc::After), 4);
        assert_eq!(desc.map_pos(4, Assoc::Before), 5);
        assert_eq!(desc.map_pos(4, Assoc::After), 5);

        assert_eq!(desc.map_pos_opt(2, Assoc::Before, MapMode::TrackDel), None);
        assert_eq!(
            desc.map_pos_opt(1, Assoc::Before, MapMode::TrackDel),
            Some(1)
        );
        assert_eq!(desc.map_pos_opt(1, Assoc::After, MapMode::TrackAfter), None);
        assert_eq!(
            desc.map_pos_opt(3, Assoc::Before, MapMode::TrackBefore),
            None
        );
    }

    #[test]
    fn map_pos_pure_insertion() {
        // "ab" -> insert "X" at 1 -> "aXb"
        let cs = ChangeSet::from_specs(2, [ChangeSpec::insert(1, "X")]).unwrap();
        assert_eq!(cs.map_pos(1, Assoc::Before), 1);
        assert_eq!(cs.map_pos(1, Assoc::After), 2);

        // Pure insert at 0 and EOF
        let cs_ends =
            ChangeSet::from_specs(2, [ChangeSpec::insert(0, "["), ChangeSpec::insert(2, "]")])
                .unwrap();
        assert_eq!(cs_ends.map_pos(0, Assoc::Before), 0);
        assert_eq!(cs_ends.map_pos(0, Assoc::After), 1);
        assert_eq!(cs_ends.map_pos(2, Assoc::Before), 3);
        assert_eq!(cs_ends.map_pos(2, Assoc::After), 4);
    }

    #[test]
    fn rejects_overlapping_and_mid_utf8_changes() {
        let err = ChangeSet::from_specs(10, [ChangeSpec::delete(1..5), ChangeSpec::delete(4..7)]);
        assert!(matches!(err, Err(ChangeError::Overlapping { .. })));

        let doc = Text::from("a😀b");
        let cs = ChangeSet::from_specs(doc.len_bytes(), [ChangeSpec::delete(2..4)]).unwrap();
        assert!(matches!(
            cs.apply(&doc),
            Err(ChangeError::NotCharBoundary { .. })
        ));
    }
}
