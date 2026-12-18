//! Integration tests proving `damirror-state`'s public extension API,
//! including a complete Undo/Redo `History` plugin built strictly as an
//! external consumer of `damirror-state`.

use std::sync::Arc;

use damirror_state::{
    AddToHistory, AtomicRanges, ChangeSet, Compartment, EditorSelection, EditorState, Extension,
    Facet, FilterResult, IntoExtension, Precedence, RangeEntry, RangeSet, ReadOnly, ReconfigureAll,
    StateField, StateFieldExt, TabSize, Transaction, TransactionSpec, UserEvent, facet_from_field,
    facet_of, read_only, tab_size, transaction_extender, transaction_filter,
};

// ---------------------------------------------------------------------------
// Proof-of-concept external plugin: Undo / Redo History
// ---------------------------------------------------------------------------

mod history_plugin {
    use super::*;

    #[derive(Clone, Debug)]
    struct HistoryEntry {
        inverse_changes: ChangeSet,
        selection_before: EditorSelection,
    }

    #[derive(Clone, Debug, Default)]
    pub struct HistoryState {
        done: Vec<HistoryEntry>,
        undone: Vec<HistoryEntry>,
    }

    impl HistoryState {
        pub fn undo_depth(&self) -> usize {
            self.done.len()
        }

        pub fn redo_depth(&self) -> usize {
            self.undone.len()
        }
    }

    struct HistoryAction {
        is_redo: bool,
    }

    pub struct HistoryField {
        pub max_depth: usize,
    }

    impl StateField for HistoryField {
        type Value = HistoryState;

        fn create(&self, _state: &EditorState) -> HistoryState {
            HistoryState::default()
        }

        fn update(&self, mut value: HistoryState, tr: &Transaction) -> HistoryState {
            // Check whether this transaction is an undo/redo action itself.
            if let Some(action) = tr.effects_of::<HistoryAction>().next() {
                if action.is_redo {
                    if let Some(entry) = value.undone.pop() {
                        let inv = tr
                            .changes()
                            .invert(tr.start_state().doc())
                            .expect("valid redo change");
                        value.done.push(HistoryEntry {
                            inverse_changes: inv,
                            selection_before: tr.start_state().selection().clone(),
                        });
                        let _ = entry;
                    }
                } else if let Some(_entry) = value.done.pop() {
                    let inv = tr
                        .changes()
                        .invert(tr.start_state().doc())
                        .expect("valid undo change");
                    value.undone.push(HistoryEntry {
                        inverse_changes: inv,
                        selection_before: tr.start_state().selection().clone(),
                    });
                }
                return value;
            }

            if !tr.doc_changed() {
                return value;
            }

            if matches!(tr.annotation::<AddToHistory>(), Some(AddToHistory(false))) {
                return value;
            }

            let inv = tr
                .changes()
                .invert(tr.start_state().doc())
                .expect("valid change inversion");
            value.done.push(HistoryEntry {
                inverse_changes: inv,
                selection_before: tr.start_state().selection().clone(),
            });
            if value.done.len() > self.max_depth {
                value.done.remove(0);
            }
            value.undone.clear();
            value
        }
    }

    pub fn history(max_depth: usize) -> Extension {
        StateFieldExt::new(HistoryField { max_depth }).into_extension()
    }

    pub fn undo(state: &EditorState) -> Option<Transaction> {
        let hist = state.try_field::<HistoryField>()?;
        let top = hist.done.last()?;
        let tr = state
            .update(
                TransactionSpec::new()
                    .change_set(top.inverse_changes.clone())
                    .selection(top.selection_before.clone())
                    .effect(HistoryAction { is_redo: false })
                    .user_event(UserEvent::undo())
                    .add_to_history(false),
            )
            .expect("undo transaction applies cleanly");
        Some(tr)
    }

    pub fn redo(state: &EditorState) -> Option<Transaction> {
        let hist = state.try_field::<HistoryField>()?;
        let top = hist.undone.last()?;
        let tr = state
            .update(
                TransactionSpec::new()
                    .change_set(top.inverse_changes.clone())
                    .selection(top.selection_before.clone())
                    .effect(HistoryAction { is_redo: true })
                    .user_event(UserEvent::redo())
                    .add_to_history(false),
            )
            .expect("redo transaction applies cleanly");
        Some(tr)
    }
}

