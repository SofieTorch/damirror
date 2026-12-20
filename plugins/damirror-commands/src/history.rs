//! Undo/Redo [`history`] plugin built strictly on the public `damirror-state`
//! (`StateField`, `ChangeSet::invert`, `ChangeSet::compose`) and `damirror-view`
//! (`KeymapFacet`) APIs — with CodeMirror-style typing coalescing.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

/// Platform-portable monotonic timestamp: uses `std::time::Instant` natively
/// and a zero-dependency no-op clock on `wasm32` (avoiding `Instant::now()` panics).
#[derive(Clone, Copy, Debug)]
struct HistoryTime {
    #[cfg(not(target_arch = "wasm32"))]
    instant: std::time::Instant,
}

impl HistoryTime {
    #[inline]
    fn now() -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            instant: std::time::Instant::now(),
        }
    }

    #[inline]
    fn elapsed_since(self, earlier: Self) -> Duration {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.instant.duration_since(earlier.instant)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = earlier;
            Duration::ZERO
        }
    }
}

use damirror_state::{
    AddToHistory, Assoc, ChangeSet, ChangeSpec, EditorSelection, EditorState, Extension,
    IntoExtension, MapMode, StateField, StateFieldExt, Transaction, TransactionSpec, UserEvent,
};
use damirror_view::{EditorView, KeyBinding, keymap};
use gpui::Context;

/// Configuration for [`history_with_config`].
#[derive(Clone, Copy, Debug)]
pub struct HistoryConfig {
    /// Maximum number of undo groups kept in memory (default `200`).
    pub max_depth: usize,
    /// Soft byte budget across undo + redo entries (default `64 MiB`).
    /// When exceeded, the oldest undo entries are evicted (always retaining at least
    /// the most recent entry while `max_depth > 0`) so repeated giant pastes/deletes
    /// on multi-hundred-megabyte documents cannot OOM the process.
    pub max_bytes: usize,
    /// Time window within which consecutive typing or deleting edits coalesce into
    /// a single undo group (default `500ms`).
    pub new_group_delay: Duration,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            max_depth: 200,
            max_bytes: 64 * 1024 * 1024,
            new_group_delay: Duration::from_millis(500),
        }
    }
}

/// Cap on consecutive single-character edits merged into one coalesced undo group
/// (ensures bounded `compose` cost and deterministic undo granularity even on `wasm32`
/// where `elapsed_since` is `Duration::ZERO`).
const MAX_COALESCED_STEPS: u16 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EventKind {
    Input,
    Delete,
    Other,
}

#[derive(Clone, Debug)]
struct HistoryEntry {
    inverse: ChangeSet,
    selection_before: EditorSelection,
    selection_after: EditorSelection,
    kind: EventKind,
    timestamp: HistoryTime,
    coalesced_steps: u16,
    approx_bytes: usize,
}

impl HistoryEntry {
    fn estimate_bytes(
        inverse: &ChangeSet,
        before: &EditorSelection,
        after: &EditorSelection,
    ) -> usize {
        let mut bytes = 128usize;
        inverse.iter_changes(|_, _, _, _, ins| {
            bytes = bytes.saturating_add(ins.len() + 32);
        });
        bytes = bytes.saturating_add(
            (before.ranges().len() + after.ranges().len())
                .saturating_mul(std::mem::size_of::<damirror_state::SelectionRange>()),
        );
        bytes
    }

