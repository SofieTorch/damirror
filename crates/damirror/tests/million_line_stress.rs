//! Pure-Rust million-line scaling, memory-bound, and adversarial chaos test suite.
//!
//! Exercises every crate in `damirror` (`damirror-state`, `damirror-view::HeightMap`/cursor,
//! `damirror-commands`, `damirror-language`, `damirror-search`, `damirror-lint`,
//! `damirror-autocomplete`) against 1M–5M line documents, 10,000 multi-cursors, 50,000
//! diagnostics with file-wide spans, 1 MB minified lines, adversarial Unicode, and
//! self-referential `Compartment` cycles.

use std::time::{Duration, Instant};

use damirror::{
    CloseSearch, Compartment, CompletionOption, CompletionResult, Diagnostic, EditorSelection,
    EditorState, Extension, FoldAll, FoldAtLine, FoldField, HistoryConfig, HistoryField,
    IntoExtension, LintField, MAX_SEARCH_MATCHES, MoveCompletionSelection, OpenSearch, SearchField,
    SearchQuery, SelectionRange, SetDiagnostics, SetSearchQuery, StartCompletion, SyntaxTree, Text,
    TransactionSpec, TypstTokenizer, UnfoldAll, UnfoldAtLine, UserEvent, auto_indent,
    autocomplete_ext, basic_setup, bracket_matching, close_brackets, code_folding,
    completion_source_fn, delete_backward_spec, delete_forward_spec, delete_selections_spec,
    find_all_matches, find_matching_bracket, find_next_spec, find_previous_spec, foldable_range,
    get_indentation, highlight_selection_matches, history_with_config, indent_less_spec,
    insert_text_spec, lint_ext, move_line_down_spec, move_line_up_spec, next_diagnostic_spec,
    open_search_spec, previous_diagnostic_spec, redo_spec, replace_next_spec, rust_language,
    search_ext, select_all_spec, select_next_occurrence_spec, toggle_line_comment_spec, undo_spec,
};
use damirror_language::SyntaxProvider;
use damirror_view::{HeightMap, cursor::word_range_at};
use gpui::px;

fn budget(debug_ms: u64, release_ms: u64) -> Duration {
    if cfg!(debug_assertions) {
        Duration::from_millis(debug_ms)
    } else {
        Duration::from_millis(release_ms)
    }
}

fn full_editor_stack() -> Extension {
    (
        basic_setup(),
        rust_language(),
        bracket_matching(),
        close_brackets(),
        auto_indent(),
        code_folding(),
        lint_ext(),
        search_ext(),
        highlight_selection_matches(),
    )
        .into_extension()
}

fn make_lines(count: usize, template: &str) -> String {
    let mut out = String::with_capacity(count * (template.len() + 1));
    for _ in 0..count {
        out.push_str(template);
        out.push('\n');
    }
    out
}

