//! Immutable, mappable sorted range collections (`RangeSet<T>`).
//!
//! Used for decorations, atomic ranges, gutter markers, and syntax spans.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::change::{Assoc, ChangeDesc, MapMode};

const BLOCK_SIZE: usize = 64;
const SUPERBLOCK_BLOCKS: usize = 64;
const SUPERBLOCK_SIZE: usize = BLOCK_SIZE * SUPERBLOCK_BLOCKS;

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

#[derive(Debug)]
struct RangeSetInner<T> {
    entries: Box<[RangeEntry<T>]>,
    /// Maximum `to` across each contiguous block of `BLOCK_SIZE` entries.
    block_max_to: Box<[usize]>,
    /// Maximum `to` across each contiguous superblock of `SUPERBLOCK_BLOCKS` blocks.
    superblock_max_to: Box<[usize]>,
    /// Bitmask of lazily computed boolean flags cached on this immutable set.
    flags_init: AtomicU32,
    /// Bitmask of cached boolean flag values corresponding to `flags_init`.
    flags_val: AtomicU32,
}

impl<T> RangeSetInner<T> {
    fn from_sorted(entries: Vec<RangeEntry<T>>) -> Self {
        let block_count = entries.len().div_ceil(BLOCK_SIZE);
        let mut block_max_to = Vec::with_capacity(block_count);
        for chunk in entries.chunks(BLOCK_SIZE) {
            let mut m = 0usize;
            for e in chunk {
                if e.to > m {
                    m = e.to;
                }
            }
            block_max_to.push(m);
        }

        let sb_count = block_max_to.len().div_ceil(SUPERBLOCK_BLOCKS);
        let mut superblock_max_to = Vec::with_capacity(sb_count);
        for chunk in block_max_to.chunks(SUPERBLOCK_BLOCKS) {
            let mut m = 0usize;
            for &v in chunk {
                if v > m {
                    m = v;
                }
            }
            superblock_max_to.push(m);
        }

        Self {
            entries: entries.into_boxed_slice(),
            block_max_to: block_max_to.into_boxed_slice(),
            superblock_max_to: superblock_max_to.into_boxed_slice(),
            flags_init: AtomicU32::new(0),
            flags_val: AtomicU32::new(0),
        }
    }
}

/// An immutable, sorted collection of `(Range, T)` entries with fast viewport
/// queries and position mapping across [`ChangeDesc`].
#[derive(Debug)]
pub struct RangeSet<T> {
    inner: Arc<RangeSetInner<T>>,
}

impl<T> Clone for RangeSet<T> {
    #[inline]
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<T: PartialEq> PartialEq for RangeSet<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner) || self.inner.entries == other.inner.entries
    }
}

impl<T: Eq> Eq for RangeSet<T> {}

impl<T> Default for RangeSet<T> {
    fn default() -> Self {
        Self::empty()
    }
}

/// Iterator returned by [`RangeSet::iter_between`], using two-level block-max pruning
/// so a single document-wide span cannot degrade viewport queries to `O(N)`.
pub struct RangeSetBetweenIter<'a, T> {
    entries: &'a [RangeEntry<T>],
    block_max_to: &'a [usize],
    superblock_max_to: &'a [usize],
    idx: usize,
    end_idx: usize,
    from: usize,
}

impl<'a, T> Iterator for RangeSetBetweenIter<'a, T> {
    type Item = &'a RangeEntry<T>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        while self.idx < self.end_idx {
            if self.idx.is_multiple_of(SUPERBLOCK_SIZE)
                && self.superblock_max_to[self.idx / SUPERBLOCK_SIZE] < self.from
            {
                self.idx += SUPERBLOCK_SIZE;
                continue;
            }
            if self.idx.is_multiple_of(BLOCK_SIZE)
                && self.block_max_to[self.idx / BLOCK_SIZE] < self.from
            {
                self.idx += BLOCK_SIZE;
                continue;
            }
            let entry = &self.entries[self.idx];
            self.idx += 1;
            if entry.to >= self.from {
                return Some(entry);
            }
        }
        None
    }
}

impl<T> RangeSet<T> {
    /// Creates an empty `RangeSet`.
    pub fn empty() -> Self {
        Self {
            inner: Arc::new(RangeSetInner::from_sorted(Vec::new())),
        }
    }

    /// Builds a `RangeSet` from an iterator of entries, normalizing `from <= to` and
    /// sorting them into canonical order.
    pub fn of(entries: impl IntoIterator<Item = RangeEntry<T>>) -> Self {
        let mut vec: Vec<RangeEntry<T>> = entries
            .into_iter()
            .map(|mut e| {
                if e.to < e.from {
                    e.to = e.from;
                }
                e
            })
            .collect();
        vec.sort_by_key(|e| (e.from, e.start_side, e.to, e.end_side));
        Self {
            inner: Arc::new(RangeSetInner::from_sorted(vec)),
        }
    }

    /// Number of entries in the set.
    #[inline]
    pub fn len(&self) -> usize {
        self.inner.entries.len()
    }

