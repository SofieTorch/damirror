//! Sparse, run-coalesced `f64` B-tree [`HeightMap`] for virtualized multi-million-line documents.
//!
//! Unlike a dense `Vec<f32>` + Fenwick tree:
//! - Startup for 5,000,000 unmeasured lines takes `O(1)` time and ~64 bytes of RAM (a single run).
//! - All vertical sums and scroll queries use exact `f64` arithmetic (53-bit mantissa: exact
//!   subpixel precision beyond 10^13 px / hundreds of billions of lines — zero `f32` precision
//!   collapse or Fenwick drift).
//! - Same-line edits are `O(1)`; `Enter`, `Backspace`, 1M-line pastes, single-line measurements,
//!   and 1M-line block folds (`set_range_height`) are all `O(log R)` where `R` is the number of
//!   distinct contiguous height runs.

use std::ops::Range;

use damirror_state::{ChangeSet, Text};
use gpui::{Pixels, px};

const MAX_LEAF_RUNS: usize = 64;
const MAX_INTERNAL_CHILDREN: usize = 32;
const HEIGHT_EPS: f64 = 0.01;

#[derive(Clone, Copy, Debug, PartialEq)]
struct HeightRun {
    count: usize,
    height: f64,
}

impl HeightRun {
    #[inline]
    fn total_height(self) -> f64 {
        (self.count as f64) * self.height
    }
}

#[derive(Clone, Debug)]
enum HeightNode {
    Leaf {
        runs: Vec<HeightRun>,
        total_lines: usize,
        total_height: f64,
    },
    Internal {
        height: u8,
        children: Vec<HeightNode>,
        total_lines: usize,
        total_height: f64,
    },
}

impl HeightNode {
    fn empty() -> Self {
        Self::Leaf {
            runs: Vec::new(),
            total_lines: 0,
            total_height: 0.0,
        }
    }

    fn from_run(run: HeightRun) -> Self {
        if run.count == 0 {
            return Self::empty();
        }
        Self::Leaf {
            total_lines: run.count,
            total_height: run.total_height(),
            runs: vec![run],
        }
    }

    fn from_leaf_runs(runs: Vec<HeightRun>) -> Self {
        let mut total_lines = 0usize;
        let mut total_height = 0.0f64;
        for r in &runs {
            total_lines += r.count;
            total_height += r.total_height();
        }
        Self::Leaf {
            runs,
            total_lines,
            total_height,
        }
    }

    fn from_children(height: u8, children: Vec<HeightNode>) -> Self {
        let mut total_lines = 0usize;
        let mut total_height = 0.0f64;
        for c in &children {
            total_lines += c.total_lines();
            total_height += c.total_height();
        }
        Self::Internal {
            height,
            children,
            total_lines,
            total_height,
        }
    }

    #[inline]
    fn tree_height(&self) -> u8 {
        match self {
            Self::Leaf { .. } => 0,
            Self::Internal { height, .. } => *height,
        }
    }

    #[inline]
    fn total_lines(&self) -> usize {
        match self {
            Self::Leaf { total_lines, .. } | Self::Internal { total_lines, .. } => *total_lines,
        }
    }

    #[inline]
    fn total_height(&self) -> f64 {
        match self {
            Self::Leaf { total_height, .. } | Self::Internal { total_height, .. } => *total_height,
        }
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.total_lines() == 0
    }

    fn recompute_meta(&mut self) {
        match self {
            Self::Leaf {
                runs,
                total_lines,
                total_height,
            } => {
                let mut lines = 0usize;
                let mut h = 0.0f64;
                for r in runs.iter() {
                    lines += r.count;
                    h += r.total_height();
                }
                *total_lines = lines;
                *total_height = h;
            }
            Self::Internal {
                children,
                total_lines,
                total_height,
                ..
            } => {
                let mut lines = 0usize;
                let mut h = 0.0f64;
                for c in children.iter() {
                    lines += c.total_lines();
                    h += c.total_height();
                }
                *total_lines = lines;
                *total_height = h;
            }
        }
    }