#[test]
fn external_history_plugin_undo_redo_and_depth_limit() {
    let mut state = EditorState::create("hello", history_plugin::history(3));

    // Edit 1: "hello" -> "hello world"
    let tr1 = state
        .update(
            TransactionSpec::new()
                .insert(5, " world")
                .cursor(11)
                .user_event(UserEvent::input_type()),
        )
        .unwrap();
    assert!(tr1.is_user_event("input"));
    assert!(tr1.is_user_event("input.type"));
    assert!(!tr1.is_user_event("delete"));
    state = tr1.into_state();
    assert_eq!(state.doc().to_string(), "hello world");
    assert_eq!(
        state.field::<history_plugin::HistoryField>().undo_depth(),
        1
    );

    // Edit 2: "hello world" -> "hello rust"
    state = state
        .update(TransactionSpec::new().replace(6..11, "rust").cursor(10))
        .unwrap()
        .into_state();
    assert_eq!(state.doc().to_string(), "hello rust");

    // Edit 3: append "!"
    state = state
        .update(TransactionSpec::new().insert(10, "!").cursor(11))
        .unwrap()
        .into_state();
    assert_eq!(state.doc().to_string(), "hello rust!");

    // Undo twice
    state = history_plugin::undo(&state).unwrap().into_state();
    assert_eq!(state.doc().to_string(), "hello rust");
    assert_eq!(state.selection().main().head, 10);

    state = history_plugin::undo(&state).unwrap().into_state();
    assert_eq!(state.doc().to_string(), "hello world");
    assert_eq!(state.selection().main().head, 11);
    assert_eq!(
        state.field::<history_plugin::HistoryField>().redo_depth(),
        2
    );

    // Redo once
    state = history_plugin::redo(&state).unwrap().into_state();
    assert_eq!(state.doc().to_string(), "hello rust");
    assert_eq!(
        state.field::<history_plugin::HistoryField>().redo_depth(),
        1
    );

    // New edit clears redo stack
    state = state
        .update(TransactionSpec::new().insert(10, "?"))
        .unwrap()
        .into_state();
    assert_eq!(state.doc().to_string(), "hello rust?");
    assert_eq!(
        state.field::<history_plugin::HistoryField>().redo_depth(),
        0
    );
    assert!(history_plugin::redo(&state).is_none());

    // Respect max_depth = 3 (we've done 4 edits total on done stack, oldest trimmed)
    state = state
        .update(TransactionSpec::new().insert(0, ">> "))
        .unwrap()
        .into_state();
    assert_eq!(
        state.field::<history_plugin::HistoryField>().undo_depth(),
        3
    );
}

