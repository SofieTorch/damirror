//! Integration, interaction, incremental equivalence, and scaling tests for `damirror-tree-sitter`.

#[cfg(any(
    feature = "rust",
    feature = "json",
    feature = "python",
    feature = "markdown"
))]
use damirror_language::{HighlightTag, SyntaxField, Token, syntax_tree};
#[cfg(any(
    feature = "rust",
    feature = "json",
    feature = "python",
    feature = "markdown"
))]
use damirror_state::{EditorState, Text};

#[cfg(any(
    feature = "rust",
    feature = "json",
    feature = "python",
    feature = "markdown"
))]
fn assert_tokens_valid_and_disjoint(doc: &Text, tokens: &[Token]) {
    let len = doc.len_bytes();
    let mut prev_end = 0usize;
    for tok in tokens {
        assert!(
            tok.range.start < tok.range.end && tok.range.end <= len,
            "invalid token range {:?} for doc len {}",
            tok.range,
            len
        );
        assert!(
            tok.range.start >= prev_end,
            "overlapping or unsorted tokens: prev_end={prev_end}, next={:?}",
            tok.range
        );
        // Ensure every boundary is a valid UTF-8 char boundary.
        let _ = doc.slice_str(tok.range.clone());
        prev_end = tok.range.end;
    }
}

#[cfg(any(
    feature = "rust",
    feature = "json",
    feature = "python",
    feature = "markdown"
))]
fn has_token(state: &EditorState, needle: &str, tag: HighlightTag) -> bool {
    let doc = state.doc();
    state
        .field::<SyntaxField>()
        .iter()
        .any(|t| t.tag == tag && doc.slice_str(t.range.clone()) == needle)
}

#[cfg(feature = "rust")]
#[test]
fn rust_preset_highlights_tree_folds_and_indents() {
    use damirror_language::{
        FoldRange, auto_indent, code_folding, foldable_range, get_indentation,
    };
    use damirror_state::{EditorSelection, TransactionSpec, UserEvent};

    let src = "\
// greeting
#[derive(Debug)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

pub fn add(a: usize, b: usize) -> usize {
    println!(\"sum\\n\");
    a + b
}
";
    let state = EditorState::create(
        src,
        (damirror_tree_sitter::rust(), code_folding(), auto_indent()),
    );
    let tokens = state.field::<SyntaxField>();
    assert_tokens_valid_and_disjoint(state.doc(), tokens);

    assert!(has_token(&state, "// greeting", HighlightTag::Comment));
    assert!(has_token(&state, "pub", HighlightTag::Keyword));
    assert!(has_token(&state, "struct", HighlightTag::Keyword));
    assert!(has_token(&state, "Point", HighlightTag::TypeName));
    assert!(has_token(&state, "add", HighlightTag::FunctionName));
    assert!(has_token(&state, "println!", HighlightTag::Meta));
    assert!(has_token(&state, "\\n", HighlightTag::Operator));

    // Real Tree-sitter SyntaxTree nodes
    let tree = syntax_tree(&state).expect("SyntaxTreeField populated");
    assert_eq!(tree.root().unwrap().kind.as_ref(), "source_file");
    let body_pos = src.find("println").unwrap();
    assert!(tree.enclosing_of_kind(body_pos, "function_item").is_some());
    assert!(tree.enclosing_of_kind(body_pos, "block").is_some());

    // Syntax-aware folding on `struct Point` (lines 2..=5) and `fn add` (lines 7..=10)
    assert_eq!(
        foldable_range(&state, 2),
        Some(FoldRange {
            start_line: 2,
            end_line: 5
        })
    );
    assert_eq!(
        foldable_range(&state, 7),
        Some(FoldRange {
            start_line: 7,
            end_line: 10
        })
    );

    // Syntax-aware indentation via Tree-sitter SyntaxTree
    assert_eq!(
        get_indentation(&state, state.doc().line_info(3).from),
        Some(4)
    );
    assert_eq!(
        get_indentation(&state, state.doc().line_info(5).from),
        Some(0)
    );

    // Auto-indent on Enter after `{`
    let enter_state = EditorState::create_with_selection(
        "fn f() {",
        EditorSelection::cursor(8),
        (damirror_tree_sitter::rust(), auto_indent()),
    );
    let after_enter = enter_state
        .update(
            TransactionSpec::new()
                .insert(8, "\n")
                .cursor(9)
                .user_event(UserEvent::input_type()),
        )
        .unwrap()
        .into_state();
    assert_eq!(after_enter.doc().to_string(), "fn f() {\n    ");
}

#[cfg(feature = "json")]
#[test]
fn json_preset_highlights_keys_values_folds_and_indents() {
    use damirror_language::{FoldRange, code_folding, foldable_range, get_indentation};

    let src = "\
{
  \"name\": \"damirror\",
  \"count\": 42,
  \"enabled\": true,
  \"items\": [
    \"a\\nb\",
    null
  ]
}
";
    let state = EditorState::create(src, (damirror_tree_sitter::json(), code_folding()));
    assert_tokens_valid_and_disjoint(state.doc(), state.field::<SyntaxField>());

    assert!(has_token(&state, "\"name\"", HighlightTag::PropertyName));
    assert!(has_token(&state, "\"damirror\"", HighlightTag::String));
    assert!(has_token(&state, "42", HighlightTag::Number));
    assert!(has_token(&state, "true", HighlightTag::Number));
    assert!(has_token(&state, "null", HighlightTag::Number));
    assert!(has_token(&state, "\\n", HighlightTag::Operator));

    let tree = syntax_tree(&state).unwrap();
    assert_eq!(tree.root().unwrap().kind.as_ref(), "document");
    assert_eq!(
        foldable_range(&state, 0),
        Some(FoldRange {
            start_line: 0,
            end_line: 8
        })
    );
    assert_eq!(
        foldable_range(&state, 4),
        Some(FoldRange {
            start_line: 4,
            end_line: 7
        })
    );
    // Nested inside object -> array -> depth 2 (tab_size default = 4 -> 8 spaces)
    assert_eq!(
        get_indentation(&state, state.doc().line_info(5).from),
        Some(8)
    );
}

