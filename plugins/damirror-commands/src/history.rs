//! Undo/Redo [`history`] plugin built strictly on the public `damirror-state`
//! (`StateField`, `ChangeSet::invert`, `ChangeSet::compose`) and `damirror-view`
//! (`KeymapFacet`) APIs — with CodeMirror-style typing coalescing.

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
    IntoExtension, StateField, StateFieldExt, Transaction, TransactionSpec, UserEvent,
};
use damirror_view::{EditorView, KeyBinding, keymap};
use gpui::Context;

/// Configuration for [`history_with_config`].
#[derive(Clone, Copy, Debug)]
pub struct HistoryConfig {
    /// Maximum number of undo groups kept in memory (default `200`).
    pub max_depth: usize,
    /// Time window within which consecutive typing or deleting edits coalesce into
    /// a single undo group (default `500ms`).
    pub new_group_delay: Duration,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            max_depth: 200,
            new_group_delay: Duration::from_millis(500),
        }
    }
}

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
}

/// Persistent undo/redo stacks stored in [`EditorState`] via [`HistoryField`].
#[derive(Clone, Debug, Default)]
pub struct HistoryState {
    done: Vec<HistoryEntry>,
    undone: Vec<HistoryEntry>,
}

impl HistoryState {
    #[inline]
    pub fn undo_depth(&self) -> usize {
        self.done.len()
    }

    #[inline]
    pub fn redo_depth(&self) -> usize {
        self.undone.len()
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

    fn update(&self, mut value: HistoryState, tr: &Transaction) -> HistoryState {
        if let Some(eff) = tr.effects_of::<HistoryEffect>().next() {
            let now = HistoryTime::now();
            if eff.is_redo {
                if value.undone.pop().is_some()
                    && let Ok(inv) = tr.changes().invert(tr.start_state().doc())
                {
                    value.done.push(HistoryEntry {
                        inverse: inv,
                        selection_before: tr.start_state().selection().clone(),
                        selection_after: tr.new_selection().clone(),
                        kind: EventKind::Other,
                        timestamp: now,
                    });
                }
            } else if value.done.pop().is_some()
                && let Ok(inv) = tr.changes().invert(tr.start_state().doc())
            {
                value.undone.push(HistoryEntry {
                    inverse: inv,
                    selection_before: tr.start_state().selection().clone(),
                    selection_after: tr.new_selection().clone(),
                    kind: EventKind::Other,
                    timestamp: now,
                });
            }
            return value;
        }

        if !tr.doc_changed() {
            return value;
        }

        if matches!(tr.annotation::<AddToHistory>(), Some(AddToHistory(false))) {
            // Rebase existing undo/redo stacks over the non-history change so subsequent
            // Undo/Redo preserves non-history edits and never fails with LengthMismatch.
            rebase_stack(&mut value.done, tr.changes());
            rebase_stack(&mut value.undone, tr.changes());
            return value;
        }

        let Ok(inverse) = tr.changes().invert(tr.start_state().doc()) else {
            return value;
        };

        let kind = classify_event(tr);
        let now = HistoryTime::now();

        let coalesced = if matches!(kind, EventKind::Input | EventKind::Delete)
            && !contains_newline(tr)
            && let Some(prev) = value.done.last_mut()
            && prev.kind == kind
            && now.elapsed_since(prev.timestamp) <= self.config.new_group_delay
            && prev.selection_after == *tr.start_state().selection()
        {
            if let Ok(merged_inv) = inverse.compose(&prev.inverse) {
                prev.inverse = merged_inv;
                prev.selection_after = tr.new_selection().clone();
                prev.timestamp = now;
                true
            } else {
                false
            }
        } else {
            false
        };

        if !coalesced {
            value.done.push(HistoryEntry {
                inverse,
                selection_before: tr.start_state().selection().clone(),
                selection_after: tr.new_selection().clone(),
                kind,
                timestamp: now,
            });
            if value.done.len() > self.config.max_depth {
                value.done.remove(0);
            }
        }

        value.undone.clear();
        value
    }
}

fn rebase_stack(stack: &mut Vec<HistoryEntry>, ext_changes: &ChangeSet) {
    if stack.is_empty() {
        return;
    }
    let mut cur_ext = ext_changes.clone();
    let mut kept_rev = Vec::with_capacity(stack.len());
    for mut entry in stack.drain(..).rev() {
        if let Some((rebased_inv, next_ext)) = rebase_over_external(&entry.inverse, &cur_ext) {
            let cur_desc = cur_ext.desc();
            let next_desc = next_ext.desc();
            entry.selection_after = entry.selection_after.map(&cur_desc);
            entry.selection_before = entry.selection_before.map(&next_desc);
            entry.inverse = rebased_inv;
            kept_rev.push(entry);
            cur_ext = next_ext;
        } else {
            // Stop at the first entry whose edited range conflicts with the external edit;
            // older entries below it no longer match the document state.
            break;
        }
    }
    kept_rev.reverse();
    *stack = kept_rev;
}

/// Rebases two concurrent `ChangeSet`s (`a` and `b`) that share the same base document.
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

    let b_desc = b.desc();
    let mut a_specs = Vec::with_capacity(a_ops.len());
    for (from, to, ins) in &a_ops {
        let nf = b_desc.map_pos(*from, Assoc::After);
        let nt = b_desc.map_pos(*to, Assoc::Before);
        if nf > nt {
            return None;
        }
        a_specs.push(ChangeSpec::replace(nf..nt, ins.as_str()));
    }
    let a_over_b = ChangeSet::from_specs(b.len_after(), a_specs).ok()?;

    let a_desc = a.desc();
    let mut b_specs = Vec::with_capacity(b_ops.len());
    for (from, to, ins) in &b_ops {
        let nf = a_desc.map_pos(*from, Assoc::After);
        let nt = a_desc.map_pos(*to, Assoc::Before);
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
    let top = hist.done.last()?;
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
    let top = hist.undone.last()?;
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
