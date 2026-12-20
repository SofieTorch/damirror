//! Persistent [`LintField`] / [`LintState`], diagnostic effects ([`SetDiagnostics`],
//! [`ClearDiagnostics`], [`ForceLint`], [`OpenLintPanel`], [`CloseLintPanel`],
//! [`ToggleLintPanel`]), and pure navigation specs.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use damirror_state::{
    Assoc, EditorSelection, EditorState, Extension, Facet, IntoExtension, StateField,
    StateFieldExt, Text, Transaction, TransactionSpec, UserEvent,
};
use damirror_view::{Panel, PanelFacet};

use crate::diagnostic::{Diagnostic, DiagnosticCounts, LintSourceFacet, Severity};
use crate::ui::LintPanel;

// ---------------------------------------------------------------------------
// Internal Async Linter Tracking Effects & Facet
// ---------------------------------------------------------------------------

/// Internal effect updating diagnostics for one [`async_linter`](crate::async_linter) instance
/// without clobbering external [`SetDiagnostics`] or sibling async linters.
#[derive(Clone, Debug)]
pub(crate) struct SetAsyncDiagnostics {
    pub(crate) plugin_id: u64,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

/// Facet tracking active [`async_linter`](crate::async_linter) plugin IDs so removing an
/// async linter via `Compartment` immediately clears its diagnostics in [`LintField`].
pub(crate) struct AsyncLinterIdsFacet;

impl Facet for AsyncLinterIdsFacet {
    type Input = u64;
    type Output = Vec<u64>;

    fn combine(inputs: &[&u64]) -> Vec<u64> {
        inputs.iter().map(|id| **id).collect()
    }
}

// ---------------------------------------------------------------------------
// StateEffects
// ---------------------------------------------------------------------------

/// Replaces all pushed (external / async / LSP) diagnostics in [`LintField`].
#[derive(Clone, Debug)]
pub struct SetDiagnostics(pub Vec<Diagnostic>);

/// Clears all pushed diagnostics (pull-based [`LintSource`](crate::LintSource)s still run).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClearDiagnostics;

/// Forces all registered [`LintSource`](crate::LintSource)s to re-run immediately.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForceLint;

/// Opens the docked bottom diagnostics panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenLintPanel;

/// Closes the docked bottom diagnostics panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CloseLintPanel;

/// Toggles the docked bottom diagnostics panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToggleLintPanel;

// ---------------------------------------------------------------------------
// LintState & LintField (Arc-backed + O((k + 1) log D) max-end segment tree)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
struct LintStateInner {
    pushed: Vec<Diagnostic>,
    pulled: Vec<Diagnostic>,
    async_pulled: BTreeMap<u64, Vec<Diagnostic>>,
    merged: Vec<Diagnostic>,
    counts: DiagnosticCounts,
    /// Power-of-two leaf count of the 1-indexed max-end segment tree (`0` when empty).
    seg_size: usize,
    /// 1-indexed binary segment tree storing `max(range.end)` per subtree.
    /// Keeps every range/point/gutter query strictly `O((k + 1) log D)` even when
    /// file-wide `0..doc_len` diagnostics coexist with 50,000+ local diagnostics.
    seg_max_end: Vec<usize>,
}

#[inline]
fn diag_sort_key(d: &Diagnostic) -> (usize, usize, Reverse<Severity>) {
    (d.range.start, d.range.end, Reverse(d.severity))
}

impl LintStateInner {
    fn rebuild_merged(&mut self) {
        let async_len: usize = self.async_pulled.values().map(Vec::len).sum();
        self.merged.clear();
        self.merged
            .reserve(self.pushed.len() + self.pulled.len() + async_len);
        self.merged.extend(self.pushed.iter().cloned());
        self.merged.extend(self.pulled.iter().cloned());
        for list in self.async_pulled.values() {
            self.merged.extend(list.iter().cloned());
        }
        let already_sorted = self
            .merged
            .windows(2)
            .all(|w| diag_sort_key(&w[0]) <= diag_sort_key(&w[1]));
        if !already_sorted {
            self.merged.sort_by_key(diag_sort_key);
        }

        let mut counts = DiagnosticCounts::default();
        for d in &self.merged {
            match d.severity {
                Severity::Error => counts.errors += 1,
                Severity::Warning => counts.warnings += 1,
                Severity::Info => counts.infos += 1,
                Severity::Hint => counts.hints += 1,
            }
        }
        self.counts = counts;

        let n = self.merged.len();
        if n == 0 {
            self.seg_size = 0;
            self.seg_max_end.clear();
            return;
        }
        let size = n.next_power_of_two();
        self.seg_size = size;
        self.seg_max_end.clear();
        self.seg_max_end.resize(size * 2, 0);
        for (i, d) in self.merged.iter().enumerate() {
            self.seg_max_end[size + i] = d.range.end;
        }
        for i in (1..size).rev() {
            self.seg_max_end[i] = self.seg_max_end[i * 2].max(self.seg_max_end[i * 2 + 1]);
        }
    }

