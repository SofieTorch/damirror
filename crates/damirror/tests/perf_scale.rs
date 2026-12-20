//! Pure-Rust performance & algorithmic scaling guard tests across all hot paths.
//!
//! Run with `--nocapture` (or `--release -- --nocapture`) to inspect exact timing
//! baselines before and after optimization passes. Thresholds use separate budgets
//! for debug vs release builds so true `O(N^2)` / `O(V * N)` regressions fail CI
//! while linear/logarithmic implementations pass with generous headroom.

use std::hint::black_box;
use std::time::{Duration, Instant};

use damirror::view::layout::{HeightMap, build_text_runs};
use damirror::{
    BlockPlan, ChangeSet, ChangeSpec, Decoration, DefaultFoldService, Diagnostic, EditorSelection,
    EditorState, EditorTheme, FoldService, LineStyle, MarkStyle, RangeEntry, RangeSet,
    RustTokenizer, SearchQuery, SetSearchQuery, SyntaxProvider, SyntaxTree, Text, TransactionSpec,
    TypstTokenizer, find_all_matches, lint_ext, rust_language, search_ext, set_diagnostics_spec,
};
use gpui::{px, rgb};

fn budget(debug_ms: u64, release_ms: u64) -> Duration {
    if cfg!(debug_assertions) {
        Duration::from_millis(debug_ms)
    } else {
        Duration::from_millis(release_ms)
    }
}

fn generate_rust_doc(lines: usize) -> Text {
    let mut s = String::with_capacity(lines * 42);
    for i in 0..lines {
        s.push_str(&format!(
            "pub fn compute_item_{i}(v: usize) -> usize {{ v + {i} }}\n"
        ));
    }
    Text::from(s.as_str())
}

fn generate_fenced_doc(blocks: usize) -> Text {
    let mut s = String::with_capacity(blocks * 64);
    for i in 0..blocks {
        s.push_str(&format!("```rust\nlet x_{i} = {i};\n```\n"));
    }
    Text::from(s.as_str())
}

#[test]
fn perf_range_set_iter_between_with_long_span() {
    let n = 20_000usize;
    let doc_len = n * 10;
    let mut entries = Vec::with_capacity(n + 1);
    // One full-document span (triggers worst-case O(N) fallback in naive `iter_between`).
    entries.push(RangeEntry::new(0, doc_len, 0u32));
    for i in 0..n {
        entries.push(RangeEntry::new(i * 10, i * 10 + 5, (i + 1) as u32));
    }
    let set = RangeSet::of(entries);

    let start = Instant::now();
    let mut hits = 0usize;
    for q in 0..500usize {
        let pos = doc_len - 5000 + q * 8;
        hits += set.iter_between(pos, pos + 40).count();
    }
    let elapsed = start.elapsed();
    black_box(hits);
    eprintln!("[perf] RangeSet::iter_between (500 queries / 20k spans + long span): {elapsed:?}");

    let limit = budget(30, 5);
    assert!(
        elapsed <= limit,
        "RangeSet::iter_between degraded to O(V*N): {elapsed:?} > {limit:?}"
    );
}

#[test]
fn perf_range_set_map_many_spans_many_changes() {
    let n = 10_000usize;
    let doc_len = n * 10;
    let entries: Vec<_> = (0..n)
        .map(|i| RangeEntry::new(i * 10, i * 10 + 5, i as u32))
        .collect();
    let set = RangeSet::of(entries);

    // 500 disjoint small edits across the document.
    let specs: Vec<_> = (0..500)
        .map(|i| ChangeSpec::replace((i * 200)..(i * 200 + 2), "XYZ"))
        .collect();
    let cs = ChangeSet::from_specs(doc_len, specs).unwrap();
    let desc = cs.desc();

    let start = Instant::now();
    let mapped = set.map(&desc);
    let elapsed = start.elapsed();
    black_box(mapped.len());
    eprintln!("[perf] RangeSet::map (10k spans x 500 changes): {elapsed:?}");

    let limit = budget(60, 10);
    assert!(
        elapsed <= limit,
        "RangeSet::map degraded to O(N*C): {elapsed:?} > {limit:?}"
    );
}

#[test]
fn perf_height_map_same_line_edits() {
    let lines = 25_000usize;
    let doc = generate_rust_doc(lines);
    let mut hm = HeightMap::new(doc.len_lines(), px(20.0));
    let cs = ChangeSet::from_specs(doc.len_bytes(), [ChangeSpec::insert(10, "x")]).unwrap();
    let new_doc = cs.apply(&doc).unwrap();

    let start = Instant::now();
    for _ in 0..400 {
        hm.apply_changes(&doc, &new_doc, &cs, px(20.0));
    }
    let elapsed = start.elapsed();
    black_box(hm.total_height());
    eprintln!("[perf] HeightMap::apply_changes (400 same-line edits on 25k lines): {elapsed:?}");

    let limit = budget(40, 5);
    assert!(
        elapsed <= limit,
        "HeightMap::apply_changes rebuilt BIT unnecessarily on same-line edits: {elapsed:?} > {limit:?}"
    );
}

