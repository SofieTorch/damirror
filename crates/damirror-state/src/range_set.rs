//! Immutable, mappable sorted range collections (`RangeSet<T>`).
//!
//! Used for decorations, atomic ranges, gutter markers, and syntax spans.

use std::sync::Arc;

use crate::change::{Assoc, ChangeDesc, MapMode};

/// A single entry inside a [`RangeSet`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RangeEntry<T> {
    /// Start UTF-8 byte offset.
    pub from: usize,
    /// End UTF-8 byte offset (`from <= to`).
    pub to: usize,
    /// Ordering bias at `from` (lower sorts earlier; negative sticks before insertions at `from`).
    pub start_side: i32,
    /// Ordering bias at `to` (positive sticks after insertions at `to`).
    pub end_side: i32,
    /// Whether this entry represents a zero-width point (e.g. an inline widget).
    pub point: bool,
    /// Associated payload.
    pub value: T,
}

impl<T> RangeEntry<T> {
    /// Creates a standard non-point range `[from, to)` (exclusive ends).
    pub fn new(from: usize, to: usize, value: T) -> Self {
        assert!(from <= to, "RangeEntry requires from <= to");
        Self {
            from,
            to,
            start_side: 0,
            end_side: 0,
            point: false,
            value,
        }
    }

    /// Creates a zero-width point range at `pos` with ordering `side`.
    pub fn point(pos: usize, side: i32, value: T) -> Self {
        Self {
            from: pos,
            to: pos,
            start_side: side,
            end_side: side,
            point: true,
            value,
        }
    }

    /// Configures start and end ordering/inclusivity sides.
    pub fn with_sides(mut self, start_side: i32, end_side: i32) -> Self {
        self.start_side = start_side;
        self.end_side = end_side;
        self
    }
}

/// An immutable, sorted collection of `(Range, T)` entries with fast viewport
/// queries and position mapping across [`ChangeDesc`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RangeSet<T> {
    entries: Arc<[RangeEntry<T>]>,
    /// Maximum `to - from` across all entries, enabling fast `iter_between` pruning.
    max_span: usize,
}

impl<T> Default for RangeSet<T> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<T> RangeSet<T> {
    /// Creates an empty `RangeSet`.
    pub fn empty() -> Self {
        Self {
            entries: Arc::from([]),
            max_span: 0,
        }
    }

    /// Builds a `RangeSet` from an iterator of entries, sorting them into canonical order.
    pub fn of(entries: impl IntoIterator<Item = RangeEntry<T>>) -> Self {
        let mut vec: Vec<RangeEntry<T>> = entries.into_iter().collect();
        vec.sort_by_key(|e| (e.from, e.start_side, e.to, e.end_side));
        let max_span = vec.iter().map(|e| e.to - e.from).max().unwrap_or(0);
        Self {
            entries: vec.into(),
            max_span,
        }
    }