    /// Returns `true` if the set contains no entries.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.inner.entries.is_empty()
    }

    /// Lazily computes and caches a boolean property (keyed by bit index `0..32`)
    /// directly on this immutable `RangeSet` so repeated frames check it in `O(1)`.
    #[inline]
    pub fn cached_flag(&self, bit: u8, compute: impl FnOnce() -> bool) -> bool {
        if bit >= 32 {
            return compute();
        }
        let mask = 1u32 << bit;
        if (self.inner.flags_init.load(Ordering::Acquire) & mask) != 0 {
            return (self.inner.flags_val.load(Ordering::Relaxed) & mask) != 0;
        }
        let val = compute();
        if val {
            self.inner.flags_val.fetch_or(mask, Ordering::Relaxed);
        }
        self.inner.flags_init.fetch_or(mask, Ordering::Release);
        val
    }

    /// Iterates over all entries in sorted order.
    #[inline]
    pub fn iter(&self) -> std::slice::Iter<'_, RangeEntry<T>> {
        self.inner.entries.iter()
    }

    /// Iterates over all entries overlapping or touching `[from, to]`.
    ///
    /// Uses binary search plus two-level block-max pruning so viewport scans stay
    /// sublinear even when a document-wide span is present.
    pub fn iter_between(&self, from: usize, to: usize) -> RangeSetBetweenIter<'_, T> {
        let entries = &self.inner.entries;
        if from > to {
            return RangeSetBetweenIter {
                entries,
                block_max_to: &self.inner.block_max_to,
                superblock_max_to: &self.inner.superblock_max_to,
                idx: 0,
                end_idx: 0,
                from,
            };
        }
        let end_idx = entries.partition_point(|e| e.from <= to);
        RangeSetBetweenIter {
            entries,
            block_max_to: &self.inner.block_max_to,
            superblock_max_to: &self.inner.superblock_max_to,
            idx: 0,
            end_idx,
            from,
        }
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

        let table = changes.build_map_table();
        let mut from_hint = 0usize;
        let mut mapped: Vec<RangeEntry<T>> = Vec::with_capacity(self.inner.entries.len());
        let mut already_sorted = true;

        for entry in self.inner.entries.iter() {
            let next_entry = if entry.point {
                let assoc = if entry.start_side < 0 {
                    Assoc::Before
                } else {
                    Assoc::After
                };
                table
                    .map_pos_monotonic(&mut from_hint, entry.from, assoc, MapMode::TrackDel)
                    .map(|pos| RangeEntry {
                        from: pos,
                        to: pos,
                        start_side: entry.start_side,
                        end_side: entry.end_side,
                        point: true,
                        value: entry.value.clone(),
                    })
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
                let new_from = table
                    .map_pos_monotonic(&mut from_hint, entry.from, start_assoc, MapMode::Simple)
                    .expect("MapMode::Simple always yields Some");
                let new_to = table
                    .map_pos_from(from_hint, entry.to, end_assoc, MapMode::Simple)
                    .expect("MapMode::Simple always yields Some");
                (new_from < new_to).then(|| RangeEntry {
                    from: new_from,
                    to: new_to,
                    start_side: entry.start_side,
                    end_side: entry.end_side,
                    point: false,
                    value: entry.value.clone(),
                })
            };

            if let Some(ne) = next_entry {
                if already_sorted
                    && let Some(prev) = mapped.last()
                    && (prev.from, prev.start_side, prev.to, prev.end_side)
                        > (ne.from, ne.start_side, ne.to, ne.end_side)
                {
                    already_sorted = false;
                }
                mapped.push(ne);
            }
        }

        if !already_sorted {
            mapped.sort_by_key(|e| (e.from, e.start_side, e.to, e.end_side));
        }
        Self {
            inner: Arc::new(RangeSetInner::from_sorted(mapped)),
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
            .inner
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
    is_sorted: bool,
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
            is_sorted: true,
        }
    }

    pub fn with_capacity(cap: usize) -> Self {
        Self {
            entries: Vec::with_capacity(cap),
            is_sorted: true,
        }
    }

    /// Pushes `entry`, normalizing `from <= to` and preserving canonical sort order safely
    /// even if callers push unsorted entries in release builds.
    pub fn add(&mut self, mut entry: RangeEntry<T>) {
        if entry.to < entry.from {
            entry.to = entry.from;
        }
        if self.is_sorted
            && let Some(prev) = self.entries.last()
            && (prev.from, prev.start_side, prev.to, prev.end_side)
                > (entry.from, entry.start_side, entry.to, entry.end_side)
        {
            self.is_sorted = false;
        }
        self.entries.push(entry);
    }

    pub fn finish(mut self) -> RangeSet<T> {
        if !self.is_sorted {
            self.entries
                .sort_by_key(|e| (e.from, e.start_side, e.to, e.end_side));
        }
        RangeSet {
            inner: Arc::new(RangeSetInner::from_sorted(self.entries)),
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
        let values: Vec<(usize, usize, &str)> =
            mapped.iter().map(|e| (e.from, e.to, e.value)).collect();
        // "hello" collapsed, widget at 5 was strictly inside 0..6 so dropped, "world" shifted to 0..5
        assert_eq!(values, vec![(0, 5, "world")]);
    }
}
