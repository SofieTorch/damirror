//! Multi-cursor selection model (`SelectionRange`, `EditorSelection`, `Affinity`).

use std::ops::Range;

use smallvec::{SmallVec, smallvec};

use crate::change::{Assoc, ChangeDesc};

/// Visual tie-breaker when a cursor sits on a soft-wrap boundary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Affinity {
    /// Display at the end of the previous visual row.
    Upstream,
    /// Display at the start of the next visual row (default).
    #[default]
    Downstream,
}

/// A single selection range (or collapsed caret when `anchor == head`).
#[derive(Clone, Copy, Debug)]
pub struct SelectionRange {
    pub anchor: usize,
    pub head: usize,
    pub affinity: Affinity,
    /// Content-local horizontal pixel target preserved across consecutive vertical
    /// cursor moves (`Up`/`Down`/`PageUp`/`PageDown`), mirroring CodeMirror 6's
    /// `SelectionRange.goalColumn`. Automatically cleared on horizontal moves,
    /// clicks, and document edits.
    pub goal_x: Option<f32>,
}

impl PartialEq for SelectionRange {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.anchor == other.anchor && self.head == other.head && self.affinity == other.affinity
    }
}

impl Eq for SelectionRange {}

impl std::hash::Hash for SelectionRange {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.anchor.hash(state);
        self.head.hash(state);
        self.affinity.hash(state);
    }
}

impl SelectionRange {
    /// Creates a collapsed caret at `pos` with downstream affinity.
    #[inline]
    pub const fn cursor(pos: usize) -> Self {
        Self {
            anchor: pos,
            head: pos,
            affinity: Affinity::Downstream,
            goal_x: None,
        }
    }

    /// Creates a collapsed caret at `pos` with explicit wrap `affinity`.
    #[inline]
    pub const fn cursor_with_affinity(pos: usize, affinity: Affinity) -> Self {
        Self {
            anchor: pos,
            head: pos,
            affinity,
            goal_x: None,
        }
    }

    /// Creates a selection spanning from `anchor` to `head`.
    #[inline]
    pub const fn range(anchor: usize, head: usize) -> Self {
        Self {
            anchor,
            head,
            affinity: Affinity::Downstream,
            goal_x: None,
        }
    }

    /// Attaches a horizontal pixel goal (`goal_x`) for vertical cursor motion.
    #[inline]
    pub const fn with_goal_x(mut self, goal_x: Option<f32>) -> Self {
        self.goal_x = goal_x;
        self
    }

    /// Attaches an explicit soft-wrap [`Affinity`].
    #[inline]
    pub const fn with_affinity(mut self, affinity: Affinity) -> Self {
        self.affinity = affinity;
        self
    }

    /// Lower byte bound (`anchor.min(head)`).
    #[inline]
    pub const fn from(&self) -> usize {
        if self.anchor <= self.head {
            self.anchor
        } else {
            self.head
        }
    }

    /// Upper byte bound (`anchor.max(head)`).
    #[inline]
    pub const fn to(&self) -> usize {
        if self.anchor >= self.head {
            self.anchor
        } else {
            self.head
        }
    }

    /// Returns `self.from()..self.to()`.
    #[inline]
    pub const fn as_range(&self) -> Range<usize> {
        self.from()..self.to()
    }

    /// Returns `true` when the selection is a collapsed caret (`anchor == head`).
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// Maps this selection through `changes` (clearing `goal_x` since text edited).
    pub fn map(&self, changes: &ChangeDesc) -> Self {
        if self.is_empty() {
            let pos = changes.map_pos(self.head, Assoc::After);
            Self {
                anchor: pos,
                head: pos,
                affinity: self.affinity,
                goal_x: None,
            }
        } else {
            let anchor = changes.map_pos(self.anchor, Assoc::After);
            let head = changes.map_pos(self.head, Assoc::After);
            Self {
                anchor,
                head,
                affinity: self.affinity,
                goal_x: None,
            }
        }
    }

    /// Clamps `anchor` and `head` to `0..=doc_len`.
    pub fn clamp(&self, doc_len: usize) -> Self {
        Self {
            anchor: self.anchor.min(doc_len),
            head: self.head.min(doc_len),
            affinity: self.affinity,
            goal_x: self.goal_x,
        }
    }

    /// Merges two touching or overlapping ranges, preserving direction when possible.
    fn merge(self, other: Self) -> Self {
        let from = self.from().min(other.from());
        let to = self.to().max(other.to());
        if self.head < self.anchor || other.head < other.anchor {
            Self {
                anchor: to,
                head: from,
                affinity: self.affinity,
                goal_x: None,
            }
        } else {
            Self {
                anchor: from,
                head: to,
                affinity: other.affinity,
                goal_x: None,
            }
        }
    }
}

/// An immutable, normalized non-empty set of [`SelectionRange`]s.
///
/// Ranges are guaranteed to be sorted by `from`, non-overlapping, and `main_index`
/// is always a valid index into `ranges`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorSelection {
    ranges: SmallVec<[SelectionRange; 1]>,
    main_index: usize,
}

impl Default for EditorSelection {
    fn default() -> Self {
        Self::cursor(0)
    }
}

impl EditorSelection {
    /// Single collapsed cursor at `pos`.
    #[inline]
    pub fn cursor(pos: usize) -> Self {
        Self {
            ranges: smallvec![SelectionRange::cursor(pos)],
            main_index: 0,
        }
    }

    /// Single selection from `anchor` to `head`.
    #[inline]
    pub fn single(anchor: usize, head: usize) -> Self {
        Self {
            ranges: smallvec![SelectionRange::range(anchor, head)],
            main_index: 0,
        }
    }