#[test]
fn perf_block_plan_with_many_inline_decorations() {
    let doc = generate_rust_doc(3_000);
    let len = doc.len_bytes();
    let mut entries = Vec::with_capacity(20_000);
    let mark = Decoration::Mark(MarkStyle::color(rgb(0x89b4fa).into()));
    let mut off = 0usize;
    while off + 6 < len && entries.len() < 20_000 {
        entries.push(RangeEntry::new(off, off + 5, mark.clone()));
        off += 7;
    }
    let decs = vec![RangeSet::of(entries)];

    let start = Instant::now();
    for _ in 0..200 {
        let plan = BlockPlan::build(&doc, &decs);
        black_box(plan.replacements.len());
    }
    let elapsed = start.elapsed();
    eprintln!("[perf] BlockPlan::build (200 frames x 20k inline marks, 0 blocks): {elapsed:?}");

    let limit = budget(25, 4);
    assert!(
        elapsed <= limit,
        "BlockPlan::build scanned all inline decorations on every frame: {elapsed:?} > {limit:?}"
    );
}

#[test]
fn perf_build_text_runs_dense_overlapping_marks() {
    let line = "a".repeat(2000);
    let theme = EditorTheme::dark();
    let line_style = LineStyle::default();
    let style = MarkStyle::color(rgb(0xf38ba8).into());
    let marks: Vec<_> = (0..600)
        .map(|i| ((i * 2)..(i * 2 + 200).min(line.len()), &style))
        .collect();

    let start = Instant::now();
    for _ in 0..10 {
        let runs = build_text_runs(&line, &theme, &line_style, &marks, None);
        black_box(runs.len());
    }
    let elapsed = start.elapsed();
    eprintln!("[perf] build_text_runs (10x 600 overlapping marks): {elapsed:?}");

    let limit = budget(150, 20);
    assert!(
        elapsed <= limit,
        "build_text_runs degraded to O(K^2): {elapsed:?} > {limit:?}"
    );
}

#[test]
fn perf_tokenizers_unclosed_delimiters_quadratic_guard() {
    // Pathological input: thousands of unclosed `#[` and `'\` in Rust, and `<` in Typst.
    let rust_bad = Text::from("#[ '\\ ".repeat(4000).as_str());
    let typst_bad = Text::from("<a ".repeat(6000).as_str());

    let start_r = Instant::now();
    let r_tokens = RustTokenizer.tokenize(&rust_bad);
    let elapsed_r = start_r.elapsed();
    black_box(r_tokens.len());

    let start_t = Instant::now();
    let t_tokens = TypstTokenizer.tokenize(&typst_bad);
    let elapsed_t = start_t.elapsed();
    black_box(t_tokens.len());

    eprintln!("[perf] Tokenizers unclosed delimiters: rust={elapsed_r:?}, typst={elapsed_t:?}");

    let limit = budget(120, 20);
    assert!(
        elapsed_r <= limit,
        "RustTokenizer degraded to O(N^2) on unclosed delimiters: {elapsed_r:?} > {limit:?}"
    );
    assert!(
        elapsed_t <= limit,
        "TypstTokenizer degraded to O(N^2) on unclosed `<`: {elapsed_t:?} > {limit:?}"
    );
}

#[test]
fn perf_default_fold_service_large_fenced_doc() {
    // 1,000 fenced blocks = 3,000 lines. Querying 60 visible lines near the bottom
    // triggers `prior_fences` O(N) per line -> O(V * N) or O(N^2) on fold_all.
    let doc = generate_fenced_doc(1_000);
    let svc = DefaultFoldService;
    let total = doc.len_lines();

    let start = Instant::now();
    let mut folds = 0usize;
    for line in (total - 120)..total {
        if svc.foldable_range(&doc, line).is_some() {
            folds += 1;
        }
    }
    let elapsed = start.elapsed();
    black_box(folds);
    eprintln!(
        "[perf] DefaultFoldService (120 visible lines near EOF of 3k fenced lines): {elapsed:?}"
    );

    let limit = budget(40, 8);
    assert!(
        elapsed <= limit,
        "DefaultFoldService degraded to O(V*N): {elapsed:?} > {limit:?}"
    );
}