#[cfg(feature = "python")]
#[test]
fn python_preset_folds_indent_blocks_and_indents_after_colon() {
    use damirror_language::{FoldRange, auto_indent, code_folding, foldable_range};
    use damirror_state::{EditorSelection, TransactionSpec, UserEvent};

    let src = "\
# compute factorial
class Math:
    def fact(self, n):
        if n <= 1:
            return 1
        return n * self.fact(n - 1)
";
    let state = EditorState::create(
        src,
        (
            damirror_tree_sitter::python(),
            code_folding(),
            auto_indent(),
        ),
    );
    assert_tokens_valid_and_disjoint(state.doc(), state.field::<SyntaxField>());

    assert!(has_token(
        &state,
        "# compute factorial",
        HighlightTag::Comment
    ));
    assert!(has_token(&state, "class", HighlightTag::Keyword));
    assert!(has_token(&state, "def", HighlightTag::Keyword));
    assert!(has_token(&state, "fact", HighlightTag::FunctionName));
    assert!(has_token(&state, "return", HighlightTag::Keyword));
    assert!(has_token(&state, "1", HighlightTag::Number));

    // Real AST folding on brace-less Python `class` (1..=5) and `def` (2..=5)
    assert_eq!(
        foldable_range(&state, 1),
        Some(FoldRange {
            start_line: 1,
            end_line: 5
        })
    );
    assert_eq!(
        foldable_range(&state, 2),
        Some(FoldRange {
            start_line: 2,
            end_line: 5
        })
    );

    // Pressing Enter after `def greet():` indents 4 spaces!
    let py = EditorState::create_with_selection(
        "def greet():",
        EditorSelection::cursor(12),
        (damirror_tree_sitter::python(), auto_indent()),
    );
    let after_enter = py
        .update(
            TransactionSpec::new()
                .insert(12, "\n")
                .cursor(13)
                .user_event(UserEvent::input_type()),
        )
        .unwrap()
        .into_state();
    assert_eq!(after_enter.doc().to_string(), "def greet():\n    ");
}