    fn new(
        inverse: ChangeSet,
        selection_before: EditorSelection,
        selection_after: EditorSelection,
        kind: EventKind,
        timestamp: HistoryTime,
        coalesced_steps: u16,
    ) -> Self {
        let approx_bytes = Self::estimate_bytes(&inverse, &selection_before, &selection_after);
        Self {
            inverse,
            selection_before,
            selection_after,
            kind,
            timestamp,
            coalesced_steps,
            approx_bytes,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct HistoryInner {
    done: VecDeque<Arc<HistoryEntry>>,
    undone: VecDeque<Arc<HistoryEntry>>,
    total_bytes: usize,
}

impl HistoryInner {
    fn push_done(&mut self, entry: HistoryEntry, config: HistoryConfig) {
        if config.max_depth == 0 {
            self.done.clear();
            self.total_bytes = self.undone.iter().map(|e| e.approx_bytes).sum();
            return;
        }
        self.total_bytes = self.total_bytes.saturating_add(entry.approx_bytes);
        self.done.push_back(Arc::new(entry));
        self.enforce_limits(config);
    }

    fn push_undone(&mut self, entry: HistoryEntry, config: HistoryConfig) {
        self.total_bytes = self.total_bytes.saturating_add(entry.approx_bytes);
        self.undone.push_back(Arc::new(entry));
        while self.undone.len() > config.max_depth.max(1)
            || (self.total_bytes > config.max_bytes && self.undone.len() > 1)
        {
            if let Some(evicted) = self.undone.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.approx_bytes);
            } else {
                break;
            }
        }
    }

    fn clear_undone(&mut self) {
        for e in self.undone.drain(..) {
            self.total_bytes = self.total_bytes.saturating_sub(e.approx_bytes);
        }
    }

    fn enforce_limits(&mut self, config: HistoryConfig) {
        while self.done.len() > config.max_depth
            || (self.total_bytes > config.max_bytes && self.done.len() > 1)
        {
            if let Some(evicted) = self.done.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.approx_bytes);
            } else {
                break;
            }
        }
    }

    fn recompute_total_bytes(&mut self) {
        self.total_bytes = self
            .done
            .iter()
            .chain(self.undone.iter())
            .fold(0usize, |acc, e| acc.saturating_add(e.approx_bytes));
    }
}

/// Persistent undo/redo stacks stored in [`EditorState`] via [`HistoryField`].
#[derive(Clone, Debug, Default)]
pub struct HistoryState {
    inner: Arc<HistoryInner>,
}

impl HistoryState {
    #[inline]
    pub fn undo_depth(&self) -> usize {
        self.inner.done.len()
    }

    #[inline]
    pub fn redo_depth(&self) -> usize {
        self.inner.undone.len()
    }

    /// Approximate heap memory currently retained by undo and redo entries (in bytes).
    #[inline]
    pub fn approx_bytes(&self) -> usize {
        self.inner.total_bytes
    }
}

struct HistoryEffect {
    is_redo: bool,
}

/// [`StateField`] storing [`HistoryState`]. Read via `state.field::<HistoryField>()`.
pub struct HistoryField {
    pub config: HistoryConfig,
}

impl StateField for HistoryField {
    type Value = HistoryState;

    fn create(&self, _state: &EditorState) -> HistoryState {
        HistoryState::default()
    }

    fn update(&self, value: HistoryState, tr: &Transaction) -> HistoryState {
        self.update_ref(&value, tr).unwrap_or(value)
    }