#[test]
fn facet_precedence_and_defaults() {
    // Unregistered facet still returns its default combine(&[]).
    let bare = EditorState::create("", ());
    assert_eq!(*bare.facet::<TabSize>(), 4);
    assert!(!*bare.facet::<ReadOnly>());

    struct TagList;
    impl Facet for TagList {
        type Input = &'static str;
        type Output = Vec<&'static str>;
        fn combine(inputs: &[&&'static str]) -> Vec<&'static str> {
            inputs.iter().map(|s| **s).collect()
        }
    }

    let state = EditorState::create(
        "",
        (
            facet_of::<TagList>("default-1"),
            facet_of::<TagList>("low").with_precedence(Precedence::Low),
            facet_of::<TagList>("highest").with_precedence(Precedence::Highest),
            facet_of::<TagList>("default-2"),
            facet_of::<TagList>("high").with_precedence(Precedence::High),
        ),
    );

    assert_eq!(
        *state.facet::<TagList>(),
        vec!["highest", "high", "default-1", "default-2", "low"]
    );
}

#[test]
fn dynamic_state_field_dependencies_and_facet_providers() {
    // Field A counts document edits; Field B depends on Field A (registered BEFORE A to test topo sort!)
    // and provides AtomicRanges into the built-in facet. Also test cross-plugin `facet_from_field`.

    struct EditCounter;
    impl StateField for EditCounter {
        type Value = usize;
        fn create(&self, _state: &EditorState) -> usize {
            0
        }
        fn update(&self, value: usize, tr: &Transaction) -> usize {
            if tr.doc_changed() { value + 1 } else { value }
        }
    }

    struct DoubledCounter;
    impl StateField for DoubledCounter {
        type Value = usize;
        fn create(&self, state: &EditorState) -> usize {
            *state.field::<EditCounter>() * 2
        }
        fn update(&self, _value: usize, tr: &Transaction) -> usize {
            *tr.new_field::<EditCounter>().expect("dep already updated") * 2
        }
    }

    struct SummaryFacet;
    impl Facet for SummaryFacet {
        type Input = String;
        type Output = Vec<String>;
        fn combine(inputs: &[&String]) -> Vec<String> {
            inputs.iter().map(|s| (*s).clone()).collect()
        }
    }

    // Intentionally register DoubledCounter BEFORE EditCounter, plus register EditCounter twice (dedup test).
    let state = EditorState::create(
        "abc",
        (
            StateFieldExt::new(DoubledCounter)
                .depends_on::<EditCounter>()
                .provide::<SummaryFacet>(|v| format!("doubled={v}")),
            StateFieldExt::new(EditCounter).provide::<AtomicRanges>(|count| {
                if *count > 0 {
                    RangeSet::of([RangeEntry::new(0, 1, ())])
                } else {
                    RangeSet::empty()
                }
            }),
            // Duplicate registration of EditCounter should be deduplicated cleanly.
            StateFieldExt::new(EditCounter),
            // Independent plugin deriving SummaryFacet from EditCounter without modifying EditCounter.
            facet_from_field::<EditCounter, SummaryFacet>(|c| format!("raw={c}")),
        ),
    );

    assert_eq!(*state.field::<EditCounter>(), 0);
    assert_eq!(*state.field::<DoubledCounter>(), 0);
    assert_eq!(*state.facet::<SummaryFacet>(), vec!["doubled=0", "raw=0"]);
    assert!(state.facet::<AtomicRanges>()[0].is_empty());

    let state = state
        .update(TransactionSpec::new().insert(3, "d"))
        .unwrap()
        .into_state();

    assert_eq!(*state.field::<EditCounter>(), 1);
    assert_eq!(*state.field::<DoubledCounter>(), 2);
    assert_eq!(*state.facet::<SummaryFacet>(), vec!["doubled=2", "raw=1"]);
    assert_eq!(state.facet::<AtomicRanges>()[0].len(), 1);
}

#[test]
fn compartment_reconfiguration_toggles_readonly_and_preserves_history() {
    let ro_slot = Compartment::new();
    let tab_slot = Compartment::new();

    let state = EditorState::create(
        "hello",
        (
            history_plugin::history(50),
            ro_slot.of(read_only(true)),
            tab_slot.of(tab_size(2)),
        ),
    );

    assert!(*state.facet::<ReadOnly>());
    assert_eq!(*state.facet::<TabSize>(), 2);

    // Edits are blocked while read_only(true).
    let blocked = state.update(TransactionSpec::new().insert(5, "!")).unwrap();
    assert!(!blocked.doc_changed());
    assert_eq!(blocked.state().doc().to_string(), "hello");

    // Selection changes are still allowed while read_only(true).
    let moved = state.update(TransactionSpec::new().cursor(3)).unwrap();
    assert_eq!(moved.state().selection().main().head, 3);

    // Reconfigure read_only(false) and tab_size(8) dynamically.
    let reconf = moved
        .state()
        .update(
            TransactionSpec::new()
                .raw_effect(ro_slot.reconfigure(read_only(false)))
                .raw_effect(tab_slot.reconfigure(tab_size(8))),
        )
        .unwrap();
    assert!(reconf.reconfigured());
    let state = reconf.into_state();
    assert!(!*state.facet::<ReadOnly>());
    assert_eq!(*state.facet::<TabSize>(), 8);

    // Now edits work and history still records them.
    let state = state
        .update(TransactionSpec::new().insert(5, " world"))
        .unwrap()
        .into_state();
    assert_eq!(state.doc().to_string(), "hello world");
    assert_eq!(
        state.field::<history_plugin::HistoryField>().undo_depth(),
        1
    );

    // ReconfigureAll can swap the root tree while keeping HistoryField alive if re-included.
    let state = state
        .update(TransactionSpec::new().raw_effect(ReconfigureAll::effect((
            history_plugin::history(50),
            tab_size(4),
        ))))
        .unwrap()
        .into_state();
    assert_eq!(*state.facet::<TabSize>(), 4);
    assert_eq!(
        state.field::<history_plugin::HistoryField>().undo_depth(),
        1
    );
}

#[test]
fn transaction_filter_rewrite_and_extender_autoclose() {
    // Filter that strips newlines (single-line editor), plus extender that auto-closes '('.
    let single_line = transaction_filter(|tr| {
        if !tr.doc_changed() {
            return FilterResult::Allow;
        }
        let mut saw_newline = false;
        let mut cleaned_specs = Vec::new();
        tr.changes().iter_changes(|from_a, to_a, _, _, inserted| {
            if inserted.contains('\n') {
                saw_newline = true;
            }
            cleaned_specs.push(damirror_state::ChangeSpec::replace(
                from_a..to_a,
                inserted.replace('\n', " "),
            ));
        });
        if saw_newline {
            FilterResult::Replace(TransactionSpec::new().changes(cleaned_specs))
        } else {
            FilterResult::Allow
        }
    });

    let auto_close_paren = transaction_extender(|tr| {
        if tr.is_user_event("input.type") && tr.doc_changed() {
            let mut insert_pos = None;
            tr.changes().iter_changes(|_, _, _, to_b, inserted| {
                if inserted == "(" {
                    insert_pos = Some(to_b);
                }
            });
            if let Some(pos) = insert_pos {
                return Some(TransactionSpec::new().insert(pos, ")").cursor(pos));
            }
        }
        None
    });

    let state = EditorState::create("", (single_line, auto_close_paren));

    // Newline gets rewritten to space by TransactionFilter.
    let state = state
        .update(TransactionSpec::new().insert(0, "a\nb"))
        .unwrap()
        .into_state();
    assert_eq!(state.doc().to_string(), "a b");

    // Typing "(" triggers TransactionExtender to insert ")" and leave cursor between them!
    let state = state
        .update(
            TransactionSpec::new()
                .insert(3, "(")
                .user_event(UserEvent::input_type()),
        )
        .unwrap()
        .into_state();
    assert_eq!(state.doc().to_string(), "a b()");
    assert_eq!(state.selection().main().head, 4);
}

#[test]
fn transaction_filters_chain_and_never_bypass_read_only() {
    // Filter 1 rewrites "foo" -> "bar"; Filter 2 uppercases any replaced/incoming text;
    // Filter 3 rejects if the resulting doc contains "FORBIDDEN".
    let rewrite_foo = transaction_filter(|tr| {
        if !tr.doc_changed() {
            return FilterResult::Allow;
        }
        let mut specs = Vec::new();
        let mut changed = false;
        tr.changes().iter_changes(|from_a, to_a, _, _, ins| {
            if ins.contains("foo") {
                changed = true;
            }
            specs.push(damirror_state::ChangeSpec::replace(
                from_a..to_a,
                ins.replace("foo", "bar"),
            ));
        });
        if changed {
            FilterResult::Replace(TransactionSpec::new().changes(specs))
        } else {
            FilterResult::Allow
        }
    });

    let uppercase_all = transaction_filter(|tr| {
        if !tr.doc_changed() {
            return FilterResult::Allow;
        }
        let mut specs = Vec::new();
        let mut changed = false;
        tr.changes().iter_changes(|from_a, to_a, _, _, ins| {
            let up = ins.to_ascii_uppercase();
            if up != ins {
                changed = true;
            }
            specs.push(damirror_state::ChangeSpec::replace(from_a..to_a, up));
        });
        if changed {
            FilterResult::Replace(TransactionSpec::new().changes(specs))
        } else {
            FilterResult::Allow
        }
    });

    let block_forbidden = transaction_filter(|tr| {
        if tr.new_doc().to_string().contains("FORBIDDEN") {
            FilterResult::Reject
        } else {
            FilterResult::Allow
        }
    });

    let state = EditorState::create("", (rewrite_foo.clone(), uppercase_all, block_forbidden));

    // Filter 1 ("foo" -> "bar") chains into Filter 2 ("bar" -> "BAR") and passes Filter 3.
    let s1 = state
        .update(TransactionSpec::new().insert(0, "foo"))
        .unwrap()
        .into_state();
    assert_eq!(s1.doc().to_string(), "BAR");

    // Filter 1 ("foo" -> "bar") chains into Filter 2 ("forbidden" -> "FORBIDDEN"), then Filter 3 rejects!
    let s2 = state
        .update(TransactionSpec::new().insert(0, "foo forbidden"))
        .unwrap()
        .into_state();
    assert_eq!(s2.doc().to_string(), "");

    // Read-only MUST block edits even when a higher-precedence filter returns `Replace`
    // and even when a TransactionExtender tries to mutate the document!
    let mutating_extender = transaction_extender(|tr| {
        if !tr.doc_changed() {
            Some(TransactionSpec::new().insert(0, "injected"))
        } else {
            None
        }
    });
    let ro_state = EditorState::create(
        "locked",
        (
            rewrite_foo.with_precedence(Precedence::High),
            read_only(true),
            mutating_extender,
        ),
    );

    let after_replace_attempt = ro_state
        .update(TransactionSpec::new().insert(0, "foo"))
        .unwrap()
        .into_state();
    assert_eq!(after_replace_attempt.doc().to_string(), "locked");

    // Even a selection-only tx where an extender tries to inject text must not mutate a read-only doc.
    let after_extender_attempt = ro_state
        .update(TransactionSpec::new().cursor(3))
        .unwrap()
        .into_state();
    assert_eq!(after_extender_attempt.doc().to_string(), "locked");

    // Programmatic `filter(false)` can still update a read-only buffer (matching CodeMirror 6).
    let after_programmatic = ro_state
        .update(TransactionSpec::new().replace(0..6, "synced").filter(false))
        .unwrap()
        .into_state();
    assert_eq!(after_programmatic.doc().to_string(), "synced");
}

#[test]
fn multi_instance_state_field_keys_coexist_depend_and_provide_facets() {
    use damirror_state::StateFieldKey;

    struct ScoreFacet;
    impl Facet for ScoreFacet {
        type Input = usize;
        type Output = usize;
        fn combine(inputs: &[&usize]) -> usize {
            inputs.iter().copied().copied().sum()
        }
    }

    // Two completely independent state fields storing the EXACT SAME Rust type (`usize`).
    let key_a: StateFieldKey<usize> = StateFieldKey::new();
    let key_b: StateFieldKey<usize> = StateFieldKey::new();
    let key_sum: StateFieldKey<usize> = StateFieldKey::new();

    // Register `key_sum` BEFORE `key_a` and `key_b` to verify topological sorting!
    let state = EditorState::create(
        "hi",
        (
            key_sum
                .define(
                    move |st| *st.field_by_key(key_a) + *st.field_by_key(key_b),
                    move |_prev, tr| {
                        *tr.new_field_by_key(key_a).unwrap() + *tr.new_field_by_key(key_b).unwrap()
                    },
                )
                .depends_on_key(key_a)
                .depends_on_key(key_b),
            key_a
                .define(
                    |st| st.doc().len_bytes(),
                    |prev, tr| if tr.doc_changed() { prev + 10 } else { prev },
                )
                .provide::<ScoreFacet>(|v| *v),
            key_b
                .define(
                    |_| 100usize,
                    |prev, tr| {
                        if tr.selection_changed() {
                            prev + 1
                        } else {
                            prev
                        }
                    },
                )
                .provide::<ScoreFacet>(|v| *v),
        ),
    );

    assert_eq!(*state.field_by_key(key_a), 2);
    assert_eq!(*state.field_by_key(key_b), 100);
    assert_eq!(*state.field_by_key(key_sum), 102);
    assert_eq!(*state.facet::<ScoreFacet>(), 102);

    let next = state
        .update(TransactionSpec::new().insert(2, "!").cursor(3))
        .unwrap()
        .into_state();
    assert_eq!(*next.field_by_key(key_a), 12);
    assert_eq!(*next.field_by_key(key_b), 101);
    assert_eq!(*next.field_by_key(key_sum), 113);
    assert_eq!(*next.facet::<ScoreFacet>(), 113);
}

#[test]
fn view_data_preserves_precedence_order_for_damirror_view() {
    #[derive(Debug, PartialEq, Eq)]
    struct DummyViewPlugin(&'static str);

    let state = EditorState::create(
        "",
        (
            Extension::view_data(DummyViewPlugin("default")),
            Extension::view_data(DummyViewPlugin("high")).with_precedence(Precedence::High),
            Extension::view_data(Arc::new(42usize)),
        ),
    );

    let plugins: Vec<&str> = state.view_data::<DummyViewPlugin>().map(|p| p.0).collect();
    assert_eq!(plugins, vec!["high", "default"]);
}

#[test]
fn compartment_adds_and_removes_state_fields_dynamically() {
    struct CharCountField;
    impl StateField for CharCountField {
        type Value = usize;
        fn create(&self, state: &EditorState) -> usize {
            state.doc().len_chars()
        }
        fn update(&self, _value: usize, tr: &Transaction) -> usize {
            tr.new_doc().len_chars()
        }
    }

    struct MetricFacet;
    impl Facet for MetricFacet {
        type Input = usize;
        type Output = Option<usize>;
        fn combine(inputs: &[&usize]) -> Option<usize> {
            inputs.first().copied().copied()
        }
    }

    let slot = Compartment::new();
    let state = EditorState::create("hello 😀", slot.of(()));
    assert!(state.try_field::<CharCountField>().is_none());
    assert_eq!(*state.facet::<MetricFacet>(), None);

    // Dynamically add CharCountField via Compartment::reconfigure.
    let state = state
        .update(TransactionSpec::new().raw_effect(
            slot.reconfigure(StateFieldExt::new(CharCountField).provide::<MetricFacet>(|&n| n)),
        ))
        .unwrap()
        .into_state();
    assert_eq!(*state.field::<CharCountField>(), 7);
    assert_eq!(*state.facet::<MetricFacet>(), Some(7));

    // Subsequent edit updates the dynamically added field and facet.
    let state = state
        .update(TransactionSpec::new().insert(0, "!"))
        .unwrap()
        .into_state();
    assert_eq!(*state.field::<CharCountField>(), 8);
    assert_eq!(*state.facet::<MetricFacet>(), Some(8));

    // Dynamically remove it again.
    let state = state
        .update(TransactionSpec::new().raw_effect(slot.reconfigure(())))
        .unwrap()
        .into_state();
    assert!(state.try_field::<CharCountField>().is_none());
    assert_eq!(*state.facet::<MetricFacet>(), None);
}

#[test]
fn readonly_precedence_override_allows_edits() {
    let state = EditorState::create(
        "abc",
        (
            read_only(true).with_precedence(Precedence::Low),
            read_only(false).with_precedence(Precedence::High),
        ),
    );
    assert!(!*state.facet::<ReadOnly>());

    let state = state
        .update(TransactionSpec::new().insert(3, "d"))
        .unwrap()
        .into_state();
    assert_eq!(state.doc().to_string(), "abcd");
}

#[test]
fn multi_cursor_edit_and_undo_roundtrip() {
    let init_sel = EditorSelection::create(
        [
            damirror_state::SelectionRange::range(0, 3),
            damirror_state::SelectionRange::range(4, 7),
        ],
        0,
    );
    let state =
        EditorState::create_with_selection("foo bar baz", init_sel, history_plugin::history(10));

    let tr = state
        .update(
            TransactionSpec::new()
                .replace(0..3, "FOO!")
                .replace(4..7, "BAR?"),
        )
        .unwrap();
    let state = tr.into_state();
    assert_eq!(state.doc().to_string(), "FOO! BAR? baz");

    let undone = history_plugin::undo(&state).unwrap().into_state();
    assert_eq!(undone.doc().to_string(), "foo bar baz");
    assert_eq!(undone.selection().ranges().len(), 2);
}