    /// Visits every diagnostic in `merged[0..end_idx]` whose `range.end >= range.start`
    /// in ascending index order using an allocation-free iterative segment-tree walk.
    /// Stops early if `f` returns `false`.
    fn for_each_candidate_in(&self, range: Range<usize>, mut f: impl FnMut(&Diagnostic) -> bool) {
        if self.merged.is_empty() || self.seg_size == 0 {
            return;
        }
        let end_idx = self.merged.partition_point(|d| d.range.start <= range.end);
        if end_idx == 0 || self.seg_max_end[1] < range.start {
            return;
        }

        let mut stack = [(0usize, 0usize, 0usize); 64];
        let mut sp = 0usize;
        stack[sp] = (1, 0, self.seg_size);
        sp += 1;

        while sp > 0 {
            sp -= 1;
            let (node, lo, hi) = stack[sp];
            if lo >= end_idx || self.seg_max_end[node] < range.start {
                continue;
            }
            if lo + 1 == hi {
                if !f(&self.merged[lo]) {
                    return;
                }
                continue;
            }
            let mid = lo + (hi - lo) / 2;
            let right = node * 2 + 1;
            let left = node * 2;
            // Push right child first so left pops first (strict ascending order).
            if mid < end_idx && self.seg_max_end[right] >= range.start {
                stack[sp] = (right, mid, hi);
                sp += 1;
            }
            if self.seg_max_end[left] >= range.start {
                stack[sp] = (left, lo, mid);
                sp += 1;
            }
        }
    }
}

/// Allocation-free iterator over diagnostics covering a byte offset in `O((k + 1) log D)`.
struct DiagnosticsAtIter<'a> {
    inner: &'a LintStateInner,
    pos: usize,
    end_idx: usize,
    stack: [(usize, usize, usize); 64],
    sp: usize,
}

impl<'a> Iterator for DiagnosticsAtIter<'a> {
    type Item = &'a Diagnostic;

    fn next(&mut self) -> Option<Self::Item> {
        while self.sp > 0 {
            self.sp -= 1;
            let (node, lo, hi) = self.stack[self.sp];
            if lo >= self.end_idx || self.inner.seg_max_end[node] < self.pos {
                continue;
            }
            if lo + 1 == hi {
                let d = &self.inner.merged[lo];
                let covers = if d.range.start < d.range.end {
                    self.pos >= d.range.start && self.pos <= d.range.end
                } else {
                    self.pos == d.range.start
                };
                if covers {
                    return Some(d);
                }
                continue;
            }
            let mid = lo + (hi - lo) / 2;
            let right = node * 2 + 1;
            let left = node * 2;
            if mid < self.end_idx && self.inner.seg_max_end[right] >= self.pos {
                self.stack[self.sp] = (right, mid, hi);
                self.sp += 1;
            }
            if self.inner.seg_max_end[left] >= self.pos {
                self.stack[self.sp] = (left, lo, mid);
                self.sp += 1;
            }
        }
        None
    }
}

/// Persistent diagnostic state stored inside [`EditorState`] via [`LintField`].
#[derive(Clone, Debug, Default)]
pub struct LintState {
    inner: Arc<LintStateInner>,
    pub panel_open: bool,
}