    fn update_ref(&self, value: &HistoryState, tr: &Transaction) -> Option<HistoryState> {
        let hist_effect = tr.effects_of::<HistoryEffect>().next();
        if hist_effect.is_none() && !tr.doc_changed() {
            // Zero-copy fast path for cursor moves, selections, hovers, and unrelated effects.
            return None;
        }

        let mut next = (*value.inner).clone();

        if let Some(eff) = hist_effect {
            let now = HistoryTime::now();
            if eff.is_redo {
                if let Some(popped) = next.undone.pop_back() {
                    next.total_bytes = next.total_bytes.saturating_sub(popped.approx_bytes);
                    if let Ok(inv) = tr.changes().invert(tr.start_state().doc()) {
                        next.push_done(
                            HistoryEntry::new(
                                inv,
                                tr.start_state().selection().clone(),
                                tr.new_selection().clone(),
                                EventKind::Other,
                                now,
                                1,
                            ),
                            self.config,
                        );
                    }
                }
            } else if let Some(popped) = next.done.pop_back() {
                next.total_bytes = next.total_bytes.saturating_sub(popped.approx_bytes);
                if let Ok(inv) = tr.changes().invert(tr.start_state().doc()) {
                    next.push_undone(
                        HistoryEntry::new(
                            inv,
                            tr.start_state().selection().clone(),
                            tr.new_selection().clone(),
                            EventKind::Other,
                            now,
                            1,
                        ),
                        self.config,
                    );
                }
            }
            return Some(HistoryState {
                inner: Arc::new(next),
            });
        }

        if matches!(tr.annotation::<AddToHistory>(), Some(AddToHistory(false))) {
            // Rebase existing undo/redo stacks over the non-history change so subsequent
            // Undo/Redo preserves non-history edits and never fails with LengthMismatch.
            rebase_stack(&mut next.done, tr.changes());
            rebase_stack(&mut next.undone, tr.changes());
            next.recompute_total_bytes();
            next.enforce_limits(self.config);
            return Some(HistoryState {
                inner: Arc::new(next),
            });
        }

        let Ok(inverse) = tr.changes().invert(tr.start_state().doc()) else {
            return None;
        };

        let kind = classify_event(tr);
        let now = HistoryTime::now();

        let mut coalesced = false;
        if matches!(kind, EventKind::Input | EventKind::Delete)
            && !contains_newline(tr)
            && let Some(prev_arc) = next.done.back_mut()
            && prev_arc.kind == kind
            && prev_arc.coalesced_steps < MAX_COALESCED_STEPS
            && now.elapsed_since(prev_arc.timestamp) <= self.config.new_group_delay
            && prev_arc.selection_after == *tr.start_state().selection()
            && let Ok(merged_inv) = inverse.compose(&prev_arc.inverse)
        {
            let old_bytes = prev_arc.approx_bytes;
            let merged_entry = HistoryEntry::new(
                merged_inv,
                prev_arc.selection_before.clone(),
                tr.new_selection().clone(),
                kind,
                now,
                prev_arc.coalesced_steps.saturating_add(1),
            );
            next.total_bytes = next
                .total_bytes
                .saturating_sub(old_bytes)
                .saturating_add(merged_entry.approx_bytes);
            *prev_arc = Arc::new(merged_entry);
            coalesced = true;
        }

        if !coalesced {
            next.push_done(
                HistoryEntry::new(
                    inverse,
                    tr.start_state().selection().clone(),
                    tr.new_selection().clone(),
                    kind,
                    now,
                    1,
                ),
                self.config,
            );
        } else {
            next.enforce_limits(self.config);
        }

        next.clear_undone();
        Some(HistoryState {
            inner: Arc::new(next),
        })
    }
}

fn rebase_stack(stack: &mut VecDeque<Arc<HistoryEntry>>, ext_changes: &ChangeSet) {
    if stack.is_empty() {
        return;
    }
    let mut cur_ext = ext_changes.clone();
    let mut kept_rev = Vec::with_capacity(stack.len());
    for entry_arc in stack.drain(..).rev() {
        if let Some((rebased_inv, next_ext)) = rebase_over_external(&entry_arc.inverse, &cur_ext) {
            let cur_desc = cur_ext.desc();
            let next_desc = next_ext.desc();
            let sel_after = entry_arc.selection_after.map(&cur_desc);
            let sel_before = entry_arc.selection_before.map(&next_desc);
            kept_rev.push(Arc::new(HistoryEntry::new(
                rebased_inv,
                sel_before,
                sel_after,
                entry_arc.kind,
                entry_arc.timestamp,
                entry_arc.coalesced_steps,
            )));
            cur_ext = next_ext;
        } else {
            // Stop at the first entry whose edited range conflicts with the external edit;
            // older entries below it no longer match the document state.
            break;
        }
    }
    kept_rev.reverse();
    *stack = VecDeque::from(kept_rev);
}