    fn line_height(&self, mut index: usize) -> Option<f64> {
        let mut cur = self;
        loop {
            match cur {
                Self::Leaf { runs, .. } => {
                    for r in runs {
                        if index < r.count {
                            return Some(r.height);
                        }
                        index -= r.count;
                    }
                    return None;
                }
                Self::Internal { children, .. } => {
                    let mut found = None;
                    for c in children {
                        let cl = c.total_lines();
                        if index < cl {
                            found = Some(c);
                            break;
                        }
                        index -= cl;
                    }
                    cur = found?;
                }
            }
        }
    }

    /// Returns `true` if every line in `[start, end)` already has height within `HEIGHT_EPS` of `target`.
    fn range_all_eq(&self, start: usize, end: usize, target: f64) -> bool {
        if start >= end {
            return true;
        }
        match self {
            Self::Leaf { runs, .. } => {
                let mut pos = 0usize;
                for r in runs {
                    let r_end = pos + r.count;
                    if r_end > start && pos < end && (r.height - target).abs() >= HEIGHT_EPS {
                        return false;
                    }
                    pos = r_end;
                    if pos >= end {
                        break;
                    }
                }
                true
            }
            Self::Internal { children, .. } => {
                let mut pos = 0usize;
                for c in children {
                    let cl = c.total_lines();
                    let c_end = pos + cl;
                    if c_end > start && pos < end {
                        let sub_s = start.saturating_sub(pos);
                        let sub_e = (end - pos).min(cl);
                        if !c.range_all_eq(sub_s, sub_e, target) {
                            return false;
                        }
                    }
                    pos = c_end;
                    if pos >= end {
                        break;
                    }
                }
                true
            }
        }
    }

    fn y_of_line(&self, mut index: usize) -> f64 {
        let mut acc = 0.0f64;
        let mut cur = self;
        loop {
            if index == 0 {
                return acc;
            }
            if index >= cur.total_lines() {
                return acc + cur.total_height();
            }
            match cur {
                Self::Leaf { runs, .. } => {
                    for r in runs {
                        if index <= r.count {
                            return acc + (index as f64) * r.height;
                        }
                        acc += r.total_height();
                        index -= r.count;
                    }
                    return acc;
                }
                Self::Internal { children, .. } => {
                    let mut next = None;
                    for c in children {
                        let cl = c.total_lines();
                        if index < cl {
                            next = Some(c);
                            break;
                        }
                        acc += c.total_height();
                        index -= cl;
                    }
                    match next {
                        Some(c) => cur = c,
                        None => return acc,
                    }
                }
            }
        }
    }

    /// Finds `(line_index, line_top_y)` for target `y` (`>= 0.0`), matching Fenwick tree semantics:
    /// returns the greatest `line_index < total_lines` with `y_of_line(line_index) <= y`
    /// (skipping zero-height folded continuation lines whose top Y also equals `y`).
    fn line_at_y(&self, target: f64) -> (usize, f64) {
        let total = self.total_lines();
        if total == 0 || target <= 0.0 {
            return (0, 0.0);
        }
        let mut cur = self;
        let mut line_acc = 0usize;
        let mut y_acc = 0.0f64;

        loop {
            match cur {
                Self::Leaf { runs, .. } => {
                    for r in runs {
                        let rh = r.total_height();
                        if y_acc + rh <= target {
                            y_acc += rh;
                            line_acc += r.count;
                        } else if r.height > 0.0 {
                            let rem = (target - y_acc).max(0.0);
                            let k = ((rem / r.height).floor() as usize).min(r.count - 1);
                            return (line_acc + k, y_acc + (k as f64) * r.height);
                        } else {
                            // Zero-height run with `y_acc > target` shouldn't happen since `y_acc <= target`,
                            // but return current position defensively.
                            return (line_acc.min(total - 1), y_acc);
                        }
                    }
                    let last = total - 1;
                    return (last, self.y_of_line(last));
                }
                Self::Internal { children, .. } => {
                    let mut next = None;
                    for c in children {
                        let ch = c.total_height();
                        if y_acc + ch <= target {
                            y_acc += ch;
                            line_acc += c.total_lines();
                        } else {
                            next = Some(c);
                            break;
                        }
                    }
                    match next {
                        Some(c) => cur = c,
                        None => {
                            let last = total - 1;
                            return (last, self.y_of_line(last));
                        }
                    }
                }
            }
        }
    }

