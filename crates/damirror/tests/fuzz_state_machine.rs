//! Deterministic state-machine fuzzing, invariant checks, and targeted bug
//! reproducers across `damirror-state`, `damirror-view`, and all 5 official
//! plugins.
//!
//! Runs on stable Rust with zero external dependencies and prints the exact
//! seed on failure so every bug is 100% reproducible.

use damirror::view::cursor::{next_word_boundary, prev_word_boundary, word_range_at};
use damirror::{
    AddToHistory, Assoc, ChangeError, ChangeSet, ChangeSpec, Compartment, CompletionField,
    CompletionOption, CompletionResult, Diagnostic, EditorSelection, EditorState, Facet, FoldAll,
    FoldAtLine, FoldField, FoldRange, FoldService, HighlightTag, LintField, MapMode, RangeEntry,
    RangeSet, RustTokenizer, SearchField, SearchQuery, SelectionRange, SetDiagnostics,
    SetSearchQuery, StateField, StateFieldExt, SyntaxField, SyntaxProvider, SyntaxTree,
    SyntaxTreeField, Text, Token, Transaction, TransactionSpec, TypstTokenizer, UnfoldAll,
    UserEvent, accept_completion_spec, async_language, auto_indent, autocomplete_ext,
    close_brackets, code_folding, comment_tokens, completion_source_fn, copy_line_up_spec,
    delete_backward_spec, delete_line_backward_spec, delete_word_backward_spec, facet_from_field,
    facet_of, find_all_matches, find_matching_bracket, fold_field, fold_service, history, lint_ext,
    linter_fn, move_line_down_spec, move_line_up_spec, next_diagnostic_spec,
    previous_diagnostic_spec, read_only, redo_spec, replace_next_spec, rust_language, search_ext,
    select_next_occurrence_spec, set_completions_spec, set_diagnostics_spec, set_syntax_spec,
    toggle_line_comment_spec, typst_language, undo_spec,
};

// ---------------------------------------------------------------------------
// Deterministic PRNG (SplitMix64)
// ---------------------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn range(&mut self, upper: usize) -> usize {
        if upper == 0 {
            return 0;
        }
        (self.next_u64() as usize) % upper
    }

    fn gen_bool(&mut self, num: u64, den: u64) -> bool {
        (self.next_u64() % den) < num
    }

    fn pick<'a, T>(&mut self, slice: &'a [T]) -> &'a T {
        &slice[self.range(slice.len())]
    }
}

const FRAGMENTS: &[&str] = &[
    "fn foo() {\n    let x = 1;\n}\n",
    "if a {\n    b();\n} else {\n    c();\n}\n",
    "café 日本語 🦀 👨‍👩‍👧‍👦 e\u{0301}",
    "line1\r\nline2\r\nline3\r\n",
    "alpha\u{2028}beta\u{2029}gamma\u{0085}delta",
    "\u{2003}\u{3000}indented_unicode",
    "\"quoted\" 'a' '\\'' '\\u{1F600}' #[doc = \"]\"]",
    "$x + y$",
    "$",
    "#[",
    "'\\",
    "<label",
    "```rust\nfn x() { }\n```\n",
    "}",
    "{",
    "(",
    ")",
    "\"",
    "\n",
    "\r\n",
    " ",
    "",
];