/// Rebases two concurrent `ChangeSet`s (`a` and `b`) that share the same base document
/// in `O(|a| + |b|)` time via monotonic `ChangeDescTable` sweeps.
/// Returns `Some((a_over_b, b_over_a))` when their edited ranges are disjoint, or `None`
/// if any edits overlap or touch at the same insertion point.
fn rebase_over_external(a: &ChangeSet, b: &ChangeSet) -> Option<(ChangeSet, ChangeSet)> {
    if a.len_before() != b.len_before() {
        return None;
    }
    let mut a_ops: Vec<(usize, usize, String)> = Vec::new();
    a.iter_changes(|from_a, to_a, _, _, ins| {
        a_ops.push((from_a, to_a, ins.to_owned()));
    });
    let mut b_ops: Vec<(usize, usize, String)> = Vec::new();
    b.iter_changes(|from_b, to_b, _, _, ins| {
        b_ops.push((from_b, to_b, ins.to_owned()));
    });

    // Two-pointer disjointness check in O(|a| + |b|).
    let (mut i, mut j) = (0usize, 0usize);
    while i < a_ops.len() && j < b_ops.len() {
        let (a0, a1, _) = &a_ops[i];
        let (b0, b1, _) = &b_ops[j];
        let conflicts = if a0 == a1 && b0 == b1 {
            a0 == b0
        } else if a0 == a1 {
            a0 >= b0 && a0 <= b1
        } else if b0 == b1 {
            b0 >= a0 && b0 <= a1
        } else {
            a0 < b1 && b0 < a1
        };
        if conflicts {
            return None;
        }
        if a1 < b1 || (a1 == b1 && a0 < b0) {
            i += 1;
        } else {
            j += 1;
        }
    }

    let b_table = b.desc().build_map_table();
    let mut b_cursor = 0usize;
    let mut a_specs = Vec::with_capacity(a_ops.len());
    for (from, to, ins) in &a_ops {
        let nf = b_table.map_pos_monotonic(&mut b_cursor, *from, Assoc::After, MapMode::Simple)?;
        let nt = b_table.map_pos_monotonic(&mut b_cursor, *to, Assoc::Before, MapMode::Simple)?;
        if nf > nt {
            return None;
        }
        a_specs.push(ChangeSpec::replace(nf..nt, ins.as_str()));
    }
    let a_over_b = ChangeSet::from_specs(b.len_after(), a_specs).ok()?;

    let a_table = a.desc().build_map_table();
    let mut a_cursor = 0usize;
    let mut b_specs = Vec::with_capacity(b_ops.len());
    for (from, to, ins) in &b_ops {
        let nf = a_table.map_pos_monotonic(&mut a_cursor, *from, Assoc::After, MapMode::Simple)?;
        let nt = a_table.map_pos_monotonic(&mut a_cursor, *to, Assoc::Before, MapMode::Simple)?;
        if nf > nt {
            return None;
        }
        b_specs.push(ChangeSpec::replace(nf..nt, ins.as_str()));
    }
    let b_over_a = ChangeSet::from_specs(a.len_after(), b_specs).ok()?;

    Some((a_over_b, b_over_a))
}

fn classify_event(tr: &Transaction) -> EventKind {
    if tr.is_user_event("input.type") {
        EventKind::Input
    } else if tr.is_user_event("delete") {
        EventKind::Delete
    } else {
        EventKind::Other
    }
}

fn contains_newline(tr: &Transaction) -> bool {
    let mut found = false;
    tr.changes().iter_changes(|_, _, _, _, inserted| {
        if inserted.contains('\n') {
            found = true;
        }
    });
    found
}