    /// Number of entries in the set.
    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if the set contains no entries.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterates over all entries in sorted order.
    #[inline]
    pub fn iter(&self) -> std::slice::Iter<'_, RangeEntry<T>> {
        self.entries.iter()
    }

    /// Iterates over all entries overlapping or touching `[from, to]`.
    ///
    /// Uses binary search plus `max_span` pruning for `O(log N + K)` viewport scans.
    pub fn iter_between(&self, from: usize, to: usize) -> impl Iterator<Item = &RangeEntry<T>> {
        let search_start = from.saturating_sub(self.max_span);
        let start_idx = self.entries.partition_point(|e| e.from < search_start);

        self.entries[start_idx..]
            .iter()
            .take_while(move |e| e.from <= to)
            .filter(move |e| e.to >= from)
    }

    /// Maps all ranges in this set through `changes`.
    ///
    /// - Non-point ranges that collapse to empty (`new_from >= new_to`) are dropped.
    /// - Point ranges that fall strictly inside a deletion are dropped.
    pub fn map(&self, changes: &ChangeDesc) -> Self
    where
        T: Clone,
    {
        if self.is_empty() || changes.is_empty() {
            return self.clone();
        }

        let mut mapped = Vec::with_capacity(self.entries.len());
        let mut max_span = 0usize;

        for entry in self.entries.iter() {
            if entry.point {
                let assoc = if entry.start_side < 0 {
                    Assoc::Before
                } else {
                    Assoc::After
                };
                if let Some(pos) = changes.map_pos_opt(entry.from, assoc, MapMode::TrackDel) {
                    mapped.push(RangeEntry {
                        from: pos,
                        to: pos,
                        start_side: entry.start_side,
                        end_side: entry.end_side,
                        point: true,
                        value: entry.value.clone(),
                    });
                }
            } else {
                let start_assoc = if entry.start_side < 0 {
                    Assoc::Before
                } else {
                    Assoc::After
                };
                let end_assoc = if entry.end_side > 0 {
                    Assoc::After
                } else {
                    Assoc::Before
                };
                let new_from = changes.map_pos(entry.from, start_assoc);
                let new_to = changes.map_pos(entry.to, end_assoc);
                if new_from < new_to {
                    max_span = max_span.max(new_to - new_from);
                    mapped.push(RangeEntry {
                        from: new_from,
                        to: new_to,
                        start_side: entry.start_side,
                        end_side: entry.end_side,
                        point: false,
                        value: entry.value.clone(),
                    });
                }
            }
        }

        mapped.sort_by_key(|e| (e.from, e.start_side, e.to, e.end_side));
        Self {
            entries: mapped.into(),
            max_span,
        }
    }

    /// Produces a new `RangeSet` by filtering existing entries and merging `add`.
    pub fn update(
        &self,
        add: impl IntoIterator<Item = RangeEntry<T>>,
        mut keep: impl FnMut(&RangeEntry<T>) -> bool,
    ) -> Self
    where
        T: Clone,
    {
        let mut entries: Vec<RangeEntry<T>> = self
            .entries
            .iter()
            .filter(|e| keep(e))
            .cloned()
            .collect();
        entries.extend(add);
        Self::of(entries)
    }
}

/// Fast incremental builder for constructing a [`RangeSet`] when entries are
/// already pushed in sorted order.
pub struct RangeSetBuilder<T> {
    entries: Vec<RangeEntry<T>>,
    max_span: usize,
}

impl<T> Default for RangeSetBuilder<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> RangeSetBuilder<T> {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            max_span: 0,
        }
    }

    pub fn with_capacity(cap: usize) -> Self {
        Self {
            entries: Vec::with_capacity(cap),
            max_span: 0,
        }
    }

    /// Pushes `entry`. Panics in debug mode if out of canonical sorted order.
    pub fn add(&mut self, entry: RangeEntry<T>) {
        if let Some(prev) = self.entries.last() {
            debug_assert!(
                (prev.from, prev.start_side, prev.to, prev.end_side)
                    <= (entry.from, entry.start_side, entry.to, entry.end_side),
                "RangeSetBuilder::add requires entries in sorted order; use RangeSet::of for unsorted input"
            );
        }
        self.max_span = self.max_span.max(entry.to - entry.from);
        self.entries.push(entry);
    }

    pub fn finish(self) -> RangeSet<T> {
        RangeSet {
            entries: self.entries.into(),
            max_span: self.max_span,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::change::{ChangeSet, ChangeSpec};

    #[test]
    fn iter_between_returns_overlapping_ranges_only() {
        let set = RangeSet::of([
            RangeEntry::new(0, 5, "a"),
            RangeEntry::new(2, 20, "spanning"),
            RangeEntry::new(10, 15, "mid"),
            RangeEntry::new(25, 30, "after"),
        ]);

        let hits: Vec<&str> = set.iter_between(12, 16).map(|e| e.value).collect();
        assert_eq!(hits, vec!["spanning", "mid"]);
    }

    #[test]
    fn maps_ranges_and_drops_deleted_ones() {
        // "hello world" (len 11): "hello" = 0..5, widget at 5, "world" = 6..11
        let set = RangeSet::of([
            RangeEntry::new(0, 5, "hello"),
            RangeEntry::point(5, 1, "widget"),
            RangeEntry::new(6, 11, "world"),
        ]);

        // Delete "hello " (0..6) -> "world" (0..5)
        let cs = ChangeSet::from_specs(11, [ChangeSpec::delete(0..6)]).unwrap();
        let mapped = set.map(&cs.desc());
        let values: Vec<(usize, usize, &str)> = mapped
            .iter()
            .map(|e| (e.from, e.to, e.value))
            .collect();
        // "hello" collapsed, widget at 5 was strictly inside 0..6 so dropped, "world" shifted to 0..5
        assert_eq!(values, vec![(0, 5, "world")]);
    }
}