    /// In-place single-line height update returning `Some(split_right_sibling)` if this node split.
    fn set_single_in_place(&mut self, index: usize, height: f64) -> Option<HeightNode> {
        match self {
            Self::Leaf { runs, .. } => {
                let mut pos = 0usize;
                for i in 0..runs.len() {
                    let r = runs[i];
                    if index < pos + r.count {
                        let before = index - pos;
                        let after = r.count - before - 1;

                        let mut replacement = [HeightRun { count: 0, height }; 3];
                        let mut rep_len = 0usize;
                        if before > 0 {
                            replacement[rep_len] = HeightRun {
                                count: before,
                                height: r.height,
                            };
                            rep_len += 1;
                        }
                        replacement[rep_len] = HeightRun { count: 1, height };
                        rep_len += 1;
                        if after > 0 {
                            replacement[rep_len] = HeightRun {
                                count: after,
                                height: r.height,
                            };
                            rep_len += 1;
                        }

                        runs.splice(i..=i, replacement[..rep_len].iter().copied());
                        coalesce_around(runs, i, i + rep_len);
                        break;
                    }
                    pos += r.count;
                }

                if runs.len() > MAX_LEAF_RUNS {
                    let mid = runs.len() / 2;
                    let right_runs = runs.split_off(mid);
                    self.recompute_meta();
                    Some(HeightNode::from_leaf_runs(right_runs))
                } else {
                    self.recompute_meta();
                    None
                }
            }
            Self::Internal {
                height: node_h,
                children,
                ..
            } => {
                let mut pos = 0usize;
                let mut child_idx = children.len().saturating_sub(1);
                for (i, c) in children.iter().enumerate() {
                    let cl = c.total_lines();
                    if index < pos + cl {
                        child_idx = i;
                        break;
                    }
                    pos += cl;
                }
                let split = children[child_idx].set_single_in_place(index - pos, height);
                if let Some(right_child) = split {
                    children.insert(child_idx + 1, right_child);
                }

                if children.len() > MAX_INTERNAL_CHILDREN {
                    let mid = children.len() / 2;
                    let right_children = children.split_off(mid);
                    let h = *node_h;
                    self.recompute_meta();
                    Some(HeightNode::from_children(h, right_children))
                } else {
                    self.recompute_meta();
                    None
                }
            }
        }
    }
}

fn coalesce_around(runs: &mut Vec<HeightRun>, start: usize, end: usize) {
    let lo = start.saturating_sub(1);
    let mut hi = (end + 1).min(runs.len());
    let mut i = lo;
    while i + 1 < hi && i + 1 < runs.len() {
        if (runs[i].height - runs[i + 1].height).abs() < 1e-4 {
            runs[i].count += runs[i + 1].count;
            runs.remove(i + 1);
            hi -= 1;
        } else {
            i += 1;
        }
    }
}

fn push_coalesced(runs: &mut Vec<HeightRun>, run: HeightRun) {
    if run.count == 0 {
        return;
    }
    if let Some(last) = runs.last_mut()
        && (last.height - run.height).abs() < 1e-4
    {
        last.count += run.count;
    } else {
        runs.push(run);
    }
}

fn split_at(node: HeightNode, line_idx: usize) -> (HeightNode, HeightNode) {
    let total = node.total_lines();
    if line_idx == 0 {
        return (HeightNode::empty(), node);
    }
    if line_idx >= total {
        return (node, HeightNode::empty());
    }

    match node {
        HeightNode::Leaf { runs, .. } => {
            let mut left_runs = Vec::new();
            let mut right_runs = Vec::new();
            let mut pos = 0usize;
            for r in runs {
                if pos + r.count <= line_idx {
                    push_coalesced(&mut left_runs, r);
                } else if pos >= line_idx {
                    push_coalesced(&mut right_runs, r);
                } else {
                    let take_left = line_idx - pos;
                    let take_right = r.count - take_left;
                    push_coalesced(
                        &mut left_runs,
                        HeightRun {
                            count: take_left,
                            height: r.height,
                        },
                    );
                    push_coalesced(
                        &mut right_runs,
                        HeightRun {
                            count: take_right,
                            height: r.height,
                        },
                    );
                }
                pos += r.count;
            }
            (
                HeightNode::from_leaf_runs(left_runs),
                HeightNode::from_leaf_runs(right_runs),
            )
        }
        HeightNode::Internal { children, .. } => {
            let mut pos = 0usize;
            let mut left_acc = HeightNode::empty();
            let mut right_acc = HeightNode::empty();
            let mut split_done = false;
            for child in children {
                let cl = child.total_lines();
                if !split_done && pos + cl <= line_idx {
                    left_acc = concat(left_acc, child);
                    pos += cl;
                } else if !split_done && pos < line_idx {
                    let (cl_node, cr_node) = split_at(child, line_idx - pos);
                    left_acc = concat(left_acc, cl_node);
                    right_acc = concat(right_acc, cr_node);
                    split_done = true;
                } else {
                    split_done = true;
                    right_acc = concat(right_acc, child);
                }
            }
            (left_acc, right_acc)
        }
    }
}