/// Builds an undo [`TransactionSpec`] for `state`, or `None` if history is empty / unregistered.
pub fn undo_spec(state: &EditorState) -> Option<TransactionSpec> {
    let hist = state.try_field::<HistoryField>()?;
    let top = hist.inner.done.back()?;
    if top.inverse.len_before() != state.doc().len_bytes() {
        return None;
    }
    Some(
        TransactionSpec::new()
            .change_set(top.inverse.clone())
            .selection(top.selection_before.clone())
            .effect(HistoryEffect { is_redo: false })
            .user_event(UserEvent::undo())
            .add_to_history(false)
            .scroll_into_view(true),
    )
}

/// Builds a redo [`TransactionSpec`] for `state`, or `None` if redo stack is empty / unregistered.
pub fn redo_spec(state: &EditorState) -> Option<TransactionSpec> {
    let hist = state.try_field::<HistoryField>()?;
    let top = hist.inner.undone.back()?;
    if top.inverse.len_before() != state.doc().len_bytes() {
        return None;
    }
    Some(
        TransactionSpec::new()
            .change_set(top.inverse.clone())
            .selection(top.selection_before.clone())
            .effect(HistoryEffect { is_redo: true })
            .user_event(UserEvent::redo())
            .add_to_history(false)
            .scroll_into_view(true),
    )
}

/// Executes Undo on `view`, returning `true` if a step was undone.
pub fn undo(view: &mut EditorView, cx: &mut Context<EditorView>) -> bool {
    let Some(spec) = undo_spec(view.state()) else {
        return false;
    };
    view.dispatch(spec, cx).is_ok()
}

/// Executes Redo on `view`, returning `true` if a step was redone.
pub fn redo(view: &mut EditorView, cx: &mut Context<EditorView>) -> bool {
    let Some(spec) = redo_spec(view.state()) else {
        return false;
    };
    view.dispatch(spec, cx).is_ok()
}

/// Default undo/redo keymap (`Mod-z`, `Mod-Shift-z`, and `Ctrl-y` on non-macOS).
pub fn history_keymap() -> Extension {
    let mut bindings = vec![
        KeyBinding::new("Mod-z", |view, _, cx| undo(view, cx)),
        KeyBinding::new("Mod-Shift-z", |view, _, cx| redo(view, cx)),
    ];
    if !cfg!(target_os = "macos") {
        bindings.push(KeyBinding::new("Ctrl-y", |view, _, cx| redo(view, cx)));
    }
    keymap(bindings)
}

/// Standard Undo/Redo history extension (StateField + `history_keymap()`).
pub fn history() -> Extension {
    history_with_config(HistoryConfig::default())
}

/// Configurable Undo/Redo history extension.
pub fn history_with_config(config: HistoryConfig) -> Extension {
    (
        StateFieldExt::new(HistoryField { config }),
        history_keymap(),
    )
        .into_extension()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_contiguous_typing_and_breaks_on_newline() {
        let mut state = EditorState::create("", history());

        state = state
            .update(
                TransactionSpec::new()
                    .insert(0, "h")
                    .cursor(1)
                    .user_event(UserEvent::input_type()),
            )
            .unwrap()
            .into_state();
        state = state
            .update(
                TransactionSpec::new()
                    .insert(1, "i")
                    .cursor(2)
                    .user_event(UserEvent::input_type()),
            )
            .unwrap()
            .into_state();
        assert_eq!(state.doc().to_string(), "hi");
        assert_eq!(state.field::<HistoryField>().undo_depth(), 1);

        state = state
            .update(
                TransactionSpec::new()
                    .insert(2, "\n")
                    .cursor(3)
                    .user_event(UserEvent::input_type()),
            )
            .unwrap()
            .into_state();
        assert_eq!(state.field::<HistoryField>().undo_depth(), 2);

        state = state
            .update(undo_spec(&state).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(state.doc().to_string(), "hi");
        state = state
            .update(undo_spec(&state).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(state.doc().to_string(), "");

        state = state
            .update(redo_spec(&state).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(state.doc().to_string(), "hi");
        state = state
            .update(redo_spec(&state).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(state.doc().to_string(), "hi\n");
    }
}