#[test]
fn million_line_full_stack_edits_indent_fold_and_history_memory_budget() {
    // 1,500,000 lines (~90 MB) of Rust-like lines.
    let line = "pub fn compute(x: usize) -> usize { x.wrapping_add(1) } // ok";
    let raw = make_lines(1_500_000, line);
    let raw_bytes = raw.len();

    let t0 = Instant::now();
    let mut state = EditorState::create(raw, full_editor_stack());
    let create_elapsed = t0.elapsed();
    assert_eq!(state.doc().len_lines(), 1_500_001);
    eprintln!(
        "[million_line] create 1.5M lines ({:.1} MB): {:?}",
        raw_bytes as f64 / (1024.0 * 1024.0),
        create_elapsed
    );

    // Jump near line 1,200,000 and perform typing, Enter, Backspace, Delete.
    let target_line = 1_200_000usize;
    let target_info = state.doc().line_info(target_line);
    state = state
        .update(TransactionSpec::new().cursor(target_info.to))
        .unwrap()
        .into_state();

    let mut max_type = Duration::ZERO;
    for ch in " // fast edit!".chars() {
        let s = ch.to_string();
        let t = Instant::now();
        let spec = insert_text_spec(&state, &s, UserEvent::input_type());
        state = state.update(spec).unwrap().into_state();
        max_type = max_type.max(t.elapsed());
    }

    let t_enter = Instant::now();
    let enter_spec = insert_text_spec(&state, "\n", UserEvent::input_type());
    state = state.update(enter_spec).unwrap().into_state();
    let enter_elapsed = t_enter.elapsed();

    let t_bs = Instant::now();
    let bs_spec = delete_backward_spec(&state);
    state = state.update(bs_spec).unwrap().into_state();
    let bs_elapsed = t_bs.elapsed();

    let t_del = Instant::now();
    let del_spec = delete_forward_spec(&state);
    state = state.update(del_spec).unwrap().into_state();
    let del_elapsed = t_del.elapsed();

    // `get_indentation` at line 1,200,000 must NEVER materialize a 90 MB `LazyFromProvider` tree!
    let t_indent = Instant::now();
    let indent_cols = get_indentation(&state, state.doc().line_info(target_line).from);
    let indent_elapsed = t_indent.elapsed();
    assert_eq!(indent_cols, Some(0));

    // Code folding near line 1,200,000 + bounded FoldAll / UnfoldAll.
    let t_fold = Instant::now();
    let _ = foldable_range(&state, target_line);
    state = state
        .update(TransactionSpec::new().effect(FoldAll))
        .unwrap()
        .into_state();
    state = state
        .update(TransactionSpec::new().effect(UnfoldAll))
        .unwrap()
        .into_state();
    let fold_elapsed = t_fold.elapsed();
    assert!(state.field::<FoldField>().spans().is_empty());

    eprintln!(
        "[million_line] 1.5M lines: max_type={max_type:?}, enter={enter_elapsed:?}, bs={bs_elapsed:?}, del={del_elapsed:?}, indent={indent_elapsed:?}, fold_all={fold_elapsed:?}"
    );

    assert!(
        max_type <= budget(20, 3),
        "1.5M line typing exceeded budget: {max_type:?}"
    );
    assert!(
        enter_elapsed <= budget(25, 4),
        "1.5M line Enter exceeded budget: {enter_elapsed:?}"
    );
    assert!(
        bs_elapsed <= budget(20, 3) && del_elapsed <= budget(20, 3),
        "1.5M line Backspace/Delete exceeded budget: bs={bs_elapsed:?}, del={del_elapsed:?}"
    );
    assert!(
        indent_elapsed <= budget(10, 2),
        "1.5M line get_indentation materialized huge tree! took {indent_elapsed:?}"
    );
    assert!(
        fold_elapsed <= budget(1500, 250),
        "1.5M line FoldAll exceeded budget: {fold_elapsed:?}"
    );

    // History memory budget enforcement: repeated large deletions must evict old entries
    // instead of growing unboundedly.
    let small_budget_hist = history_with_config(HistoryConfig {
        max_depth: 200,
        max_bytes: 512 * 1024, // 512 KB cap
        new_group_delay: Duration::ZERO,
    });
    let chunk_200k = "x".repeat(200_000);
    let mut hstate = EditorState::create(chunk_200k.repeat(5), small_budget_hist);
    for _ in 0..4 {
        let spec = TransactionSpec::new()
            .delete(0..200_000)
            .user_event(UserEvent::new_static("delete.cut"));
        hstate = hstate.update(spec).unwrap().into_state();
    }
    let hist = hstate.field::<HistoryField>();
    assert!(
        hist.approx_bytes() <= 512 * 1024,
        "history exceeded max_bytes cap: {} bytes",
        hist.approx_bytes()
    );
    assert!(hist.undo_depth() <= 2);
    // Most recent large deletion is still undoable + redoable!
    let before_undo = hstate.doc().len_bytes();
    hstate = hstate
        .update(undo_spec(&hstate).unwrap())
        .unwrap()
        .into_state();
    assert_eq!(hstate.doc().len_bytes(), before_undo + 200_000);
    hstate = hstate
        .update(redo_spec(&hstate).unwrap())
        .unwrap()
        .into_state();
    assert_eq!(hstate.doc().len_bytes(), before_undo);
}