fn concat(a: HeightNode, b: HeightNode) -> HeightNode {
    if a.is_empty() {
        return b;
    }
    if b.is_empty() {
        return a;
    }
    let ha = a.tree_height();
    let hb = b.tree_height();

    if ha == hb {
        match (a, b) {
            (HeightNode::Leaf { mut runs, .. }, HeightNode::Leaf { runs: b_runs, .. }) => {
                for r in b_runs {
                    push_coalesced(&mut runs, r);
                }
                if runs.len() <= MAX_LEAF_RUNS {
                    HeightNode::from_leaf_runs(runs)
                } else {
                    let mid = runs.len() / 2;
                    let right_runs = runs.split_off(mid);
                    HeightNode::from_children(
                        1,
                        vec![
                            HeightNode::from_leaf_runs(runs),
                            HeightNode::from_leaf_runs(right_runs),
                        ],
                    )
                }
            }
            (
                HeightNode::Internal {
                    height,
                    mut children,
                    ..
                },
                HeightNode::Internal {
                    children: b_children,
                    ..
                },
            ) => {
                children.extend(b_children);
                if children.len() <= MAX_INTERNAL_CHILDREN {
                    HeightNode::from_children(height, children)
                } else {
                    let mid = children.len() / 2;
                    let right_children = children.split_off(mid);
                    HeightNode::from_children(
                        height + 1,
                        vec![
                            HeightNode::from_children(height, children),
                            HeightNode::from_children(height, right_children),
                        ],
                    )
                }
            }
            _ => unreachable!("same tree_height guarantees matching HeightNode variants"),
        }
    } else if ha > hb {
        let mut a = a;
        if let Some(split_right) = append_right(&mut a, b) {
            let new_h = a.tree_height() + 1;
            HeightNode::from_children(new_h, vec![a, split_right])
        } else {
            a
        }
    } else {
        let mut b = b;
        if let Some(split_left) = prepend_left(&mut b, a) {
            let new_h = b.tree_height() + 1;
            HeightNode::from_children(new_h, vec![split_left, b])
        } else {
            b
        }
    }
}

/// Inserts `other` (with `other.tree_height() < target.tree_height()`) onto the right edge of `target`.
fn append_right(target: &mut HeightNode, other: HeightNode) -> Option<HeightNode> {
    let target_h = target.tree_height();
    let other_h = other.tree_height();
    let HeightNode::Internal { children, .. } = target else {
        unreachable!("target height > other height implies Internal");
    };

    if target_h == other_h + 1 {
        // Try coalescing with last child if both are Leaves and fit.
        if other_h == 0
            && let (
                Some(HeightNode::Leaf {
                    runs: last_runs, ..
                }),
                HeightNode::Leaf { runs: b_runs, .. },
            ) = (children.last_mut(), &other)
            && last_runs.len() + b_runs.len() <= MAX_LEAF_RUNS
        {
            for &r in b_runs {
                push_coalesced(last_runs, r);
            }
            children.last_mut().unwrap().recompute_meta();
            target.recompute_meta();
            return None;
        }
        children.push(other);
    } else if let Some(split_right) = append_right(children.last_mut().unwrap(), other) {
        children.push(split_right);
    }

    if children.len() > MAX_INTERNAL_CHILDREN {
        let mid = children.len() / 2;
        let right_children = children.split_off(mid);
        target.recompute_meta();
        Some(HeightNode::from_children(target_h, right_children))
    } else {
        target.recompute_meta();
        None
    }
}