#[test]
fn perf_search_cursor_moves_large_doc() {
    let doc = generate_rust_doc(3_000); // ~160 KB
    let state = EditorState::create(doc, search_ext());
    let mut state = state
        .update(
            TransactionSpec::new()
                .effect(damirror::OpenSearch(None))
                .effect(SetSearchQuery(SearchQuery::new("compute"))),
        )
        .unwrap()
        .into_state();

    let start = Instant::now();
    for i in 0..80usize {
        let pos = (i * 100).min(state.doc().len_bytes());
        state = state
            .update(TransactionSpec::new().selection(EditorSelection::cursor(pos)))
            .unwrap()
            .into_state();
    }
    let elapsed = start.elapsed();
    black_box(state.doc().len_bytes());
    eprintln!("[perf] SearchField (80 cursor moves on 160 KB doc with 3k matches): {elapsed:?}");

    let limit = budget(150, 25);
    assert!(
        elapsed <= limit,
        "SearchField rebuilt full-doc decorations on every cursor move: {elapsed:?} > {limit:?}"
    );
}

#[test]
fn perf_find_all_matches_case_insensitive_large_doc() {
    let doc = generate_rust_doc(3_000); // ~160 KB
    let q = SearchQuery::new("compute_item").case_sensitive(false);

    let start = Instant::now();
    for _ in 0..5 {
        let m = find_all_matches(&doc, &q);
        black_box(m.len());
    }
    let elapsed = start.elapsed();
    eprintln!("[perf] find_all_matches case-insensitive (5x 160 KB doc): {elapsed:?}");

    let limit = budget(250, 40);
    assert!(
        elapsed <= limit,
        "find_all_matches case-insensitive too slow: {elapsed:?} > {limit:?}"
    );
}

#[test]
fn perf_lint_queries_large_diagnostic_set() {
    let doc = generate_rust_doc(3_000);
    let mut diags = Vec::with_capacity(2_500);
    for i in 0..2_500 {
        let info = doc.line_info(i);
        diags.push(Diagnostic::warning(info.from..info.from + 3, "warn"));
    }
    let state = EditorState::create(doc, lint_ext());
    let state = state
        .update(set_diagnostics_spec(diags))
        .unwrap()
        .into_state();

    let lint_state = state.field::<damirror::LintField>();
    let doc_ref = state.doc();
    let line_ranges: Vec<_> = (2400..2450)
        .map(|l| {
            let info = doc_ref.line_info(l);
            info.from..info.to
        })
        .collect();
    let start = Instant::now();
    let mut count = 0usize;
    // Simulate 200 frames x 50 visible lines querying gutter severity near bottom.
    for _ in 0..200 {
        for r in &line_ranges {
            if lint_state.max_severity_in(r.clone()).is_some() {
                count += 1;
            }
        }
    }
    let elapsed = start.elapsed();
    black_box(count);
    eprintln!(
        "[perf] LintState::diagnostics_in_range (200 frames x 50 lines / 2.5k diags): {elapsed:?}"
    );

    let limit = budget(60, 10);
    assert!(
        elapsed <= limit,
        "LintState::diagnostics_in_range degraded to O(V*D): {elapsed:?} > {limit:?}"
    );
}

#[test]
fn perf_syntax_tree_build_and_node_at_large_doc() {
    let doc = generate_rust_doc(3_000); // ~160 KB, 3k functions
    let tokens = RustTokenizer.tokenize(&doc);

    let start_build = Instant::now();
    let tree = SyntaxTree::from_tokens_and_delimiters(&doc, &tokens);
    let elapsed_build = start_build.elapsed();

    let start_query = Instant::now();
    let mut found = 0usize;
    let len = doc.len_bytes();
    for i in 0..2_000usize {
        let pos = (i * 73) % len;
        if tree.node_at(pos).is_some() {
            found += 1;
        }
    }
    let elapsed_query = start_query.elapsed();
    black_box((found, rust_language()));
    eprintln!(
        "[perf] SyntaxTree (160 KB): build={elapsed_build:?}, 2k node_at queries={elapsed_query:?}"
    );

    let build_limit = budget(200, 30);
    let query_limit = budget(40, 5);
    assert!(
        elapsed_build <= build_limit,
        "SyntaxTree build too slow: {elapsed_build:?} > {build_limit:?}"
    );
    assert!(
        elapsed_query <= query_limit,
        "SyntaxTree::node_at degraded to O(N) linear scan: {elapsed_query:?} > {query_limit:?}"
    );
}

#[test]
fn perf_incremental_rust_language_edits_on_20k_lines() {
    let doc = generate_rust_doc(20_000); // ~1.1 MB of Rust code
    let mut state = EditorState::create(doc, rust_language());
    let mid = state.doc().line_info(10_000).to;

    let start = Instant::now();
    for i in 0..20usize {
        let pos = mid + i;
        state = state
            .update(TransactionSpec::new().insert(pos, "x").cursor(pos + 1))
            .unwrap()
            .into_state();
    }
    let elapsed = start.elapsed();
    let avg = elapsed / 20;
    eprintln!(
        "[perf] rust_language() incremental typing (20 edits on 20k Rust lines): total={elapsed:?}, avg={avg:?}"
    );

    let limit = budget(600, 80);
    assert!(
        elapsed <= limit,
        "rust_language() degraded to full-doc reparse on edits: {elapsed:?} > {limit:?}"
    );
}