impl LintState {
    /// All active diagnostics (merged from pushed + pull sources), sorted by
    /// `(range.start, range.end, highest severity first)`.
    #[inline]
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.inner.merged
    }

    /// Summary count of errors, warnings, infos, and hints in `O(1)`.
    #[inline]
    pub fn counts(&self) -> DiagnosticCounts {
        self.inner.counts
    }

    /// Iterates over diagnostics whose span covers UTF-8 byte offset `pos` in `O((k + 1) log D)`.
    pub fn diagnostics_at(&self, pos: usize) -> impl Iterator<Item = &Diagnostic> {
        let mut stack = [(0usize, 0usize, 0usize); 64];
        let mut sp = 0usize;
        let end_idx = if self.inner.merged.is_empty() {
            0
        } else {
            self.inner.merged.partition_point(|d| d.range.start <= pos)
        };
        if end_idx > 0 && self.inner.seg_size > 0 && self.inner.seg_max_end[1] >= pos {
            stack[0] = (1, 0, self.inner.seg_size);
            sp = 1;
        }
        DiagnosticsAtIter {
            inner: &self.inner,
            pos,
            end_idx,
            stack,
            sp,
        }
    }

    /// Visits diagnostics overlapping `range` in ascending order in `O((k + 1) log D)`.
    pub(crate) fn for_each_overlapping(
        &self,
        range: Range<usize>,
        mut f: impl FnMut(&Diagnostic) -> bool,
    ) {
        self.inner.for_each_candidate_in(range.clone(), |d| {
            let overlaps = if d.range.start < d.range.end {
                d.range.start <= range.end && d.range.end >= range.start
            } else {
                d.range.start >= range.start && d.range.start <= range.end
            };
            if overlaps { f(d) } else { true }
        });
    }

    /// Returns the highest [`Severity`] among all diagnostics intersecting `line_range` in `O((k + 1) log D)`.
    pub fn max_severity_in(&self, line_range: Range<usize>) -> Option<Severity> {
        let mut best: Option<Severity> = None;
        self.inner.for_each_candidate_in(line_range.clone(), |d| {
            let intersects = if d.range.start < d.range.end {
                d.range.start <= line_range.end && d.range.end > line_range.start
            } else {
                d.range.start >= line_range.start && d.range.start <= line_range.end
            };
            if intersects {
                best = Some(best.map_or(d.severity, |b| b.max(d.severity)));
                if best == Some(Severity::Error) {
                    return false;
                }
            }
            true
        });
        best
    }

    /// Returns the first diagnostic intersecting `line_range` in `O(log D)`.
    pub fn first_diagnostic_in(&self, line_range: Range<usize>) -> Option<&Diagnostic> {
        let mut found: Option<usize> = None;
        let base_ptr = self.inner.merged.as_ptr() as usize;
        let stride = std::mem::size_of::<Diagnostic>();
        self.inner.for_each_candidate_in(line_range.clone(), |d| {
            let intersects = if d.range.start < d.range.end {
                d.range.start <= line_range.end && d.range.end > line_range.start
            } else {
                d.range.start >= line_range.start && d.range.start <= line_range.end
            };
            if intersects {
                let idx = (d as *const Diagnostic as usize - base_ptr) / stride;
                found = Some(idx);
                return false;
            }
            true
        });
        found.map(|i| &self.inner.merged[i])
    }
}

/// [`StateField`] storing active diagnostics and panel visibility inside [`EditorState`].
pub struct LintField;

impl StateField for LintField {
    type Value = LintState;

    fn create(&self, state: &EditorState) -> LintState {
        let pulled = run_sources(state.facet::<LintSourceFacet>().as_ref(), state.doc());
        let mut inner = LintStateInner {
            pushed: Vec::new(),
            pulled,
            ..Default::default()
        };
        inner.rebuild_merged();
        LintState {
            inner: Arc::new(inner),
            panel_open: false,
        }
    }

    fn update(&self, value: LintState, tr: &Transaction) -> LintState {
        self.update_ref(&value, tr).unwrap_or(value)
    }