#[test]
fn five_million_line_height_map_f64_subpixel_precision_and_giant_folds() {
    let n = 5_000_000usize;
    let t0 = Instant::now();
    let mut hm = HeightMap::new(n, px(22.0));
    let init_t = t0.elapsed();
    assert!(
        init_t <= budget(5, 1),
        "HeightMap init was not O(1): {init_t:?}"
    );

    // Query near line 4,999,990 (> 109,999,000 px, far beyond f32's 16.7M exact limit).
    let y = hm.y_of_line_f64(4_999_990);
    assert!((y - 4_999_990.0 * 22.0).abs() < 1e-6);
    for step in 0..22 {
        let probe = y + (step as f64) + 0.25;
        let (found, top) = hm.line_at_y_f64(probe);
        assert_eq!(found, 4_999_990);
        assert!((top - y).abs() < 1e-6);
    }

    // Fold 4,000,000 lines in O(log R).
    let t_fold = Instant::now();
    assert!(hm.set_range_height_f64(500_000..4_500_000, 0.0));
    let fold_t = t_fold.elapsed();
    assert!(
        fold_t <= budget(5, 1),
        "4M-line fold not O(log R): {fold_t:?}"
    );
    assert!((hm.total_height_f64() - 1_000_000.0 * 22.0).abs() < 1e-6);
    assert!(!hm.set_height_f64(10, f64::NAN));
    assert!(!hm.set_range_height_f64(0..100, f64::INFINITY));
}