fn random_char_boundary(doc: &Text, rng: &mut Rng) -> usize {
    let len = doc.len_bytes();
    if len == 0 {
        return 0;
    }
    let mut pos = rng.range(len + 1);
    while pos > 0 && !doc.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

fn assert_state_invariants(state: &EditorState, ctx: &str) {
    let doc = state.doc();
    let len = doc.len_bytes();

    // 1. Every selection range must be within bounds and on valid UTF-8 boundaries.
    for (idx, r) in state.selection().ranges().iter().enumerate() {
        assert!(
            r.anchor <= len && r.head <= len,
            "[{ctx}] selection[{idx}] out of bounds: {r:?} (doc len {len})"
        );
        assert!(
            doc.is_char_boundary(r.anchor),
            "[{ctx}] selection[{idx}].anchor={} not a char boundary (doc len {len})",
            r.anchor
        );
        assert!(
            doc.is_char_boundary(r.head),
            "[{ctx}] selection[{idx}].head={} not a char boundary (doc len {len})",
            r.head
        );
    }

    // 2. Sampled line_info / line_text / line_of_byte agreement.
    let n_lines = doc.len_lines();
    assert!(n_lines >= 1, "[{ctx}] doc must have at least 1 line");
    let step = (n_lines / 16).max(1);
    for line in (0..n_lines).step_by(step) {
        let info = doc.line_info(line);
        let text = doc.line_text(line);
        assert_eq!(
            info.to - info.from,
            text.len(),
            "[{ctx}] line {line}: info.to-info.from ({}) != line_text.len() ({}) for {:?}",
            info.to - info.from,
            text.len(),
            text
        );
        assert!(info.from <= info.to && info.to <= info.to_with_newline);
        assert_eq!(doc.line_of_byte(info.from), line);
        assert_eq!(doc.line_of_byte(info.to), line);
    }
}

// ===========================================================================
// 1. Targeted P0 Bug Reproducers (State & Plugins)
// ===========================================================================

/// P0 #2: Multiple `TransactionExtender`s (`close_brackets` + `auto_indent`)
/// must run sequentially so the second extender sees the first extender's edits
/// instead of applying stale offsets that fail with `OutOfBounds` or corrupt text.
#[test]
fn repro_p0_extenders_close_brackets_and_auto_indent_on_closing_brace() {
    let doc = "fn main() {\n    \n}";
    let cursor = "fn main() {\n    ".len();
    let state = EditorState::create_with_selection(
        doc,
        EditorSelection::cursor(cursor),
        (close_brackets(), auto_indent()),
    );
    // Typing `}` at the end of an indented line triggers BOTH `close_brackets`
    // (or skip-over when next char is `}`) and `auto_indent` (dedenting the line).
    // Also test right at EOF where `OutOfBounds` happens immediately:
    let eof_doc = "fn main() {\n    ";
    let eof_state = EditorState::create_with_selection(
        eof_doc,
        EditorSelection::cursor(eof_doc.len()),
        (close_brackets(), auto_indent()),
    );
    let tr = eof_state
        .update(
            TransactionSpec::new()
                .insert(eof_doc.len(), "}")
                .cursor(eof_doc.len() + 1)
                .user_event(UserEvent::input_type()),
        )
        .expect("typing `}` with close_brackets + auto_indent must not fail");
    let next = tr.into_state();
    assert_eq!(
        next.doc().to_string(),
        "fn main() {\n}",
        "closing brace must dedent cleanly once without double-dedent or corruption"
    );

    // And when a second extender inserts after a first extender already edited the doc:
    let _ = state
        .update(
            TransactionSpec::new()
                .insert(cursor, "}")
                .cursor(cursor + 1)
                .user_event(UserEvent::input_type()),
        )
        .expect("must not fail with stale offsets");

    // Direct two-extender collision test at EOF:
    let ext1 = damirror::transaction_extender(|tr| {
        if tr.doc_changed() {
            let end = tr.new_doc().len_bytes();
            Some(TransactionSpec::new().insert(end, "A"))
        } else {
            None
        }
    });
    let ext2 = damirror::transaction_extender(|tr| {
        if tr.doc_changed() {
            let end = tr.new_doc().len_bytes();
            Some(TransactionSpec::new().insert(end, "B"))
        } else {
            None
        }
    });
    let st = EditorState::create("x", (ext1, ext2));
    let next = st
        .update(TransactionSpec::new().insert(1, "y"))
        .expect("two extenders appending at EOF must chain cleanly")
        .into_state();
    assert_eq!(
        next.doc().to_string(),
        "xyAB",
        "second extender must see first extender's edit and append at updated EOF"
    );
}

/// P0 #5: Reconfiguring an outer `Compartment` that wraps an inner `Compartment`
/// must take effect instead of being overridden by the old cached inner default.
#[test]
fn repro_p0_nested_compartment_reconfigure() {
    struct TagFacet;
    impl Facet for TagFacet {
        type Input = &'static str;
        type Output = Vec<&'static str>;
        fn combine(inputs: &[&&'static str]) -> Vec<&'static str> {
            inputs.iter().map(|s| **s).collect()
        }
    }

    let outer = Compartment::new();
    let inner = Compartment::new();

    let state = EditorState::create("", outer.of(inner.of(facet_of::<TagFacet>("v1"))));
    assert_eq!(*state.facet::<TagFacet>(), vec!["v1"]);

    // Reconfigure the outer compartment to install a new default for the inner compartment.
    let state = state
        .update(
            TransactionSpec::new().effect(outer.reconfigure(inner.of(facet_of::<TagFacet>("v2")))),
        )
        .unwrap()
        .into_state();

    assert_eq!(
        *state.facet::<TagFacet>(),
        vec!["v2"],
        "reconfiguring an outer compartment with a new inner default must update the facet"
    );
}

/// P0 #6: `Transaction::facet::<F>()` must include dynamic `FacetProvider` inputs
/// from already-updated `StateField`s both during reconfiguration and normal edits.
#[test]
fn repro_p0_transaction_facet_dynamic_providers() {
    struct DynFacet;
    impl Facet for DynFacet {
        type Input = usize;
        type Output = usize;
        fn combine(inputs: &[&usize]) -> usize {
            inputs.iter().map(|v| **v).sum()
        }
    }

    struct ProducerField;
    impl StateField for ProducerField {
        type Value = usize;
        fn create(&self, state: &EditorState) -> usize {
            state.doc().len_bytes()
        }
        fn update(&self, _value: usize, tr: &Transaction) -> usize {
            tr.new_doc().len_bytes()
        }
    }

    struct ConsumerField;
    impl StateField for ConsumerField {
        type Value = usize;
        fn create(&self, state: &EditorState) -> usize {
            *state.facet::<DynFacet>()
        }
        fn update(&self, _value: usize, tr: &Transaction) -> usize {
            *tr.facet::<DynFacet>()
        }
    }

    let comp = Compartment::new();
    let state = EditorState::create(
        "ab",
        (
            StateFieldExt::new(ProducerField),
            facet_from_field::<ProducerField, DynFacet>(|v| *v),
            comp.of(facet_of::<DynFacet>(10)),
            StateFieldExt::new(ConsumerField).depends_on::<ProducerField>(),
        ),
    );
    assert_eq!(*state.field::<ConsumerField>(), 12);

    // 1) Normal edit: ProducerField updates to 5, ConsumerField calls tr.facet::<DynFacet>().
    let state = state
        .update(TransactionSpec::new().insert(2, "cde"))
        .unwrap()
        .into_state();
    assert_eq!(
        *state.field::<ConsumerField>(),
        15,
        "tr.facet() on normal update must reflect updated dynamic FacetProvider"
    );

    // 2) Reconfigure compartment: static input changes 10 -> 100 while dynamic input is 5.
    let state = state
        .update(TransactionSpec::new().effect(comp.reconfigure(facet_of::<DynFacet>(100))))
        .unwrap()
        .into_state();
    assert_eq!(
        *state.field::<ConsumerField>(),
        105,
        "tr.facet() during reconfiguration must include dynamic FacetProvider inputs"
    );
}

/// P0 #8a: `ChangeSet::compose` must return `Err(ChangeError::NotCharBoundary)`
/// instead of panicking when the second changeset splits a multi-byte char inserted by the first.
#[test]
fn repro_p0_changeset_compose_mid_utf8_returns_error() {
    let a = ChangeSet::from_specs(0, [ChangeSpec::insert(0, "🦀")]).unwrap();
    // "🦀" is 4 bytes; deleting byte 1..3 OR 0..2 is mid-UTF-8.
    for bad in [1..3, 0..2] {
        let b = ChangeSet::from_specs(4, [ChangeSpec::delete(bad.clone())]).unwrap();
        let res = a.compose(&b);
        assert!(
            matches!(res, Err(ChangeError::NotCharBoundary { .. })),
            "composing mid-UTF-8 deletion {bad:?} over inserted text must return Err(NotCharBoundary), got {res:?}"
        );
    }
}

/// P0 #8b: `ChangeDesc::map_pos_opt` with `MapMode::TrackAfter` must return `None`
/// when a deletion touches the right side of `pos`, even with `Assoc::Before`.
#[test]
fn repro_p0_map_pos_opt_track_after_assoc_before() {
    // Delete bytes 2..5 from "abcdef" (length 6).
    let cs = ChangeSet::from_specs(6, [ChangeSpec::delete(2..5)]).unwrap();
    let desc = cs.desc();
    // At pos = 2, the text immediately *after* pos (bytes 2..5) was deleted.
    assert_eq!(
        desc.map_pos_opt(2, Assoc::Before, MapMode::TrackAfter),
        None,
        "TrackAfter must return None at deletion start even when assoc == Assoc::Before"
    );
    // At pos = 5, the text immediately *before* pos (bytes 2..5) was deleted.
    assert_eq!(
        desc.map_pos_opt(5, Assoc::After, MapMode::TrackBefore),
        None,
        "TrackBefore must return None at deletion end even when assoc == Assoc::After"
    );
}

/// P0 #8c: `Text::line_info` must agree with `ropey` and `line_text` on Unicode
/// line separators (`\u{2028}`, `\u{2029}`, `\u{0085}`, `\u{000B}`, `\u{000C}`).
#[test]
fn repro_p0_unicode_line_separators_line_info() {
    for sep in ["\u{2028}", "\u{2029}", "\u{0085}", "\u{000B}", "\u{000C}"] {
        let src = format!("hello{sep}world");
        let doc = Text::from(src.as_str());
        for i in 0..doc.len_lines() {
            let info = doc.line_info(i);
            let text = doc.line_text(i);
            assert_eq!(
                info.to - info.from,
                text.len(),
                "sep {:?} line {i}: info.to-info.from ({}) != line_text.len() ({}) for {:?}",
                sep,
                info.to - info.from,
                text.len(),
                text
            );
            assert!(
                !text.contains(sep),
                "line_text({i}) must strip Unicode line separator {:?}, got {:?}",
                sep,
                text
            );
        }
    }
}

/// P0 #11: `TypstTokenizer` must not panic when `$` is the final byte of the file.
#[test]
fn repro_p0_typst_trailing_dollar_no_panic() {
    for src in ["$", "hello $", "a + $"] {
        let doc = Text::from(src);
        let tokens = TypstTokenizer.tokenize(&doc);
        for t in tokens {
            assert!(t.range.start <= t.range.end && t.range.end <= doc.len_bytes());
        }
    }
}

/// P0 #12: `find_matching_bracket` / `prev_char_before` must not panic on CRLF files.
#[test]
fn repro_p0_brackets_crlf_no_panic() {
    let doc = Text::from("fn a() {\r\n    1\r\n}\r\n");
    for pos in 0..=doc.len_bytes() {
        if doc.is_char_boundary(pos) {
            let _ = find_matching_bracket(&doc, pos);
        }
    }
}

/// P0 #14: `HistoryField` must survive `AddToHistory(false)` edits without
/// breaking subsequent `Undo` / `Redo` with `ChangeError::LengthMismatch`.
#[test]
fn repro_p0_history_survives_add_to_history_false() {
    let state = EditorState::create("hello", history());
    // 1. User types " world" (recorded in history).
    let state = state
        .update(
            TransactionSpec::new()
                .insert(5, " world")
                .cursor(11)
                .user_event(UserEvent::input_type()),
        )
        .unwrap()
        .into_state();
    assert_eq!(state.doc().to_string(), "hello world");

    // 2. Programmatic / collaborative edit with `AddToHistory(false)`.
    let state = state
        .update(
            TransactionSpec::new()
                .insert(0, "PREFIX ")
                .annotation(AddToHistory(false)),
        )
        .unwrap()
        .into_state();
    assert_eq!(state.doc().to_string(), "PREFIX hello world");

    // 3. User presses Undo -> must succeed and never fail with LengthMismatch!
    if let Some(spec) = undo_spec(&state) {
        let undone = state
            .update(spec)
            .expect("undo after AddToHistory(false) must not fail with LengthMismatch")
            .into_state();
        assert_eq!(
            undone.doc().to_string(),
            "PREFIX hello",
            "undo should revert the user's edit while preserving the non-history prefix"
        );
        // 4. Redo should also work cleanly!
        if let Some(redo) = redo_spec(&undone) {
            let redone = undone
                .update(redo)
                .expect("redo after mapped undo must succeed")
                .into_state();
            assert_eq!(redone.doc().to_string(), "PREFIX hello world");
        }
    } else {
        panic!(
            "undo_spec should remain available after a non-overlapping AddToHistory(false) edit"
        );
    }
}

/// P0 #15: `move_line_up_spec` and `copy_line_up_spec` must handle CRLF
/// without landing mid-UTF-8 and must preserve/operate on multi-cursor selections.
#[test]
fn repro_p0_move_copy_line_crlf_and_multicursor() {
    // CRLF test with multi-byte emoji right at start of line 1:
    let doc = "alpha\r\n🦀beta\r\ngamma";
    let crab_pos = doc.find('🦀').unwrap();
    let st = EditorState::create_with_selection(doc, EditorSelection::cursor(crab_pos), ());

    if let Some(spec) = move_line_up_spec(&st) {
        let next = st
            .update(spec)
            .expect("move_line_up on CRLF must succeed")
            .into_state();
        assert_state_invariants(&next, "move_line_up CRLF");
        assert!(
            next.doc().to_string().starts_with("🦀beta"),
            "🦀beta line should move to line 0, got {:?}",
            next.doc().to_string()
        );
    }

    let spec = copy_line_up_spec(&st);
    let next = st
        .update(spec)
        .expect("copy_line_up on CRLF must succeed")
        .into_state();
    assert_state_invariants(&next, "copy_line_up CRLF");

    // Multi-cursor test: two cursors on lines 1 and 3.
    let mc_doc = "L0\nL1\nL2\nL3";
    let sel = EditorSelection::create(
        vec![SelectionRange::cursor(3), SelectionRange::cursor(9)],
        0,
    );
    let mc = EditorState::create_with_selection(mc_doc, sel, ());
    let next = mc
        .update(move_line_up_spec(&mc).unwrap())
        .unwrap()
        .into_state();
    assert_eq!(
        next.selection().ranges().len(),
        2,
        "move_line_up must preserve multiple cursors"
    );
    assert_eq!(next.doc().to_string(), "L1\nL0\nL3\nL2");
}

/// P0 #16: `previous_diagnostic_spec` (`Shift-F8`) must step backwards through
/// all diagnostics instead of looping infinitely on the currently selected one.
#[test]
fn repro_p0_previous_diagnostic_does_not_loop() {
    let state = EditorState::create("aaa bbb ccc", lint_ext());
    let state = state
        .update(set_diagnostics_spec([
            Diagnostic::error(0..3, "first"),
            Diagnostic::error(4..7, "second"),
            Diagnostic::error(8..11, "third"),
        ]))
        .unwrap()
        .into_state();

    // Jump forward to diagnostic 2 ("ccc": 8..11).
    let state = state
        .update(TransactionSpec::new().selection(EditorSelection::single(8, 11)))
        .unwrap()
        .into_state();

    // Press Shift-F8 -> must go to "bbb" (4..7), NOT loop on 8..11!
    let state = state
        .update(previous_diagnostic_spec(&state).unwrap())
        .unwrap()
        .into_state();
    assert_eq!(
        state.selection().main().as_range(),
        4..7,
        "first Shift-F8 from 8..11 must land on 4..7"
    );

    // Press Shift-F8 again -> must go to "aaa" (0..3)!
    let state = state
        .update(previous_diagnostic_spec(&state).unwrap())
        .unwrap()
        .into_state();
    assert_eq!(
        state.selection().main().as_range(),
        0..3,
        "second Shift-F8 from 4..7 must land on 0..3"
    );

    // Press Shift-F8 again -> must wrap around to "ccc" (8..11)!
    let state = state
        .update(previous_diagnostic_spec(&state).unwrap())
        .unwrap()
        .into_state();
    assert_eq!(
        state.selection().main().as_range(),
        8..11,
        "third Shift-F8 from 0..3 must wrap to 8..11"
    );
}

/// P0 #17: Async `SetCompletions` at an empty prefix (`foo.|`) must NOT duplicate
/// typed characters (`foo.ppush`), must survive unrelated sync sources, and
/// Backspace must restore filtered-out options.
#[test]
fn repro_p0_async_completions_empty_prefix_and_backspace() {
    let sync_other = completion_source_fn(|_| None);
    let state = EditorState::create_with_selection(
        "foo.",
        EditorSelection::cursor(4),
        (autocomplete_ext(), sync_other),
    );

    // LSP pushes completions anchored at byte 4 (`foo.|`).
    let state = state
        .update(set_completions_spec(CompletionResult {
            from: 4,
            to: 4,
            options: vec![
                CompletionOption::new("push"),
                CompletionOption::new("pop"),
                CompletionOption::new("len"),
            ],
        }))
        .unwrap()
        .into_state();
    assert_eq!(
        state
            .field::<CompletionField>()
            .active
            .as_ref()
            .unwrap()
            .options
            .len(),
        3
    );

    // User types 'p' -> should filter to ["push", "pop"] and anchor must STAY at 4!
    let state = state
        .update(
            TransactionSpec::new()
                .insert(4, "p")
                .cursor(5)
                .user_event(UserEvent::input_type()),
        )
        .unwrap()
        .into_state();
    let active = state
        .field::<CompletionField>()
        .active
        .as_ref()
        .expect("async completion menu must stay open while typing prefix");
    assert_eq!(
        active.from, 4,
        "anchor `from` must stay at 4, not shift after typed 'p'"
    );
    assert_eq!(active.options.len(), 2);

    // User types 'u' -> filters to ["push"], then presses Backspace -> restores ["push", "pop"]!
    let state = state
        .update(
            TransactionSpec::new()
                .insert(5, "u")
                .cursor(6)
                .user_event(UserEvent::input_type()),
        )
        .unwrap()
        .into_state();
    assert_eq!(
        state
            .field::<CompletionField>()
            .active
            .as_ref()
            .unwrap()
            .options
            .len(),
        1
    );

    let state = state
        .update(
            TransactionSpec::new()
                .delete(5..6)
                .cursor(5)
                .user_event(UserEvent::delete_backward()),
        )
        .unwrap()
        .into_state();
    assert_eq!(
        state
            .field::<CompletionField>()
            .active
            .as_ref()
            .unwrap()
            .options
            .len(),
        2,
        "Backspace must restore options filtered out by the deleted character"
    );

    // Accepting "push" must produce "foo.push", NOT "foo.ppush"!
    let accepted = state
        .update(accept_completion_spec(&state, None).unwrap())
        .unwrap()
        .into_state();
    assert_eq!(accepted.doc().to_string(), "foo.push");
}

/// P0 #18: `FoldField::update` must read `tr.facet::<FoldServiceFacet>()`
/// so swapping a `FoldService` via `Compartment` takes effect on the same tx.
#[test]
fn repro_p0_fold_field_compartment_swap() {
    struct CustomFold;
    impl FoldService for CustomFold {
        fn foldable_range(&self, _doc: &Text, line: usize) -> Option<FoldRange> {
            (line == 0).then_some(FoldRange {
                start_line: 0,
                end_line: 2,
            })
        }
    }

    let comp = Compartment::new();
    let state = EditorState::create("line0\nline1\nline2\n", (fold_field(), comp.of(())));

    // Swap in CustomFold AND dispatch FoldAtLine(0) in the exact same transaction.
    let state = state
        .update(
            TransactionSpec::new()
                .effect(comp.reconfigure(fold_service(CustomFold)))
                .effect(FoldAtLine(0)),
        )
        .unwrap()
        .into_state();

    assert!(
        state.field::<FoldField>().is_folded_at(0),
        "FoldAtLine(0) in the same tx as Compartment::reconfigure must see the new FoldService"
    );
}

// ===========================================================================
// 2. Targeted P2 Bug Reproducers (Plugins)
// ===========================================================================

/// P2: Multi-cursor `delete_word_backward` / `delete_line_backward` / `delete_backward`
/// must not fail on overlapping deletes, and `toggle_line_comment_spec` must not
/// panic on multi-byte Unicode whitespace.
#[test]
fn repro_p2_commands_multicursor_delete_and_unicode_comment() {
    // Two cursors inside the same word "hello" -> delete_word_backward overlaps.
    let sel = EditorSelection::create(
        vec![SelectionRange::cursor(2), SelectionRange::cursor(4)],
        0,
    );
    let st = EditorState::create_with_selection("hello world", sel, ());
    let next = st
        .update(delete_word_backward_spec(&st))
        .expect("overlapping multi-cursor delete_word_backward must merge cleanly")
        .into_state();
    assert_eq!(next.doc().to_string(), "o world");

    let sel2 = EditorSelection::create(
        vec![SelectionRange::cursor(3), SelectionRange::cursor(5)],
        0,
    );
    let st2 = EditorState::create_with_selection("hello world", sel2, ());
    let next2 = st2
        .update(delete_line_backward_spec(&st2))
        .expect("overlapping multi-cursor delete_line_backward must merge cleanly")
        .into_state();
    assert_eq!(next2.doc().to_string(), " world");

    // Multi-byte Unicode whitespace before code (em-space U+2003 is 3 bytes).
    let st3 = EditorState::create_with_selection(
        "\u{2003}let x = 1;",
        EditorSelection::cursor(0),
        comment_tokens("//"),
    );
    let next3 = st3
        .update(toggle_line_comment_spec(&st3))
        .expect("toggle_line_comment must not panic on multi-byte Unicode whitespace")
        .into_state();
    assert_eq!(next3.doc().to_string(), "\u{2003}// let x = 1;");
}

/// P2: Whole-word search must find later occurrences when an earlier case-sensitive
/// substring match fails the word-boundary check, and `replace_next_spec` must NOT
/// emit `UserEvent::input_type()` (which triggers autocomplete / auto-indent).
#[test]
fn repro_p2_search_whole_word_and_replace_event() {
    // "foobar foo": at offset 0 "foo" is NOT a whole word; at offset 7 "foo" IS.
    // Even trickier: "foofoo foo" where substring starts inside previous failed match:
    let doc = Text::from("afoo_foo foo");
    let query = SearchQuery::new("foo")
        .case_sensitive(true)
        .whole_word(true);
    let matches = find_all_matches(&doc, &query);
    assert_eq!(matches, vec![9..12], "whole-word match must not be skipped");

    // Overlapping substring case: "a_a" in "aa_a a_a"
    let doc2 = Text::from("aa_a a_a");
    let q2 = SearchQuery::new("a_a")
        .case_sensitive(true)
        .whole_word(true);
    assert_eq!(find_all_matches(&doc2, &q2), vec![5..8]);

    // Replace should NOT use `input_type()` (otherwise `close_brackets` wraps replacement!).
    let state = EditorState::create_with_selection(
        "foo",
        EditorSelection::single(0, 3),
        (search_ext(), close_brackets()),
    );
    let state = state
        .update(
            TransactionSpec::new()
                .effect(damirror::OpenSearch(None))
                .effect(SetSearchQuery(SearchQuery::new("foo").with_replace("("))),
        )
        .unwrap()
        .into_state();
    let replaced = state
        .update(replace_next_spec(&state).unwrap())
        .unwrap()
        .into_state();
    assert_eq!(
        replaced.doc().to_string(),
        "(",
        "replace_next must not trigger close_brackets via input_type()"
    );
}

/// P2: Deleted pushed diagnostics must be pruned (not collapsed into 0-width ghost
/// squiggles), and `LintState::diagnostics_in_range` must not bleed onto next line.
#[test]
fn repro_p2_lint_deleted_diagnostic_pruned() {
    let state = EditorState::create("let bad = 1;\nlet ok = 2;", lint_ext());
    let state = state
        .update(set_diagnostics_spec([Diagnostic::error(4..7, "bad name")]))
        .unwrap()
        .into_state();
    assert_eq!(state.field::<LintField>().diagnostics().len(), 1);

    // Delete the entire word "bad" (4..7).
    let state = state
        .update(TransactionSpec::new().delete(4..7))
        .unwrap()
        .into_state();
    assert!(
        state.field::<LintField>().diagnostics().is_empty(),
        "a pushed diagnostic whose entire span was deleted must be pruned, not kept as a 0-width ghost"
    );
}

/// P2: Folding must not swallow text typed right after a fold (`span.to`),
/// must not merge `if {} else {}` into a single fold, and `fold_all` must move
/// cursors out of folded interiors.
#[test]
fn repro_p2_folding_boundaries_if_else_and_cursor_safety() {
    // 1. Typing immediately at `span.to` must appear AFTER the fold, not inside it.
    let doc = "fn a() {\n    1;\n}\nnext";
    let state = EditorState::create(doc, code_folding());
    let state = state
        .update(TransactionSpec::new().effect(FoldAtLine(0)))
        .unwrap()
        .into_state();
    let fold_end = state.field::<FoldField>().spans()[0].to;
    let state = state
        .update(TransactionSpec::new().insert(fold_end, "X"))
        .unwrap()
        .into_state();
    assert_eq!(
        state.field::<FoldField>().spans()[0].to,
        fold_end,
        "inserting at fold span.to must not expand the fold to swallow the new text"
    );

    // 2. `if cond {\n    a();\n} else {\n    b();\n}` should fold `if` to line 2, not line 4!
    let if_else = "if cond {\n    a();\n} else {\n    b();\n}";
    let if_state = EditorState::create(if_else, code_folding());
    let r = damirror::foldable_range(&if_state, 0).expect("line 0 foldable");
    assert_eq!(
        r.end_line, 2,
        "folding `if {{ ... }} else {{ ... }}` should end at `}} else {{` (line 2), not merge both blocks"
    );

    // 3. `fold_all` must move a cursor that was inside the folded body out of the hidden range.
    let inner_pos = doc.find("1;").unwrap();
    let c_state =
        EditorState::create_with_selection(doc, EditorSelection::cursor(inner_pos), code_folding());
    let folded = c_state
        .update(TransactionSpec::new().effect(FoldAll))
        .unwrap()
        .into_state();
    let head = folded.selection().main().head;
    for span in folded.field::<FoldField>().spans() {
        assert!(
            !(head > span.from && head < span.to),
            "FoldAll must not leave cursor trapped inside folded span {span:?} (head={head})"
        );
    }
}

/// P2: `async_language()` must not wipe cached `SyntaxField` / `SyntaxTreeField`
/// when an unrelated `Compartment` reconfigures!
#[test]
fn repro_p2_async_language_survives_unrelated_compartment_swap() {
    let unrelated = Compartment::new();
    let state = EditorState::create("fn main() {}", (async_language(), unrelated.of(())));
    let tokens = vec![Token::new(0..2, HighlightTag::Keyword)];
    let tree = SyntaxTree::from_tokens_and_delimiters(state.doc(), &tokens);
    let state = state
        .update(set_syntax_spec(tokens, Some(tree)))
        .unwrap()
        .into_state();
    assert_eq!(state.field::<SyntaxField>().len(), 1);

    // Reconfigure an unrelated compartment (e.g. theme or read_only).
    let state = state
        .update(TransactionSpec::new().effect(unrelated.reconfigure(read_only(false))))
        .unwrap()
        .into_state();
    assert_eq!(
        state.field::<SyntaxField>().len(),
        1,
        "unrelated Compartment reconfiguration must not wipe async_language syntax tokens"
    );
    assert!(
        !state.field::<SyntaxTreeField>().is_empty(),
        "unrelated Compartment reconfiguration must not wipe async_language syntax tree"
    );
}

/// P2: `RustTokenizer` must handle escaped char literals (`'\''`), unicode escapes
/// (`'\u{1F600}'`), and `]` inside strings within attributes (`#[doc = "]"]`).
#[test]
fn repro_p2_rust_tokenizer_char_literals_and_attr_strings() {
    let doc = Text::from("let a = '\\''; let b = '\\u{1F600}'; #[doc = \"]\"] fn f() {}");
    let tokens = RustTokenizer.tokenize(&doc);
    let fn_pos = doc.to_string().find("fn f").unwrap();
    assert!(
        tokens
            .iter()
            .any(|t| t.range == (fn_pos..fn_pos + 2) && t.tag == HighlightTag::Keyword),
        "fn keyword after escaped char literals and #[doc = \"]\"] must be tokenized as Keyword; tokens={tokens:?}"
    );
}

/// P2: `}` inside a `CodeFence` must NOT prematurely pop an enclosing `BraceBlock`
/// in `SyntaxTree::from_tokens_and_delimiters`.
#[test]
fn repro_p2_tree_code_fence_does_not_pop_outer_brace() {
    let src = "{\n```rust\n}\n```\n}";
    let doc = Text::from(src);
    let tree = SyntaxTree::from_tokens_and_delimiters(&doc, &[]);
    let root = tree.root().unwrap();
    let brace = tree
        .children(root.id)
        .find(|n| n.kind.as_ref() == "BraceBlock")
        .expect("outer BraceBlock must exist");
    assert_eq!(
        brace.range,
        0..src.len(),
        "outer BraceBlock must close at the final `}}`, not inside the fenced code block"
    );
}

// ===========================================================================
// 3. Deterministic Fuzzers (ChangeSet, RangeSet, Tokenizers, Multi-chunk, Full State Machine)
// ===========================================================================

#[test]
fn fuzz_changeset_compose_invert_and_map_pos() {
    for seed in 1..=20u64 {
        let mut rng = Rng::new(seed * 0x517c_c1b7);
        let mut doc = Text::from("init café 🦀\r\nline two\nline three");

        for step in 0..40 {
            let cs1 = random_changeset(&doc, &mut rng);
            let doc1 = cs1
                .apply(&doc)
                .unwrap_or_else(|e| panic!("seed={seed} step={step} cs1.apply failed: {e:?}"));
            let cs2 = random_changeset(&doc1, &mut rng);
            let doc2 = cs2
                .apply(&doc1)
                .unwrap_or_else(|e| panic!("seed={seed} step={step} cs2.apply failed: {e:?}"));

            // Compose invariant: apply(cs1.compose(cs2)) == apply(cs2, apply(cs1))
            let composed = cs1
                .compose(&cs2)
                .unwrap_or_else(|e| panic!("seed={seed} step={step} compose failed: {e:?}"));
            let doc_composed = composed.apply(&doc).unwrap();
            assert_eq!(
                doc_composed.to_string(),
                doc2.to_string(),
                "seed={seed} step={step} compose mismatch"
            );

            // Invert invariant: apply(invert(cs1), doc1) == doc
            let inv = cs1.invert(&doc).unwrap();
            assert_eq!(
                inv.apply(&doc1).unwrap().to_string(),
                doc.to_string(),
                "seed={seed} step={step} invert mismatch"
            );

            // map_pos bounds & char boundary check
            let desc = composed.desc();
            for _ in 0..8 {
                let p = random_char_boundary(&doc, &mut rng);
                for assoc in [Assoc::Before, Assoc::After] {
                    let mapped = desc.map_pos(p, assoc);
                    assert!(mapped <= doc2.len_bytes());
                    assert!(doc2.is_char_boundary(mapped));
                    for mode in [
                        MapMode::Simple,
                        MapMode::TrackDel,
                        MapMode::TrackBefore,
                        MapMode::TrackAfter,
                    ] {
                        if let Some(m) = desc.map_pos_opt(p, assoc, mode) {
                            assert!(m <= doc2.len_bytes() && doc2.is_char_boundary(m));
                        }
                    }
                }
            }

            // Keep doc size bounded so test stays fast.
            doc = if doc2.len_bytes() > 2048 {
                Text::from(&doc2.to_string()[..doc2.floor_char_boundary(512)])
            } else {
                doc2
            };
        }
    }
}

fn random_changeset(doc: &Text, rng: &mut Rng) -> ChangeSet {
    let len = doc.len_bytes();
    let count = rng.range(4);
    let mut cuts: Vec<usize> = (0..count * 2)
        .map(|_| random_char_boundary(doc, rng))
        .collect();
    cuts.sort_unstable();

    let mut specs = Vec::new();
    let mut last_to = 0usize;
    for pair in cuts.as_chunks::<2>().0 {
        let from = pair[0].max(last_to);
        let to = pair[1].max(from);
        let ins = *rng.pick(FRAGMENTS);
        specs.push(ChangeSpec::replace(from..to, ins));
        last_to = to;
    }
    ChangeSet::from_specs(len, specs).unwrap()
}

#[test]
fn fuzz_range_set_iter_between_matches_oracle() {
    for seed in 1..=25u64 {
        let mut rng = Rng::new(seed * 0x9e37);
        let doc_len = 500;
        let mut entries = Vec::new();
        // Always include one giant full-doc span to stress `iter_between` pruning!
        entries.push(RangeEntry::new(0, doc_len, 999usize));
        for id in 0..80usize {
            let a = rng.range(doc_len + 1);
            let b = rng.range(doc_len + 1);
            let (from, to) = if a <= b { (a, b) } else { (b, a) };
            entries.push(RangeEntry::new(from, to, id));
        }
        let set = RangeSet::of(entries);

        for _ in 0..40 {
            let a = rng.range(doc_len + 1);
            let b = rng.range(doc_len + 1);
            let (q_from, q_to) = if a <= b { (a, b) } else { (b, a) };

            let got: Vec<usize> = set.iter_between(q_from, q_to).map(|e| e.value).collect();
            let expected: Vec<usize> = set
                .iter()
                .filter(|e| e.from <= q_to && e.to >= q_from)
                .map(|e| e.value)
                .collect();
            assert_eq!(
                got, expected,
                "seed={seed} query={q_from}..{q_to} iter_between disagreed with linear oracle"
            );
        }
    }
}

#[test]
fn fuzz_tokenizers_and_syntax_tree() {
    for seed in 1..=40u64 {
        let mut rng = Rng::new(seed * 0xdead_beef);
        let mut s = String::new();
        for _ in 0..20 {
            s.push_str(rng.pick(FRAGMENTS));
        }
        let doc = Text::from(s.as_str());
        for (name, tokens) in [
            ("rust", RustTokenizer.tokenize(&doc)),
            ("typst", TypstTokenizer.tokenize(&doc)),
        ] {
            let mut prev_start = 0usize;
            for t in &tokens {
                assert!(
                    t.range.start <= t.range.end && t.range.end <= doc.len_bytes(),
                    "seed={seed} {name} token out of bounds: {t:?}"
                );
                assert!(
                    doc.is_char_boundary(t.range.start) && doc.is_char_boundary(t.range.end),
                    "seed={seed} {name} token not on char boundary: {t:?}"
                );
                assert!(
                    t.range.start >= prev_start,
                    "seed={seed} {name} tokens not sorted"
                );
                prev_start = t.range.start;
            }
            let tree = SyntaxTree::from_tokens_and_delimiters(&doc, &tokens);
            for _ in 0..10 {
                let p = random_char_boundary(&doc, &mut rng);
                if let Some(node) = tree.node_at(p) {
                    assert!(
                        node.range.start <= node.range.end && node.range.end <= doc.len_bytes()
                    );
                }
            }
        }
    }
}

#[test]
fn fuzz_multichunk_rope_grapheme_and_word_navigation() {
    // >10 KB document spanning multiple ropey chunks with mixed line endings & emoji.
    let mut big = String::new();
    for i in 0..160 {
        big.push_str(&format!(
            "line {i}: café 👨‍👩‍👧‍👦 🦀 fn_ident_{i} (a + b) {{\r\n    let x = \"str_{i}\";\n}}\u{2028}end_{i}\n"
        ));
    }
    assert!(big.len() > 10_000);
    let doc = Text::from(big.as_str());
    let mut rng = Rng::new(0x1234_5678);

    for _ in 0..300 {
        let p = random_char_boundary(&doc, &mut rng);
        let g_next = doc.next_grapheme(p);
        let g_prev = doc.prev_grapheme(p);
        assert!(doc.is_char_boundary(g_next) && g_next >= p && g_next <= doc.len_bytes());
        assert!(doc.is_char_boundary(g_prev) && g_prev <= p);

        let w_next = next_word_boundary(&doc, p);
        let w_prev = prev_word_boundary(&doc, p);
        let w_range = word_range_at(&doc, p);
        assert!(doc.is_char_boundary(w_next) && doc.is_char_boundary(w_prev));
        assert!(doc.is_char_boundary(w_range.start) && doc.is_char_boundary(w_range.end));
        assert!(w_range.start <= w_range.end);

        let _ = find_matching_bracket(&doc, p);
    }
}

#[test]
fn fuzz_full_editor_state_machine() {
    for seed in 1..=8u64 {
        let mut rng = Rng::new(seed * 0xface_b00c);
        let lang_comp = Compartment::new();
        let ro_comp = Compartment::new();
        let lint_comp = Compartment::new();

        let mut is_ro = false;
        let mut state = EditorState::create(
            "fn main() {\n    let msg = \"hello 🦀\";\n}\n",
            (
                history(),
                close_brackets(),
                auto_indent(),
                code_folding(),
                comment_tokens("//"),
                search_ext(),
                lint_ext(),
                autocomplete_ext(),
                lang_comp.of(rust_language()),
                ro_comp.of(read_only(false)),
                lint_comp.of(linter_fn(|doc| {
                    let s = doc.to_string();
                    s.find("TODO")
                        .map(|i| vec![Diagnostic::warning(i..i + 4, "todo")])
                        .unwrap_or_default()
                })),
            ),
        );

        for step in 0..180 {
            let ctx = format!("seed={seed} step={step} ro={is_ro}");
            let before_doc = state.doc().to_string();
            let op = rng.range(16);

            let maybe_spec: Option<TransactionSpec> = match op {
                0..=3 => {
                    // Single or multi-cursor text insert/replace.
                    let n_cursors = if rng.gen_bool(1, 3) { 2 } else { 1 };
                    let mut pts: Vec<usize> = (0..n_cursors * 2)
                        .map(|_| random_char_boundary(state.doc(), &mut rng))
                        .collect();
                    pts.sort_unstable();
                    let mut spec = TransactionSpec::new().user_event(UserEvent::input_type());
                    let mut last = 0;
                    for pair in pts.as_chunks::<2>().0 {
                        let from = pair[0].max(last);
                        let to = pair[1].max(from);
                        let frag = *rng.pick(FRAGMENTS);
                        spec = spec.replace(from..to, frag);
                        last = to;
                    }
                    Some(spec)
                }
                4 => {
                    // Non-history programmatic edit!
                    let p = random_char_boundary(state.doc(), &mut rng);
                    Some(
                        TransactionSpec::new()
                            .insert(p, "/*bg*/")
                            .annotation(AddToHistory(false)),
                    )
                }
                5 => undo_spec(&state),
                6 => redo_spec(&state),
                7 => {
                    // Random multi-cursor selection + editing command.
                    let c1 = random_char_boundary(state.doc(), &mut rng);
                    let c2 = random_char_boundary(state.doc(), &mut rng);
                    let sel = if rng.gen_bool(1, 2) {
                        EditorSelection::create(
                            vec![SelectionRange::cursor(c1), SelectionRange::cursor(c2)],
                            0,
                        )
                    } else {
                        EditorSelection::cursor(c1)
                    };
                    if let Ok(tr) = state.update(TransactionSpec::new().selection(sel)) {
                        state = tr.into_state();
                    }
                    match rng.range(6) {
                        0 => Some(delete_backward_spec(&state)),
                        1 => Some(delete_word_backward_spec(&state)),
                        2 => Some(delete_line_backward_spec(&state)),
                        3 => move_line_up_spec(&state),
                        4 => move_line_down_spec(&state),
                        _ => Some(toggle_line_comment_spec(&state)),
                    }
                }
                8 => {
                    // Folding effects.
                    let line = rng.range(state.doc().len_lines());
                    match rng.range(3) {
                        0 => Some(TransactionSpec::new().effect(FoldAtLine(line))),
                        1 => Some(TransactionSpec::new().effect(FoldAll)),
                        _ => Some(TransactionSpec::new().effect(UnfoldAll)),
                    }
                }
                9 => {
                    // Search query + next occurrence / replace.
                    let q = SearchQuery::new("let").with_replace("var");
                    let _ = state
                        .update(TransactionSpec::new().effect(SetSearchQuery(q)))
                        .map(|tr| state = tr.into_state());
                    if rng.gen_bool(1, 2) {
                        select_next_occurrence_spec(&state)
                    } else {
                        replace_next_spec(&state)
                    }
                }
                10 => {
                    // Push diagnostics & jump next/previous.
                    let len = state.doc().len_bytes();
                    if len >= 2 {
                        let a = random_char_boundary(state.doc(), &mut rng);
                        let b = state.doc().next_grapheme(a);
                        let _ =
                            state
                                .update(TransactionSpec::new().effect(SetDiagnostics(vec![
                                    Diagnostic::error(a..b, "fuzz err"),
                                ])))
                                .map(|tr| state = tr.into_state());
                    }
                    if rng.gen_bool(1, 2) {
                        next_diagnostic_spec(&state)
                    } else {
                        previous_diagnostic_spec(&state)
                    }
                }
                11 => {
                    // Async completion push + accept.
                    let p = state.selection().main().head;
                    let _ = state
                        .update(set_completions_spec(CompletionResult {
                            from: p,
                            to: p,
                            options: vec![CompletionOption::new("fuzz_ident")],
                        }))
                        .map(|tr| state = tr.into_state());
                    accept_completion_spec(&state, None)
                }
                12 => {
                    // Swap language compartment between Rust, Typst, and async_language.
                    let ext = match rng.range(3) {
                        0 => rust_language(),
                        1 => typst_language(),
                        _ => async_language(),
                    };
                    Some(TransactionSpec::new().effect(lang_comp.reconfigure(ext)))
                }
                13 => {
                    // Toggle read_only compartment.
                    is_ro = !is_ro;
                    Some(TransactionSpec::new().effect(ro_comp.reconfigure(read_only(is_ro))))
                }
                14 => {
                    // Swap linter compartment.
                    let ext = linter_fn(|_| vec![]);
                    Some(TransactionSpec::new().effect(lint_comp.reconfigure(ext)))
                }
                _ => Some(copy_line_up_spec(&state)),
            };

            if let Some(spec) = maybe_spec {
                let is_reconfig_ro = op == 13;
                match state.update(spec) {
                    Ok(tr) => {
                        let next = tr.into_state();
                        if is_ro && !is_reconfig_ro {
                            assert_eq!(
                                next.doc().to_string(),
                                before_doc,
                                "[{ctx}] read_only(true) must prevent document mutation on op={op}"
                            );
                        }
                        state = next;
                    }
                    Err(e) => {
                        panic!("[{ctx}] unexpected transaction error on op={op}: {e:?}");
                    }
                }
            }

            // Cap doc size so fuzzer stays fast.
            if state.doc().len_bytes() > 4096 && !is_ro {
                let keep = state.doc().floor_char_boundary(1024);
                let end = state.doc().len_bytes();
                state = state
                    .update(
                        TransactionSpec::new()
                            .delete(keep..end)
                            .annotation(AddToHistory(false)),
                    )
                    .unwrap()
                    .into_state();
            }

            assert_state_invariants(&state, &ctx);
            let _ = state.field::<SearchField>();
            let _ = state.field::<LintField>();
            let _ = state.field::<FoldField>();
            let _ = state.field::<CompletionField>();
        }
    }
}