    /// Creates a normalized selection from one or more ranges.
    ///
    /// Overlapping or duplicate ranges are merged automatically while keeping
    /// track of `main_index`. Panics if `ranges` is empty.
    pub fn create(ranges: impl IntoIterator<Item = SelectionRange>, main_index: usize) -> Self {
        let mut tagged: Vec<(SelectionRange, bool)> = ranges
            .into_iter()
            .enumerate()
            .map(|(i, r)| (r, i == main_index))
            .collect();
        assert!(
            !tagged.is_empty(),
            "EditorSelection requires at least one range"
        );

        tagged.sort_by_key(|(r, _)| (r.from(), r.to()));

        let mut merged: SmallVec<[SelectionRange; 1]> = SmallVec::with_capacity(tagged.len());
        let mut new_main = 0usize;

        for (range, is_main) in tagged {
            if let Some(last) = merged.last_mut() {
                let overlaps = if last.is_empty() && range.is_empty() {
                    last.from() == range.from()
                } else {
                    range.from() < last.to()
                        || (range.is_empty() && range.from() == last.to())
                        || (last.is_empty() && last.from() == range.from())
                };
                if overlaps {
                    *last = last.merge(range);
                    if is_main {
                        new_main = merged.len() - 1;
                    }
                    continue;
                }
            }
            if is_main {
                new_main = merged.len();
            }
            merged.push(range);
        }

        let main_index = new_main.min(merged.len() - 1);
        Self {
            ranges: merged,
            main_index,
        }
    }

    /// Returns the primary selection range.
    #[inline]
    pub fn main(&self) -> SelectionRange {
        self.ranges[self.main_index]
    }

    /// Returns the index of the primary selection range.
    #[inline]
    pub fn main_index(&self) -> usize {
        self.main_index
    }

    /// Returns all normalized selection ranges.
    #[inline]
    pub fn ranges(&self) -> &[SelectionRange] {
        &self.ranges
    }

    /// Maps all ranges through `changes` and re-normalizes in `O(M + C)` time.
    pub fn map(&self, changes: &ChangeDesc) -> Self {
        if changes.is_empty() {
            return self.clone();
        }
        if self.ranges.len() == 1 {
            return Self {
                ranges: smallvec![self.ranges[0].map(changes)],
                main_index: 0,
            };
        }
        let table = changes.build_map_table();
        let mut hint = 0usize;
        let mapped = self.ranges.iter().map(|r| {
            if r.is_empty() {
                let pos = table
                    .map_pos_monotonic(
                        &mut hint,
                        r.head,
                        Assoc::After,
                        crate::change::MapMode::Simple,
                    )
                    .expect("MapMode::Simple always yields Some");
                SelectionRange {
                    anchor: pos,
                    head: pos,
                    affinity: r.affinity,
                    goal_x: None,
                }
            } else {
                let from = r.from();
                let to = r.to();
                let m_from = table
                    .map_pos_monotonic(
                        &mut hint,
                        from,
                        Assoc::After,
                        crate::change::MapMode::Simple,
                    )
                    .expect("MapMode::Simple always yields Some");
                let m_to = table
                    .map_pos_from(hint, to, Assoc::After, crate::change::MapMode::Simple)
                    .expect("MapMode::Simple always yields Some");
                let (anchor, head) = if r.anchor <= r.head {
                    (m_from, m_to)
                } else {
                    (m_to, m_from)
                };
                SelectionRange {
                    anchor,
                    head,
                    affinity: r.affinity,
                    goal_x: None,
                }
            }
        });
        Self::create(mapped, self.main_index)
    }

    /// Clamps all ranges to `0..=doc_len` and re-normalizes.
    pub fn clamp(&self, doc_len: usize) -> Self {
        if self.ranges.len() == 1 {
            let r = self.ranges[0];
            return Self {
                ranges: smallvec![r.clamp(doc_len)],
                main_index: 0,
            };
        }
        if self
            .ranges
            .iter()
            .all(|r| r.anchor <= doc_len && r.head <= doc_len)
        {
            return self.clone();
        }
        Self::create(
            self.ranges.iter().map(|r| r.clamp(doc_len)),
            self.main_index,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::change::{ChangeSet, ChangeSpec};

    #[test]
    fn normalizes_and_merges_overlapping_ranges() {
        let sel = EditorSelection::create(
            [
                SelectionRange::range(10, 15),
                SelectionRange::range(2, 6),
                SelectionRange::range(4, 8),
            ],
            2, // main was 4..8, merges with 2..6 -> becomes index 0 (2..8)
        );
        assert_eq!(sel.ranges().len(), 2);
        assert_eq!(sel.ranges()[0], SelectionRange::range(2, 8));
        assert_eq!(sel.ranges()[1], SelectionRange::range(10, 15));
        assert_eq!(sel.main_index(), 0);
        assert_eq!(sel.main(), SelectionRange::range(2, 8));
    }

    #[test]
    fn maps_selection_across_edits() {
        let sel =
            EditorSelection::create([SelectionRange::cursor(2), SelectionRange::range(5, 8)], 1);
        let cs = ChangeSet::from_specs(10, [ChangeSpec::insert(2, "XYZ")]).unwrap();
        let mapped = sel.map(&cs.desc());
        assert_eq!(mapped.ranges()[0], SelectionRange::cursor(5));
        assert_eq!(mapped.ranges()[1], SelectionRange::range(8, 11));
        assert_eq!(mapped.main_index(), 1);
    }
}