#[cfg(feature = "markdown")]
#[test]
fn markdown_preset_highlights_block_and_inline_injections_and_folds_sections() {
    use damirror_language::{FoldRange, code_folding, foldable_range};

    let src = "\
# Heading One

Paragraph with *italic*, **bold**, `inline_code`, and [damirror](https://example.com).

```rust
fn demo() {}
```

## Second Section

More notes here.
";
    let state = EditorState::create(src, (damirror_tree_sitter::markdown(), code_folding()));
    let tokens = state.field::<SyntaxField>();
    assert_tokens_valid_and_disjoint(state.doc(), tokens);

    // Block highlights
    assert!(tokens.iter().any(|t| t.tag == HighlightTag::Heading));
    // Inline injection highlights (from `tree-sitter-md`'s INLINE_LANGUAGE!)
    assert!(tokens.iter().any(|t| t.tag == HighlightTag::Emphasis));
    assert!(tokens.iter().any(|t| t.tag == HighlightTag::Strong));
    assert!(tokens.iter().any(|t| t.tag == HighlightTag::Monospace));
    assert!(tokens.iter().any(|t| t.tag == HighlightTag::Link));

    // Fenced code block folds cleanly (lines 4..=6)
    assert_eq!(
        foldable_range(&state, 4),
        Some(FoldRange {
            start_line: 4,
            end_line: 6
        })
    );
}

#[cfg(feature = "rust")]
#[test]
fn incremental_parses_reuse_tree_and_match_fresh_parse_across_multicursor_utf8_edits() {
    use std::sync::Arc;

    use damirror_language::language;
    use damirror_state::{ChangeSpec, TransactionSpec};
    use damirror_tree_sitter::{TreeSitterProvider, TreeSitterSession, rust_config};

    let provider = TreeSitterProvider::new(Arc::new(rust_config()));
    let initial = "fn alpha() {\n    let x = \"🦀\";\n}\nfn beta() {\n    let y = 1;\n}\n";
    let state = EditorState::create(initial, language(provider));

    // Apply multiple sequential + multi-cursor UTF-8 edits.
    let state = state
        .update(TransactionSpec::new().changes([
            ChangeSpec::insert(0, "pub "),
            ChangeSpec::replace(
                initial.find("let y = 1").unwrap()..initial.find("let y = 1").unwrap() + 9,
                "let 日本語 = 42",
            ),
        ]))
        .unwrap()
        .into_state();

    let state = state
        .update(TransactionSpec::new().insert(state.doc().len_bytes(), "\nstruct Extra(u32);\n"))
        .unwrap()
        .into_state();

    // Verify incremental session matches a brand-new full parse byte-for-byte!
    let mut fresh = TreeSitterSession::new(Arc::new(rust_config()));
    let expected = fresh.parse(state.doc());

    assert_eq!(state.field::<SyntaxField>().as_ref(), &expected.tokens);
    assert_eq!(syntax_tree(&state).unwrap(), &expected.tree);

    // Direct session incremental counter verification
    let mut session = TreeSitterSession::new(Arc::new(rust_config()));
    let d0 = Text::from("fn a() { let x = 1; }");
    let _ = session.parse(&d0);
    assert_eq!(session.parse_count(), 1);
    assert_eq!(session.incremental_count(), 0);

    let cs = damirror_state::ChangeSet::from_specs(d0.len_bytes(), [ChangeSpec::insert(0, "pub ")])
        .unwrap();
    let d1 = cs.apply(&d0).unwrap();
    let inc = session.parse_incremental(&d0, &d1, &cs);
    assert_eq!(session.parse_count(), 2);
    assert_eq!(session.incremental_count(), 1);
    assert_eq!(inc.tokens, fresh.parse(&d1).tokens);
}

#[cfg(all(feature = "rust", feature = "python", feature = "json"))]
#[test]
fn compartment_swap_switches_tree_sitter_languages_folds_and_indents_immediately() {
    use damirror_language::{code_folding, foldable_range};
    use damirror_state::{Compartment, TransactionSpec};

    let lang_slot = Compartment::new();
    let state = EditorState::create(
        "fn main() {\n    let x = 1;\n}\n",
        (lang_slot.of(damirror_tree_sitter::rust()), code_folding()),
    );
    assert_eq!(
        syntax_tree(&state).unwrap().root().unwrap().kind.as_ref(),
        "source_file"
    );
    assert!(has_token(&state, "fn", HighlightTag::Keyword));

    // Hot-swap Rust -> Python in a single transaction
    let py_doc = "def main():\n    x = 1\n    return x\n";
    let len = state.doc().len_bytes();
    let py_state = state
        .update(
            TransactionSpec::new()
                .replace(0..len, py_doc)
                .raw_effect(lang_slot.reconfigure(damirror_tree_sitter::python())),
        )
        .unwrap()
        .into_state();
    assert_eq!(
        syntax_tree(&py_state)
            .unwrap()
            .root()
            .unwrap()
            .kind
            .as_ref(),
        "module"
    );
    assert!(has_token(&py_state, "def", HighlightTag::Keyword));
    assert!(foldable_range(&py_state, 0).is_some());

    // Hot-swap Python -> JSON
    let json_doc = "{\n  \"ok\": true\n}\n";
    let len = py_state.doc().len_bytes();
    let json_state = py_state
        .update(
            TransactionSpec::new()
                .replace(0..len, json_doc)
                .raw_effect(lang_slot.reconfigure(damirror_tree_sitter::json())),
        )
        .unwrap()
        .into_state();
    assert_eq!(
        syntax_tree(&json_state)
            .unwrap()
            .root()
            .unwrap()
            .kind
            .as_ref(),
        "document"
    );
    assert!(has_token(&json_state, "\"ok\"", HighlightTag::PropertyName));
}

#[cfg(feature = "rust")]
#[test]
fn async_background_session_and_readonly_interactions() {
    use std::sync::Arc;

    use damirror_language::{async_language, auto_indent, set_syntax_spec};
    use damirror_state::{EditorSelection, TransactionSpec, UserEvent, read_only};
    use damirror_tree_sitter::{TreeSitterSession, rust_config};

    // 1. Background/async usage: TreeSitterSession runs off-state and pushes via SetSyntax
    let state = EditorState::create("fn demo() { let n = 1; }", async_language());
    let mut worker = TreeSitterSession::new(Arc::new(rust_config()));
    let parsed = worker.parse(state.doc());

    let state = state
        .update(set_syntax_spec(parsed.tokens, Some(parsed.tree)))
        .unwrap()
        .into_state();
    assert!(has_token(&state, "demo", HighlightTag::FunctionName));
    assert_eq!(
        syntax_tree(&state).unwrap().root().unwrap().kind.as_ref(),
        "source_file"
    );

    // 2. read_only(true) blocks auto_indent mutations cleanly
    let locked = EditorState::create_with_selection(
        "fn f() {",
        EditorSelection::cursor(8),
        (damirror_tree_sitter::rust(), auto_indent(), read_only(true)),
    );
    let unchanged = locked
        .update(
            TransactionSpec::new()
                .insert(8, "\n")
                .cursor(9)
                .user_event(UserEvent::input_type()),
        )
        .unwrap()
        .into_state();
    assert_eq!(unchanged.doc().to_string(), "fn f() {");
}

#[cfg(feature = "rust")]
#[test]
fn custom_folds_query_and_custom_capture_mapper_work_end_to_end() {
    use damirror_language::{FoldRange, code_folding, foldable_range};
    use damirror_tree_sitter::{TreeSitterConfig, map_capture_name, tree_sitter_language};

    let config = TreeSitterConfig::new(
        tree_sitter_rust::LANGUAGE.into(),
        tree_sitter_rust::HIGHLIGHTS_QUERY,
    )
    .unwrap()
    .with_folds_query("(function_item) @fold")
    .unwrap()
    .with_capture_mapper(|cap| {
        if cap == "function.macro" {
            Some(HighlightTag::custom("rust.macro"))
        } else {
            map_capture_name(cap)
        }
    });

    let src = "fn demo() {\n    println!(\"hi\");\n}\n";
    let state = EditorState::create(src, (tree_sitter_language(config), code_folding()));
    assert!(has_token(
        &state,
        "println!",
        HighlightTag::custom("rust.macro")
    ));
    assert_eq!(
        foldable_range(&state, 0),
        Some(FoldRange {
            start_line: 0,
            end_line: 2
        })
    );
}

#[cfg(feature = "rust")]
#[test]
fn incremental_rust_parsing_scales_on_large_document() {
    use damirror_state::TransactionSpec;

    let mut big = String::with_capacity(140_000);
    for i in 0..1_500 {
        big.push_str(&format!(
            "pub fn f{i}(x: usize) -> usize {{ let s = \"hi_{i}\"; x + {i} }}\n"
        ));
    }

    let mut state = EditorState::create(big, damirror_tree_sitter::rust());
    assert!(!state.field::<SyntaxField>().is_empty());

    let started = std::time::Instant::now();
    for step in 0..15 {
        let pos = 10 + step;
        state = state
            .update(TransactionSpec::new().insert(pos, "a"))
            .unwrap()
            .into_state();
    }
    let elapsed = started.elapsed();

    assert_tokens_valid_and_disjoint(state.doc(), state.field::<SyntaxField>());
    let budget_ms = if cfg!(debug_assertions) { 6_000 } else { 500 };
    assert!(
        elapsed.as_millis() < budget_ms,
        "15 incremental parses on 1,500-line Rust doc took {:?} (budget {}ms)",
        elapsed,
        budget_ms
    );
}