    fn update_ref(&self, value: &LintState, tr: &Transaction) -> Option<LintState> {
        let mut force = false;
        let mut set_diags: Option<&[Diagnostic]> = None;
        let mut clear_diags = false;
        let mut async_updates: Vec<&SetAsyncDiagnostics> = Vec::new();
        let mut next_panel_open = value.panel_open;
        let mut panel_effect = false;

        for eff in tr.effects() {
            if eff.is::<ForceLint>() {
                force = true;
            } else if let Some(SetDiagnostics(diags)) = eff.downcast_ref::<SetDiagnostics>() {
                set_diags = Some(diags.as_slice());
                clear_diags = false;
            } else if eff.is::<ClearDiagnostics>() {
                set_diags = None;
                clear_diags = true;
            } else if let Some(upd) = eff.downcast_ref::<SetAsyncDiagnostics>() {
                async_updates.push(upd);
            } else if eff.is::<OpenLintPanel>() {
                next_panel_open = true;
                panel_effect = true;
            } else if eff.is::<CloseLintPanel>() {
                next_panel_open = false;
                panel_effect = true;
            } else if eff.is::<ToggleLintPanel>() {
                next_panel_open = !next_panel_open;
                panel_effect = true;
            }
        }

        let need_remap_pushed = tr.doc_changed() && !value.inner.pushed.is_empty();
        let need_remap_async = tr.doc_changed() && !value.inner.async_pulled.is_empty();
        let first_edit_from_a = if need_remap_pushed || need_remap_async {
            let mut min_from = usize::MAX;
            tr.changes().iter_changes(|from_a, _, _, _, _| {
                if from_a < min_from {
                    min_from = from_a;
                }
            });
            min_from
        } else {
            usize::MAX
        };
        // `seg_max_end[1]` holds the exact maximum `range.end` across all pushed + pulled +
        // async diagnostics in O(1). If every edit starts strictly after `max_end`, no
        // diagnostic position can shift or be deleted — skip all remapping and cloning!
        let max_existing_end = value.inner.seg_max_end.get(1).copied().unwrap_or(0);
        let edits_affect_existing = first_edit_from_a <= max_existing_end;
        let need_remap_pushed = need_remap_pushed && edits_affect_existing;
        let need_remap_async = need_remap_async && edits_affect_existing;
        let sources_opt = if tr.doc_changed() || tr.reconfigured() || force {
            Some(tr.facet::<LintSourceFacet>())
        } else {
            None
        };
        let need_run_sources = sources_opt
            .as_ref()
            .is_some_and(|s| !s.is_empty() || !value.inner.pulled.is_empty());

        let active_async_ids = if tr.reconfigured() && !value.inner.async_pulled.is_empty() {
            Some(tr.facet::<AsyncLinterIdsFacet>())
        } else {
            None
        };
        let need_prune_async = active_async_ids
            .as_ref()
            .is_some_and(|ids| value.inner.async_pulled.keys().any(|id| !ids.contains(id)));

        let data_dirty = need_remap_pushed
            || need_remap_async
            || need_run_sources
            || need_prune_async
            || set_diags.is_some()
            || !async_updates.is_empty()
            || (clear_diags && !value.inner.pushed.is_empty());

        // Fast zero-work exit on pure cursor moves / selections / hovers!
        if !data_dirty {
            if panel_effect && next_panel_open != value.panel_open {
                return Some(LintState {
                    inner: Arc::clone(&value.inner),
                    panel_open: next_panel_open,
                });
            }
            return None;
        }

        let doc = tr.new_doc();
        let map_table =
            if (need_remap_pushed && set_diags.is_none() && !clear_diags) || need_remap_async {
                Some(tr.changes().desc().build_map_table())
            } else {
                None
            };

        // Build fresh `LintStateInner` without cloning the stale `merged` / `seg_max_end`
        // buffers that `rebuild_merged()` would immediately discard.
        let pushed = if let Some(diags) = set_diags {
            diags
                .iter()
                .cloned()
                .map(|d| clamp_diagnostic(doc, d))
                .collect()
        } else if clear_diags {
            Vec::new()
        } else if let Some(table) = map_table.as_ref().filter(|_| need_remap_pushed) {
            remap_diagnostics(&value.inner.pushed, table, first_edit_from_a, doc)
        } else {
            value.inner.pushed.clone()
        };

        let pulled = if let Some(sources) = sources_opt
            && need_run_sources
        {
            run_sources(&sources, doc)
        } else {
            value.inner.pulled.clone()
        };

        let mut async_pulled = if let Some(table) = map_table.as_ref().filter(|_| need_remap_async)
        {
            let mut next_map = BTreeMap::new();
            for (&id, list) in &value.inner.async_pulled {
                if let Some(ids) = active_async_ids.as_ref()
                    && !ids.contains(&id)
                {
                    continue;
                }
                let mapped = remap_diagnostics(list, table, first_edit_from_a, doc);
                if !mapped.is_empty() {
                    next_map.insert(id, mapped);
                }
            }
            next_map
        } else if let Some(ids) = active_async_ids.as_ref() {
            value
                .inner
                .async_pulled
                .iter()
                .filter(|(id, _)| ids.contains(id))
                .map(|(&id, list)| (id, list.clone()))
                .collect()
        } else {
            value.inner.async_pulled.clone()
        };

        for upd in async_updates {
            let clamped: Vec<Diagnostic> = upd
                .diagnostics
                .iter()
                .cloned()
                .map(|d| clamp_diagnostic(doc, d))
                .collect();
            if clamped.is_empty() {
                async_pulled.remove(&upd.plugin_id);
            } else {
                async_pulled.insert(upd.plugin_id, clamped);
            }
        }

        let mut next_inner = LintStateInner {
            pushed,
            pulled,
            async_pulled,
            ..Default::default()
        };
        next_inner.rebuild_merged();
        Some(LintState {
            inner: Arc::new(next_inner),
            panel_open: next_panel_open,
        })
    }
}