/// Inserts `other` (with `other.tree_height() < target.tree_height()`) onto the left edge of `target`.
fn prepend_left(target: &mut HeightNode, other: HeightNode) -> Option<HeightNode> {
    let target_h = target.tree_height();
    let other_h = other.tree_height();
    let HeightNode::Internal { children, .. } = target else {
        unreachable!("target height > other height implies Internal");
    };

    if target_h == other_h + 1 {
        if other_h == 0
            && let (
                HeightNode::Leaf {
                    runs: other_runs, ..
                },
                Some(HeightNode::Leaf {
                    runs: first_runs, ..
                }),
            ) = (&other, children.first_mut())
            && other_runs.len() + first_runs.len() <= MAX_LEAF_RUNS
        {
            let mut merged = other_runs.clone();
            for &r in first_runs.iter() {
                push_coalesced(&mut merged, r);
            }
            *first_runs = merged;
            children.first_mut().unwrap().recompute_meta();
            target.recompute_meta();
            return None;
        }
        children.insert(0, other);
    } else if let Some(split_left) = prepend_left(children.first_mut().unwrap(), other) {
        children.insert(0, split_left);
    }

    if children.len() > MAX_INTERNAL_CHILDREN {
        let mid = children.len() / 2;
        let right_children = children.split_off(mid);
        // Move `children` (left half) out and keep `right_children` in `target` so the
        // returned sibling is always the left half.
        let left_children = std::mem::replace(children, right_children);
        target.recompute_meta();
        Some(HeightNode::from_children(target_h, left_children))
    } else {
        target.recompute_meta();
        None
    }
}

/// Tracks estimated and exact measured vertical heights for every logical line in
/// `O(log R)` query, update, fold, and splice time with `f64` precision.
///
/// Continuation lines hidden inside a multi-line `Decoration::Replace { block: true }`
/// store height `0.0` (coalesced into a single zero-height run regardless of fold size)
/// so `HeightMap` remains 1-to-1 with logical lines while preserving exact `y_of_line`
/// and `total_height`.
#[derive(Clone, Debug)]
pub struct HeightMap {
    root: HeightNode,
    default_height: f64,
}

impl HeightMap {
    /// Initializes a `HeightMap` for `line_count` lines in `O(1)` time and space.
    pub fn new(line_count: usize, default_height: Pixels) -> Self {
        let count = line_count.max(1);
        let h = sanitize_default_height(f64::from(f32::from(default_height)));
        Self {
            root: HeightNode::from_run(HeightRun { count, height: h }),
            default_height: h,
        }
    }

    /// Resets the height map for a new line count or default line height in `O(1)` time.
    pub fn reset(&mut self, line_count: usize, default_height: Pixels) {
        let count = line_count.max(1);
        let h = sanitize_default_height(f64::from(f32::from(default_height)));
        self.default_height = h;
        self.root = HeightNode::from_run(HeightRun { count, height: h });
    }

    /// Incrementally updates `HeightMap` in response to a document `ChangeSet` in `O(K log R)`
    /// time, preserving exact measured heights of all untouched lines above and below each edit.
    pub fn apply_changes(
        &mut self,
        old_doc: &Text,
        new_doc: &Text,
        changes: &ChangeSet,
        default_height: Pixels,
    ) {
        let h = sanitize_default_height(f64::from(f32::from(default_height)));
        self.default_height = h;
        let new_count = new_doc.len_lines().max(1);

        if self.len() != old_doc.len_lines().max(1) {
            self.reset(new_count, default_height);
            return;
        }
        if changes.is_empty() {
            return;
        }

        let mut line_splices: Vec<(usize, usize, usize)> = Vec::new();
        changes.iter_changes(|from_a, to_a, from_b, to_b, _| {
            let old_start = old_doc.line_of_byte(from_a);
            let old_end = old_doc.line_of_byte(to_a);
            let new_start = new_doc.line_of_byte(from_b);
            let new_end = new_doc.line_of_byte(to_b);
            let new_line_span = new_end - new_start + 1;

            if let Some(last) = line_splices.last_mut()
                && old_start <= last.1
            {
                last.1 = old_end;
                last.2 = last.2 + new_line_span - 1;
            } else {
                line_splices.push((old_start, old_end, new_line_span));
            }
        });

        let mut line_count_changed = self.len() != new_count;
        for &(old_start, old_end, new_span) in &line_splices {
            let old_span = old_end - old_start + 1;
            if old_span != new_span {
                line_count_changed = true;
                break;
            }
        }
        // Fast path for same-line edits (99% of typing): no line indices shifted.
        if !line_count_changed {
            return;
        }

        for (old_start, old_end, new_span) in line_splices.into_iter().rev() {
            let old_span = old_end - old_start + 1;
            if old_span == 1 && new_span == 1 {
                continue;
            }
            if old_span == 1 && new_span > 1 {
                let insert_at = (old_start + 1).min(self.len());
                self.splice_lines(insert_at..insert_at, new_span - 1, h);
            } else {
                let end_excl = (old_end + 1).min(self.len());
                self.splice_lines(old_start.min(end_excl)..end_excl, new_span, h);
            }
        }

        let cur = self.len();
        if cur < new_count {
            self.splice_lines(cur..cur, new_count - cur, h);
        } else if cur > new_count {
            self.splice_lines(new_count..cur, 0, h);
        }
    }