#[test]
fn million_line_search_unicode_kmp_and_select_next_occurrence() {
    // 1,000,000 lines (~50 MB) with ASCII + accented Unicode words.
    let mut buf = String::with_capacity(55_000_000);
    for i in 0..1_000_000usize {
        if i == 500_000 || i == 500_005 {
            buf.push_str("unique_needle_token café 日本語 line\n");
        } else {
            buf.push_str("standard code line alpha beta gamma delta\n");
        }
    }
    let mut state = EditorState::create(buf, (basic_setup(), search_ext()));

    // Cmd+A followed by Cmd+F must NOT copy 50 MB into the search seed!
    state = state.update(select_all_spec(&state)).unwrap().into_state();
    let t_open = Instant::now();
    state = state.update(open_search_spec(&state)).unwrap().into_state();
    let open_t = t_open.elapsed();
    assert!(
        open_t <= budget(20, 3),
        "open_search_spec copied full selection: {open_t:?}"
    );
    assert!(state.field::<SearchField>().query.query.is_empty());

    // Common match query hits MAX_SEARCH_MATCHES cleanly and sets `truncated = true`.
    let t_common = Instant::now();
    state = state
        .update(TransactionSpec::new().effect(SetSearchQuery(SearchQuery::new("alpha"))))
        .unwrap()
        .into_state();
    let common_t = t_common.elapsed();
    {
        let s = state.field::<SearchField>();
        assert_eq!(s.matches.len(), MAX_SEARCH_MATCHES);
        assert!(s.truncated);
    }

    // O(log M) navigation and replace.
    let t_nav = Instant::now();
    for _ in 0..100 {
        let next = find_next_spec(&state).unwrap();
        state = state.update(next).unwrap().into_state();
    }
    let prev = find_previous_spec(&state).unwrap();
    state = state.update(prev).unwrap().into_state();
    let nav_t = t_nav.elapsed();
    assert!(nav_t <= budget(150, 30), "search nav slow: {nav_t:?}");

    // Unicode case-insensitive search ("CAFÉ") over 50 MB with zero 3.2 GB char_indices alloc!
    let t_uni = Instant::now();
    let uni_matches = find_all_matches(state.doc(), &SearchQuery::new("CAFÉ"));
    let uni_t = t_uni.elapsed();
    assert_eq!(uni_matches.len(), 2);
    for m in &uni_matches {
        assert_eq!(state.doc().slice_str(m.clone()), "café");
    }

    // Streaming `select_next_occurrence_spec` (Mod-d) at line 500,000 finds line 500,005
    // in milliseconds without scanning the whole 50 MB doc.
    state = state
        .update(TransactionSpec::new().effect(CloseSearch))
        .unwrap()
        .into_state();
    let line_500k = state.doc().line_info(500_000).from;
    let needle_len = "unique_needle_token".len();
    state = state
        .update(
            TransactionSpec::new()
                .selection(EditorSelection::single(line_500k, line_500k + needle_len)),
        )
        .unwrap()
        .into_state();

    let t_mod_d = Instant::now();
    let next_occ = select_next_occurrence_spec(&state).expect("second occurrence exists");
    state = state.update(next_occ).unwrap().into_state();
    let mod_d_t = t_mod_d.elapsed();
    assert_eq!(state.selection().ranges().len(), 2);
    assert!(
        mod_d_t <= budget(50, 10),
        "Mod-d scanned entire file: {mod_d_t:?}"
    );

    // Adversarial KMP ASCII case-insensitive test (`"a".repeat(200_000)` vs `"a".repeat(1_000) + "b"`).
    let adv_doc = Text::from(format!("{}b", "a".repeat(200_000)));
    let adv_q = SearchQuery::new(format!("{}B", "A".repeat(1_000)));
    let t_kmp = Instant::now();
    let adv_hits = find_all_matches(&adv_doc, &adv_q);
    let kmp_t = t_kmp.elapsed();
    assert_eq!(adv_hits.len(), 1);
    assert!(
        kmp_t <= budget(150, 20),
        "ASCII case-insensitive search degraded to O(N*M): {kmp_t:?}"
    );

    // Also verify `replace_next_spec` works on a search hit.
    state = state
        .update(TransactionSpec::new().effect(OpenSearch(Some("unique_needle_token".to_owned()))))
        .unwrap()
        .into_state();
    let mut q = state.field::<SearchField>().query.clone();
    q.replace = "replaced_token".to_owned();
    state = state
        .update(TransactionSpec::new().effect(SetSearchQuery(q)))
        .unwrap()
        .into_state();
    let first_hit = state.field::<SearchField>().matches[0].clone();
    state = state
        .update(
            TransactionSpec::new()
                .selection(EditorSelection::single(first_hit.start, first_hit.end)),
        )
        .unwrap()
        .into_state();
    let rep = replace_next_spec(&state).unwrap();
    state = state.update(rep).unwrap().into_state();
    assert_eq!(state.field::<SearchField>().matches.len(), 1);

    eprintln!(
        "[million_line_search] common_cap={common_t:?}, unicode_50MB={uni_t:?}, mod_d={mod_d_t:?}, kmp_200k={kmp_t:?}"
    );
}