fn remap_diagnostics(
    source: &[Diagnostic],
    table: &damirror_state::ChangeDescTable,
    first_edit_from_a: usize,
    doc: &Text,
) -> Vec<Diagnostic> {
    let mut mapped = Vec::with_capacity(source.len());
    for diag in source {
        // Diagnostics ending strictly before the first edit cannot move or split a char.
        if diag.range.end < first_edit_from_a {
            mapped.push(diag.clone());
            continue;
        }
        let was_non_empty = diag.range.start < diag.range.end;
        let raw_start = table.map_pos(diag.range.start, Assoc::After);
        let raw_end = table.map_pos(diag.range.end, Assoc::Before);
        let start = if raw_start == diag.range.start && diag.range.start < first_edit_from_a {
            raw_start
        } else {
            doc.floor_char_boundary(raw_start)
        };
        let end = doc.floor_char_boundary(raw_end);
        if was_non_empty && start >= end {
            continue;
        }
        let mut next = diag.clone();
        next.range = start..end.max(start);
        mapped.push(next);
    }
    mapped
}

fn clamp_diagnostic(doc: &Text, mut diag: Diagnostic) -> Diagnostic {
    let len = doc.len_bytes();
    let start = doc.floor_char_boundary(diag.range.start.min(len));
    let end = doc.floor_char_boundary(diag.range.end.min(len));
    diag.range = start..end.max(start);
    diag
}

fn run_sources(sources: &[Arc<dyn crate::diagnostic::LintSource>], doc: &Text) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for src in sources {
        for d in src.lint(doc) {
            out.push(clamp_diagnostic(doc, d));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Pure Headless Transaction Builders
// ---------------------------------------------------------------------------

/// Builds a [`TransactionSpec`] pushing external diagnostics (e.g. from an LSP server).
pub fn set_diagnostics_spec(diagnostics: impl IntoIterator<Item = Diagnostic>) -> TransactionSpec {
    TransactionSpec::new().effect(SetDiagnostics(diagnostics.into_iter().collect()))
}

/// Builds a [`TransactionSpec`] jumping to the next diagnostic after the main cursor
/// (wrapping around to the first diagnostic) in `O(log D)`.
pub fn next_diagnostic_spec(state: &EditorState) -> Option<TransactionSpec> {
    let diags = state.try_field::<LintField>()?.diagnostics();
    if diags.is_empty() {
        return None;
    }
    let pos = state.selection().main().head;
    let idx = diags.partition_point(|d| d.range.start <= pos);
    let target = diags.get(idx).unwrap_or(&diags[0]);
    Some(jump_to_diagnostic_spec(target))
}

/// Builds a [`TransactionSpec`] jumping to the previous diagnostic before the main cursor
/// (wrapping around to the last diagnostic) in `O(log D)`.
pub fn previous_diagnostic_spec(state: &EditorState) -> Option<TransactionSpec> {
    let diags = state.try_field::<LintField>()?.diagnostics();
    if diags.is_empty() {
        return None;
    }
    let pos = state.selection().main().from();
    let idx = diags.partition_point(|d| d.range.start < pos);
    let target = if idx > 0 {
        &diags[idx - 1]
    } else {
        diags.last().expect("non-empty")
    };
    Some(jump_to_diagnostic_spec(target))
}

pub(crate) fn jump_to_diagnostic_spec(diag: &Diagnostic) -> TransactionSpec {
    let sel = if diag.range.start < diag.range.end {
        EditorSelection::single(diag.range.start, diag.range.end)
    } else {
        EditorSelection::cursor(diag.range.start)
    };
    TransactionSpec::new()
        .selection(sel)
        .user_event(UserEvent::select())
        .scroll_into_view(true)
}

/// Registers [`LintField`] along with its dynamic [`PanelFacet`] provider (for the docked
/// bottom diagnostics panel when open), without adding decorations, hover tooltips, gutter,
/// or keybindings.
pub fn lint_field() -> Extension {
    StateFieldExt::new(LintField)
        .provide_opt::<PanelFacet>(|lint_state| {
            if lint_state.panel_open {
                let p: Arc<dyn Panel> = Arc::new(LintPanel);
                Some(p)
            } else {
                None
            }
        })
        .into_extension()
}