    fn splice_lines(&mut self, remove_range: Range<usize>, insert_count: usize, height: f64) {
        let len = self.len();
        let start = remove_range.start.min(len);
        let end = remove_range.end.clamp(start, len);
        if start == end && insert_count == 0 {
            return;
        }
        let root = std::mem::replace(&mut self.root, HeightNode::empty());
        let (left, rest) = split_at(root, start);
        let (_, right) = split_at(rest, end - start);
        let mid = HeightNode::from_run(HeightRun {
            count: insert_count,
            height,
        });
        self.root = concat(concat(left, mid), right);
    }

    /// Ensures `len()` matches `line_count` (preserving existing heights if count & default didn't change).
    pub fn sync_line_count(&mut self, line_count: usize, default_height: Pixels) {
        let count = line_count.max(1);
        let h = sanitize_default_height(f64::from(f32::from(default_height)));
        if self.len() != count || (self.default_height - h).abs() > HEIGHT_EPS {
            self.reset(count, default_height);
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.root.total_lines()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.root.is_empty()
    }

    #[inline]
    pub fn default_height_f64(&self) -> f64 {
        self.default_height
    }

    /// Updates line `index`'s measured height in `O(log R)` time (allows `0.0` for folded lines).
    pub fn set_height(&mut self, index: usize, height: Pixels) -> bool {
        self.set_height_f64(index, f64::from(f32::from(height)))
    }

    /// Updates line `index`'s measured height in `f64` pixels (`O(log R)`).
    pub fn set_height_f64(&mut self, index: usize, height: f64) -> bool {
        if index >= self.len() || !height.is_finite() {
            return false;
        }
        let h = height.max(0.0);
        if let Some(cur) = self.root.line_height(index)
            && (cur - h).abs() < HEIGHT_EPS
        {
            return false;
        }
        if let Some(split_right) = self.root.set_single_in_place(index, h) {
            let old_root = std::mem::replace(&mut self.root, HeightNode::empty());
            let new_h = old_root.tree_height() + 1;
            self.root = HeightNode::from_children(new_h, vec![old_root, split_right]);
        }
        true
    }

    /// Sets every line in `range` to `height` in `O(log R)` time as a single coalesced run
    /// (makes folding 1,000,000 lines `O(log R)` instead of `O(F)` per frame).
    pub fn set_range_height(&mut self, range: Range<usize>, height: Pixels) -> bool {
        self.set_range_height_f64(range, f64::from(f32::from(height)))
    }

    /// Sets every line in `range` to `height` (`f64`) in `O(log R)` time.
    pub fn set_range_height_f64(&mut self, range: Range<usize>, height: f64) -> bool {
        let len = self.len();
        let start = range.start.min(len);
        let end = range.end.clamp(start, len);
        if start >= end || !height.is_finite() {
            return false;
        }
        let h = height.max(0.0);
        if end - start == 1 {
            return self.set_height_f64(start, h);
        }
        if self.root.range_all_eq(start, end, h) {
            return false;
        }
        self.splice_lines(start..end, end - start, h);
        true
    }

    #[inline]
    pub fn line_height(&self, index: usize) -> Pixels {
        px(self.line_height_f64(index) as f32)
    }

    #[inline]
    pub fn line_height_f64(&self, index: usize) -> f64 {
        self.root.line_height(index).unwrap_or(self.default_height)
    }

    /// Cumulative Y offset of the top of `line_index` in `O(log R)` (`f64`).
    #[inline]
    pub fn y_of_line_f64(&self, line_index: usize) -> f64 {
        self.root.y_of_line(line_index)
    }

    /// Cumulative Y offset of the top of `line_index` in `O(log R)` (`Pixels`).
    #[inline]
    pub fn y_of_line(&self, line_index: usize) -> Pixels {
        px(self.y_of_line_f64(line_index) as f32)
    }

    /// Total document content height across all lines in `O(1)` (`f64`).
    #[inline]
    pub fn total_height_f64(&self) -> f64 {
        self.root.total_height()
    }

    /// Total document content height across all lines in `O(1)` (`Pixels`).
    #[inline]
    pub fn total_height(&self) -> Pixels {
        px(self.total_height_f64() as f32)
    }

    /// Finds `(line_index, line_top_y)` containing vertical coordinate `y` in `O(log R)` (`f64`).
    #[inline]
    pub fn line_at_y_f64(&self, y: f64) -> (usize, f64) {
        if !y.is_finite() || y <= 0.0 || self.is_empty() {
            return (0, 0.0);
        }
        self.root.line_at_y(y)
    }

    /// Finds `(line_index, line_top_y)` containing vertical coordinate `y` in `O(log R)` (`Pixels`).
    #[inline]
    pub fn line_at_y(&self, y: Pixels) -> (usize, Pixels) {
        let (idx, top) = self.line_at_y_f64(f64::from(f32::from(y)));
        (idx, px(top as f32))
    }
}

#[inline]
fn sanitize_default_height(h: f64) -> f64 {
    if h.is_finite() { h.max(1.0) } else { 20.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use damirror_state::ChangeSpec;

    #[test]
    fn million_line_f64_precision_and_zero_drift() {
        let n = 5_000_000usize;
        let mut hm = HeightMap::new(n, px(22.0));
        assert_eq!(hm.len(), n);
        assert!((hm.total_height_f64() - 110_000_000.0).abs() < 1e-6);

        // Exact 0.5 px queries at 110,000,000 px (far past f32's 16.7M exact integer limit!)
        let y_near_end = hm.y_of_line_f64(4_999_990);
        assert!((y_near_end - 4_999_990.0 * 22.0).abs() < 1e-6);
        let (found, top) = hm.line_at_y_f64(y_near_end + 0.5);
        assert_eq!(found, 4_999_990);
        assert!((top - y_near_end).abs() < 1e-6);

        // Giant 4,000,000-line fold in O(log R)
        assert!(hm.set_range_height_f64(100..4_000_100, 0.0));
        assert!(!hm.set_range_height_f64(100..4_000_100, 0.0)); // idempotent!
        assert!((hm.total_height_f64() - 1_000_000.0 * 22.0).abs() < 1e-6);

        // Reject NaN/Inf cleanly without poisoning tree
        assert!(!hm.set_height_f64(0, f64::NAN));
        assert!(!hm.set_height_f64(0, f64::INFINITY));
        assert!(hm.total_height_f64().is_finite());
    }

    #[test]
    fn splice_insert_and_delete_preserves_measured_heights() {
        let doc = Text::from("a\nb\nc\nd\ne");
        let mut hm = HeightMap::new(doc.len_lines(), px(20.0));
        hm.set_height(0, px(40.0));
        hm.set_height(2, px(60.0));
        hm.set_height(4, px(80.0));

        // Insert 3 lines after line 1
        let cs =
            ChangeSet::from_specs(doc.len_bytes(), [ChangeSpec::insert(3, "\nx\ny\nz")]).unwrap();
        let next = cs.apply(&doc).unwrap();
        hm.apply_changes(&doc, &next, &cs, px(20.0));

        assert_eq!(hm.len(), next.len_lines());
        assert_eq!(hm.line_height(0), px(40.0));
        assert_eq!(hm.line_height(5), px(60.0));
        assert_eq!(hm.line_height(7), px(80.0));
    }
}