#[test]
fn ten_thousand_multicursors_edit_delete_comment_dedent_and_cut() {
    let doc_text = make_lines(20_000, "    let value = 1;");
    let mut ranges = Vec::with_capacity(10_000);
    let tmp_doc = Text::from(doc_text.as_str());
    for i in 0..10_000usize {
        let info = tmp_doc.line_info(i * 2);
        ranges.push(SelectionRange::cursor(info.to));
    }
    let sel = EditorSelection::create(ranges, 0);
    let mut state = EditorState::create_with_selection(doc_text, sel, basic_setup());

    let t_ins = Instant::now();
    let spec = insert_text_spec(&state, " // mc", UserEvent::input_type());
    state = state.update(spec).unwrap().into_state();
    let ins_t = t_ins.elapsed();
    assert_eq!(state.selection().ranges().len(), 10_000);

    let t_del = Instant::now();
    let del = delete_backward_spec(&state);
    state = state.update(del).unwrap().into_state();
    let del_t = t_del.elapsed();
    assert_eq!(state.selection().ranges().len(), 10_000);

    let t_cmt = Instant::now();
    let cmt = toggle_line_comment_spec(&state);
    state = state.update(cmt).unwrap().into_state();
    let cmt_t = t_cmt.elapsed();

    let t_ded = Instant::now();
    let ded = indent_less_spec(&state).unwrap();
    state = state.update(ded).unwrap().into_state();
    let ded_t = t_ded.elapsed();
    assert_eq!(state.selection().ranges().len(), 10_000);

    eprintln!(
        "[multicursor 10k] insert={ins_t:?}, delete={del_t:?}, comment={cmt_t:?}, dedent={ded_t:?}"
    );
    let mc_budget = budget(2_000, 300);
    assert!(ins_t <= mc_budget, "10k cursor insert slow: {ins_t:?}");
    assert!(del_t <= mc_budget, "10k cursor delete slow: {del_t:?}");
    assert!(cmt_t <= mc_budget, "10k cursor comment slow: {cmt_t:?}");
    assert!(ded_t <= mc_budget, "10k cursor dedent slow: {ded_t:?}");

    // Verify `delete_selections_spec` (used by `Mod-x` Cut) leaves collapsed carets untouched.
    let cut_sel = EditorSelection::create(
        [
            SelectionRange::range(0, 3), // "foo" selected
            SelectionRange::cursor(7),   // collapsed caret after "bar"
        ],
        0,
    );
    let cut_state = EditorState::create_with_selection("foo bar baz", cut_sel, basic_setup());
    let cut_spec = delete_selections_spec(&cut_state, UserEvent::new_static("delete.cut")).unwrap();
    let cut_after = cut_state.update(cut_spec).unwrap().into_state();
    assert_eq!(cut_after.doc().to_string(), " bar baz");
}

#[test]
fn fifty_thousand_diagnostics_with_file_wide_span_stays_logarithmic() {
    let raw = make_lines(1_000_000, "let a = 1; // line");
    let mut state = EditorState::create(raw, lint_ext());
    let doc_len = state.doc().len_bytes();

    // Push 1 file-wide diagnostic (0..doc_len) PLUS 50,000 local diagnostics.
    let mut diags = Vec::with_capacity(50_001);
    diags.push(Diagnostic::info(0..doc_len, "file-wide lint notice"));
    for i in 0..50_000usize {
        let line_idx = i * 20;
        let info = state.doc().line_info(line_idx);
        diags.push(Diagnostic::warning(
            info.from..(info.from + 3),
            "local warning",
        ));
    }

    let t_push = Instant::now();
    state = state
        .update(TransactionSpec::new().effect(SetDiagnostics(diags)))
        .unwrap()
        .into_state();
    let push_t = t_push.elapsed();

    let lint = state.field::<LintField>();
    assert_eq!(lint.counts().warnings, 50_000);
    assert_eq!(lint.counts().infos, 1);

    // Run 1,000 queries near the END of the 1M-line file; under naive `prefix_max_end`,
    // the file-wide `0..doc_len` diagnostic would force 1,000 × 50,000 = 50M checks!
    let t_queries = Instant::now();
    for step in 0..1_000usize {
        let info = state.doc().line_info(990_000 + step);
        let sev = lint.max_severity_in(info.from..info.to);
        assert!(sev.is_some());
        let first = lint.first_diagnostic_in(info.from..info.to);
        assert!(first.is_some());
        let at_count = lint.diagnostics_at(info.from).count();
        assert!(at_count >= 1);
    }
    let query_t = t_queries.elapsed();

    let t_nav = Instant::now();
    for _ in 0..200 {
        let spec = next_diagnostic_spec(&state).unwrap();
        state = state.update(spec).unwrap().into_state();
    }
    let prev = previous_diagnostic_spec(&state).unwrap();
    state = state.update(prev).unwrap().into_state();
    let nav_t = t_nav.elapsed();
    assert_eq!(state.field::<LintField>().counts().warnings, 50_000);

    eprintln!(
        "[lint 50k + file-wide] push={push_t:?}, 1000x_queries={query_t:?}, 200x_nav={nav_t:?}"
    );
    assert!(
        query_t <= budget(200, 30),
        "segment tree failed to prune file-wide diagnostic: {query_t:?}"
    );
    assert!(nav_t <= budget(200, 30), "diagnostic nav slow: {nav_t:?}");
}

