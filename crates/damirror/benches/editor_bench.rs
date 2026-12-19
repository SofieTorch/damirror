//! Criterion microbenchmarks for `damirror` core data structures and plugins.
//!
//! Run locally with:
//! ```sh
//! cargo bench -p damirror --bench editor_bench
//! ```

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use damirror::view::layout::{HeightMap, build_text_runs};
use damirror::{
    BlockPlan, ChangeSet, ChangeSpec, Decoration, DefaultFoldService, Diagnostic, EditorSelection,
    EditorState, EditorTheme, FoldService, LineStyle, MarkStyle, RangeEntry, RangeSet,
    RustTokenizer, SearchQuery, SetSearchQuery, SyntaxProvider, SyntaxTree, Text, TransactionSpec,
    TypstTokenizer, find_all_matches, lint_ext, search_ext, set_diagnostics_spec,
};
use gpui::{px, rgb};

fn generate_rust_doc(lines: usize) -> Text {
    let mut s = String::with_capacity(lines * 42);
    for i in 0..lines {
        s.push_str(&format!(
            "pub fn compute_item_{i}(v: usize) -> usize {{ v + {i} }}\n"
        ));
    }
    Text::from(s.as_str())
}

fn bench_range_set(c: &mut Criterion) {
    let n = 10_000usize;
    let doc_len = n * 10;
    let mut entries = Vec::with_capacity(n + 1);
    entries.push(RangeEntry::new(0, doc_len, 0u32));
    for i in 0..n {
        entries.push(RangeEntry::new(i * 10, i * 10 + 5, (i + 1) as u32));
    }
    let set = RangeSet::of(entries);

    c.bench_function("range_set_iter_between_10k_with_long_span", |b| {
        b.iter(|| {
            black_box(
                set.iter_between(black_box(doc_len - 200), black_box(doc_len - 100))
                    .count(),
            )
        });
    });

    let specs: Vec<_> = (0..200)
        .map(|i| ChangeSpec::replace((i * 400)..(i * 400 + 2), "XYZ"))
        .collect();
    let desc = ChangeSet::from_specs(doc_len, specs).unwrap().desc();
    c.bench_function("range_set_map_10k_x_200_changes", |b| {
        b.iter(|| black_box(set.map(black_box(&desc)).len()));
    });
}

fn bench_layout_primitives(c: &mut Criterion) {
    let doc = generate_rust_doc(10_000);
    let cs = ChangeSet::from_specs(doc.len_bytes(), [ChangeSpec::insert(10, "x")]).unwrap();
    let new_doc = cs.apply(&doc).unwrap();
    let mut hm = HeightMap::new(doc.len_lines(), px(20.0));

    c.bench_function("height_map_same_line_edit_10k_lines", |b| {
        b.iter(|| {
            hm.apply_changes(&doc, &new_doc, &cs, px(20.0));
            black_box(hm.total_height());
        });
    });

    let mark = Decoration::Mark(MarkStyle::color(rgb(0x89b4fa).into()));
    let mut entries = Vec::with_capacity(10_000);
    let mut off = 0usize;
    while off + 6 < doc.len_bytes() && entries.len() < 10_000 {
        entries.push(RangeEntry::new(off, off + 5, mark.clone()));
        off += 7;
    }
    let decs = vec![RangeSet::of(entries)];
    c.bench_function("block_plan_build_10k_inline_marks", |b| {
        b.iter(|| black_box(BlockPlan::build(&doc, &decs).replacements.len()));
    });

    let line = "a".repeat(1000);
    let theme = EditorTheme::dark();
    let line_style = LineStyle::default();
    let style = MarkStyle::color(rgb(0xf38ba8).into());
    let marks: Vec<_> = (0..200)
        .map(|i| ((i * 2)..(i * 2 + 100).min(line.len()), &style))
        .collect();
    c.bench_function("build_text_runs_200_overlapping_marks", |b| {
        b.iter(|| {
            black_box(build_text_runs(&line, &theme, &line_style, &marks, None).len());
        });
    });
}

fn bench_language_and_tree(c: &mut Criterion) {
    let doc = generate_rust_doc(1_500);
    let tokens = RustTokenizer.tokenize(&doc);
    let tree = SyntaxTree::from_tokens_and_delimiters(&doc, &tokens);

    c.bench_function("rust_tokenizer_1500_lines", |b| {
        b.iter(|| black_box(RustTokenizer.tokenize(&doc).len()));
    });

    let typst_doc = Text::from("= Heading\n#let x = 1\n$a + b$\n".repeat(1_000).as_str());
    c.bench_function("typst_tokenizer_3000_lines", |b| {
        b.iter(|| black_box(TypstTokenizer.tokenize(&typst_doc).len()));
    });

    c.bench_function("syntax_tree_build_1500_lines", |b| {
        b.iter(|| black_box(SyntaxTree::from_tokens_and_delimiters(&doc, &tokens).len()));
    });

    let mid = doc.len_bytes() / 2;
    c.bench_function("syntax_tree_node_at_midpoint", |b| {
        b.iter(|| black_box(tree.node_at(black_box(mid)).map(|n| n.id)));
    });

    let fenced = Text::from("```rust\nlet x = 1;\n```\n".repeat(500).as_str());
    let last_fence = fenced.len_lines() - 4;
    let svc = DefaultFoldService;
    c.bench_function("default_fold_service_near_eof_1500_lines", |b| {
        b.iter(|| black_box(svc.foldable_range(&fenced, black_box(last_fence))));
    });
}

fn bench_search_and_lint(c: &mut Criterion) {
    let doc = generate_rust_doc(1_500);
    let query = SearchQuery::new("compute_item").case_sensitive(false);

    c.bench_function("find_all_matches_case_insensitive_1500_lines", |b| {
        b.iter(|| black_box(find_all_matches(&doc, &query).len()));
    });

    let search_state = EditorState::create(doc.clone(), search_ext())
        .update(TransactionSpec::new().effect(SetSearchQuery(SearchQuery::new("compute"))))
        .unwrap()
        .into_state();
    c.bench_function("search_field_cursor_move_1500_lines", |b| {
        b.iter(|| {
            let next = search_state
                .update(TransactionSpec::new().selection(EditorSelection::cursor(black_box(500))))
                .unwrap()
                .into_state();
            black_box(next.doc().len_bytes())
        });
    });

    let diags: Vec<_> = (0..1_200)
        .map(|i| {
            let info = doc.line_info(i);
            Diagnostic::warning(info.from..info.from + 3, "warn")
        })
        .collect();
    let lint_state = EditorState::create(doc.clone(), lint_ext())
        .update(set_diagnostics_spec(diags))
        .unwrap()
        .into_state();
    let lf = lint_state.field::<damirror::LintField>();
    let target_line = doc.line_info(1100);
    c.bench_function("lint_max_severity_in_1200_diags", |b| {
        b.iter(|| black_box(lf.max_severity_in(black_box(target_line.from..target_line.to))));
    });
}

criterion_group!(
    benches,
    bench_range_set,
    bench_layout_primitives,
    bench_language_and_tree,
    bench_search_and_lint,
);
criterion_main!(benches);