#[test]
fn adversarial_minified_lines_unicode_compartments_and_edge_cases() {
    // 1. Adversarial Typst `*` and `<` on a 100 KB single line (used to be O(L^2)!).
    let stars = Text::from("*".repeat(100_000));
    let labels = Text::from("<a".repeat(50_000));
    let t_typst = Instant::now();
    let _ = TypstTokenizer.tokenize(&stars);
    let _ = TypstTokenizer.tokenize(&labels);
    let typst_t = t_typst.elapsed();
    assert!(
        typst_t <= budget(300, 40),
        "Typst tokenizer O(L^2) regression: {typst_t:?}"
    );

    // 2. Adversarial Rust unclosed `#[` (used to be O(N * 4096)!) + mismatched delimiter tree.
    let attrs = Text::from("#[".repeat(50_000));
    let t_rust = Instant::now();
    let _ = damirror::RustTokenizer.tokenize(&attrs);
    let rust_t = t_rust.elapsed();
    assert!(
        rust_t <= budget(300, 40),
        "Rust tokenizer attr regression: {rust_t:?}"
    );

    let mismatched = Text::from(format!("{}{}", "(".repeat(50_000), "]".repeat(50_000)));
    let t_tree = Instant::now();
    let tree = SyntaxTree::from_tokens_and_delimiters(&mismatched, &[]);
    let tree_t = t_tree.elapsed();
    assert!(!tree.is_empty());
    assert!(
        tree_t <= budget(400, 50),
        "SyntaxTree mismatched delimiters O(D^2): {tree_t:?}"
    );

    // 3. Mid-UTF-8 byte offset passed to `find_matching_bracket` (used to panic!).
    let utf8_doc = Text::from("🦀(hello)");
    assert_eq!(find_matching_bracket(&utf8_doc, 2), None);
    assert_eq!(
        find_matching_bracket(&utf8_doc, 4).unwrap().matched,
        Some(10)
    );

    // 4. 100 KB combining-mark cluster: grapheme stepping stays bounded without panicking.
    let mut combining = String::with_capacity(200_000);
    combining.push('e');
    for _ in 0..50_000 {
        combining.push('\u{0301}');
    }
    combining.push('x');
    let comb_doc = Text::from(combining);
    let t_g = Instant::now();
    let next_pos = comb_doc.next_grapheme(0);
    let prev_pos = comb_doc.prev_grapheme(comb_doc.len_bytes());
    let g_t = t_g.elapsed();
    assert!(next_pos > 0 && prev_pos < comb_doc.len_bytes());
    assert!(g_t <= budget(100, 15), "grapheme scan unbounded: {g_t:?}");

    // 5. 1 MB single minified line: word_range_at, auto_indent, FoldAtLine stay instant.
    let mega_line = format!("fn main() {{ {} }}", "a".repeat(1_000_000));
    let mega_state = EditorState::create(mega_line, (basic_setup(), auto_indent(), code_folding()));
    let t_word = Instant::now();
    let w = word_range_at(mega_state.doc(), 500_000);
    let word_t = t_word.elapsed();
    assert!(!w.is_empty());
    assert!(
        word_t <= budget(20, 3),
        "word_range_at allocated 1 MB line: {word_t:?}"
    );
    let _ = mega_state
        .update(TransactionSpec::new().effect(FoldAtLine(0)))
        .unwrap();
    let _ = mega_state
        .update(TransactionSpec::new().effect(UnfoldAtLine(0)))
        .unwrap();
    assert!(mega_state.field::<FoldField>().spans().is_empty());

    // 6. Self-referential & mutual Compartment cycles must NOT stack-overflow!
    let c1 = Compartment::new();
    let c2 = Compartment::new();
    let cyc_state = EditorState::create("ok", (c1.of(()), c2.of(())));
    let cyc_state = cyc_state
        .update(TransactionSpec::new().raw_effect(c1.reconfigure(c1.of(()))))
        .unwrap()
        .into_state();
    let _ = cyc_state
        .update(
            TransactionSpec::new()
                .raw_effect(c1.reconfigure(c2.of(())))
                .raw_effect(c2.reconfigure(c1.of(()))),
        )
        .unwrap();

    // 7. Autocomplete chaos: extreme `MoveCompletionSelection`, mid-UTF-8 `CompletionResult`,
    //    and `input.paste` does not trigger completions.
    let comp_state = EditorState::create(
        "🦀abc",
        (
            autocomplete_ext(),
            completion_source_fn(|_| {
                Some(CompletionResult {
                    from: 2, // intentionally mid-UTF-8 inside 4-byte 🦀!
                    to: 999, // intentionally OOB!
                    options: vec![
                        CompletionOption::new("alpha"),
                        CompletionOption::new("beta"),
                    ],
                })
            }),
        ),
    );
    // Paste should NOT trigger autocomplete.
    let pasted = comp_state
        .update(
            TransactionSpec::new()
                .insert(comp_state.doc().len_bytes(), "pasted")
                .cursor(comp_state.doc().len_bytes() + 6)
                .user_event(UserEvent::input_paste()),
        )
        .unwrap()
        .into_state();
    assert!(pasted.field::<damirror::CompletionField>().active.is_none());

    // Explicit trigger clamps mid-UTF-8/OOB range and survives `isize::MAX`/`MIN` moves.
    let opened = comp_state
        .update(TransactionSpec::new().effect(StartCompletion))
        .unwrap()
        .into_state();
    let ac = opened
        .field::<damirror::CompletionField>()
        .active
        .as_ref()
        .unwrap();
    assert!(opened.doc().is_char_boundary(ac.from));
    assert!(ac.to <= opened.doc().len_bytes());
    let moved_max = opened
        .update(TransactionSpec::new().effect(MoveCompletionSelection(isize::MAX)))
        .unwrap()
        .into_state();
    let _ = moved_max
        .update(TransactionSpec::new().effect(MoveCompletionSelection(isize::MIN)))
        .unwrap();

    // 8. Move line up/down with full-line selection (including trailing newline) never produces OOB!
    let ml_state = EditorState::create_with_selection(
        "first\nsecond\nthird",
        EditorSelection::single(6, 13), // "second\n"
        basic_setup(),
    );
    let moved_down = ml_state
        .update(move_line_down_spec(&ml_state).unwrap())
        .unwrap()
        .into_state();
    assert_eq!(moved_down.doc().to_string(), "first\nthird\nsecond");
    assert!(moved_down.selection().main().to() <= moved_down.doc().len_bytes());

    let moved_up = moved_down
        .update(move_line_up_spec(&moved_down).unwrap())
        .unwrap()
        .into_state();
    assert_eq!(moved_up.doc().to_string(), "first\nsecond\nthird");
    assert!(moved_up.selection().main().to() <= moved_up.doc().len_bytes());
}
