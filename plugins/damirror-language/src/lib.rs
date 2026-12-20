//! Official language-intelligence plugin for `damirror` (`@codemirror/language` counterpart).
//!
//! Built strictly on the public `damirror-state` and `damirror-view` extension APIs with
//! zero web dependencies and full `wasm32-unknown-unknown` compatibility:
//!
//! - **Parser-agnostic syntax highlighting**: [`HighlightTag`], [`HighlightStyle`],
//!   [`HighlightStyleFacet`], [`SyntaxProvider`], [`SyntaxField`], [`language`], [`language_fn`]
//! - **Built-in pure-Rust tokenizers**: [`rust_language`] ([`RustTokenizer`]) and
//!   [`typst_language`] ([`TypstTokenizer`])
//! - **Bracket intelligence**: [`bracket_matching`] and [`close_brackets`]
//! - **Smart indentation**: [`auto_indent`]
//! - **Interactive code folding**: [`code_folding`], [`fold_gutter`], [`fold_keymap`],
//!   [`FoldService`], [`FoldField`], [`FoldAtLine`], [`UnfoldAtLine`], [`ToggleFoldAtLine`]

pub mod brackets;
pub mod folding;
pub mod highlight;
pub mod indent;
pub mod languages;
pub mod tree;

pub use brackets::{BracketMatch, bracket_matching, close_brackets, find_matching_bracket};
pub use folding::{
    DefaultFoldService, FoldAll, FoldAtLine, FoldField, FoldRange, FoldService, FoldServiceFacet,
    FoldSpan, FoldState, ToggleFoldAtLine, UnfoldAll, UnfoldAtLine, code_folding,
    default_fold_service, fold_all, fold_code, fold_field, fold_gutter, fold_keymap, fold_service,
    foldable_range, unfold_all, unfold_code,
};
pub use highlight::{
    ClearSyntax, HighlightStyle, HighlightStyleFacet, HighlightTag, ParseOutput, SetSyntax,
    SyntaxField, SyntaxProvider, SyntaxProviderFacet, Token, async_language, highlight_style,
    language, language_fn, set_syntax_spec,
};
pub use indent::{
    DefaultIndentService, IndentContext, IndentService, IndentServiceFacet, auto_indent,
    get_indentation, indent_line_spec, indent_service, indent_service_fn,
};
pub use languages::{RustTokenizer, TypstTokenizer, rust_language, typst_language};
pub use tree::{NodeId, SyntaxNode, SyntaxTree, SyntaxTreeBuilder, SyntaxTreeField, syntax_tree};

#[cfg(test)]
mod tests {
    use super::*;
    use damirror_state::{
        Compartment, EditorSelection, EditorState, Text, TransactionSpec, UserEvent,
    };
    use damirror_view::DecorationsFacet;

    #[test]
    fn rust_tokenizer_highlights_keywords_strings_comments_and_macros() {
        let src = Text::from(
            "// greeting\n#[derive(Debug)]\npub fn main() {\n    let x: usize = 42;\n    println!(\"hi\", x);\n}\n",
        );
        let tokens = RustTokenizer.tokenize(&src);

        let has = |needle: &str, tag: HighlightTag| {
            tokens
                .iter()
                .any(|t| t.tag == tag && src.slice_str(t.range.clone()) == needle)
        };

        assert!(has("// greeting", HighlightTag::Comment));
        assert!(has("#[derive(Debug)]", HighlightTag::Meta));
        assert!(has("pub", HighlightTag::Keyword));
        assert!(has("fn", HighlightTag::Keyword));
        assert!(has("main", HighlightTag::FunctionName));
        assert!(has("usize", HighlightTag::TypeName));
        assert!(has("42", HighlightTag::Number));
        assert!(has("println!", HighlightTag::Meta));
        assert!(has("\"hi\"", HighlightTag::String));
    }

    #[test]
    fn typst_tokenizer_highlights_headings_directives_math_and_units() {
        let src = Text::from(
            "= Notes\n#let size = 12pt\n#flashcard(q: \"What?\", a: $a^2 + b^2$)\nSee @ref1 <ref1> *bold* `raw`\n",
        );
        let tokens = TypstTokenizer.tokenize(&src);

        let has = |needle: &str, tag: HighlightTag| {
            tokens
                .iter()
                .any(|t| t.tag == tag && src.slice_str(t.range.clone()) == needle)
        };

        assert!(has("= Notes", HighlightTag::Heading));
        assert!(has("#let", HighlightTag::Keyword));
        assert!(has("12pt", HighlightTag::Number));
        assert!(has("#flashcard", HighlightTag::FunctionName));
        assert!(has("\"What?\"", HighlightTag::String));
        assert!(has("$a^2 + b^2$", HighlightTag::Operator));
        assert!(has("@ref1", HighlightTag::Link));
        assert!(has("<ref1>", HighlightTag::Meta));
        assert!(has("*bold*", HighlightTag::Strong));
        assert!(has("`raw`", HighlightTag::Monospace));
    }

    #[test]
    fn compartment_language_swap_recomputes_syntax_field_immediately() {
        let comp = Compartment::new();
        let state = EditorState::create("= Heading\npub fn demo() {}", comp.of(rust_language()));

        let rust_tokens = state.field::<SyntaxField>();
        assert!(rust_tokens.iter().any(|t| t.tag == HighlightTag::Keyword));
        assert!(!rust_tokens.iter().any(|t| t.tag == HighlightTag::Heading));

        let next = state
            .update(TransactionSpec::new().raw_effect(comp.reconfigure(typst_language())))
            .unwrap()
            .into_state();

        let typst_tokens = next.field::<SyntaxField>();
        assert!(typst_tokens.iter().any(|t| t.tag == HighlightTag::Heading));
    }

    #[test]
    fn bracket_matching_handles_nested_strings_and_unmatched() {
        let doc = Text::from("fn f(a: &str) { let s = \"(\"; let v = [1, (2 + 3)]; }");
        // Cursor right after outer `{` (byte 14 -> after '{' is 15)
        let open_brace = doc.to_string().find('{').unwrap();
        let close_brace = doc.to_string().rfind('}').unwrap();
        let m = find_matching_bracket(&doc, open_brace).unwrap();
        assert_eq!(m.pos, open_brace);
        assert_eq!(m.matched, Some(close_brace));

        // Backward match from after closing `}`
        let m_back = find_matching_bracket(&doc, close_brace + 1).unwrap();
        assert_eq!(m_back.pos, close_brace);
        assert_eq!(m_back.matched, Some(open_brace));

        // Unmatched bracket returns `matched: None`
        let bad = Text::from("let x = (1 + 2;");
        let bad_open = bad.to_string().find('(').unwrap();
        let m_bad = find_matching_bracket(&bad, bad_open).unwrap();
        assert_eq!(m_bad.pos, bad_open);
        assert_eq!(m_bad.matched, None);
    }

    #[test]
    fn close_brackets_auto_closes_skips_over_and_paired_backspaces() {
        let state = EditorState::create_with_selection(
            "fn foo",
            EditorSelection::cursor(6),
            close_brackets(),
        );

        // 1. Typing `(` auto-inserts `)` and leaves cursor in the middle: `fn foo(|)`
        let state = state
            .update(
                TransactionSpec::new()
                    .insert(6, "(")
                    .cursor(7)
                    .user_event(UserEvent::input_type()),
            )
            .unwrap()
            .into_state();
        assert_eq!(state.doc().to_string(), "fn foo()");
        assert_eq!(state.selection().main().head, 7);

        // 2. Typing `)` right before `)` skips over without duplicating: `fn foo()|`
        let skipped = state
            .update(
                TransactionSpec::new()
                    .insert(7, ")")
                    .cursor(8)
                    .user_event(UserEvent::input_type()),
            )
            .unwrap()
            .into_state();
        assert_eq!(skipped.doc().to_string(), "fn foo()");
        assert_eq!(skipped.selection().main().head, 8);

        // 3. Backspace inside empty `(|)` deletes both `(` and `)`: `fn foo|`
        let deleted = state
            .update(
                TransactionSpec::new()
                    .delete(6..7)
                    .cursor(6)
                    .user_event(UserEvent::delete_backward()),
            )
            .unwrap()
            .into_state();
        assert_eq!(deleted.doc().to_string(), "fn foo");
        assert_eq!(deleted.selection().main().head, 6);

        // 4. UTF-8 safety: typing `(` before a multi-byte char `—` does not panic.
        let utf8_state =
            EditorState::create_with_selection("a—b", EditorSelection::cursor(1), close_brackets());
        let after = utf8_state
            .update(
                TransactionSpec::new()
                    .insert(1, "(")
                    .cursor(2)
                    .user_event(UserEvent::input_type()),
            )
            .unwrap()
            .into_state();
        assert_eq!(after.doc().to_string(), "a(—b");
    }

    #[test]
    fn code_folding_toggles_maps_across_edits_and_emits_block_decorations() {
        let doc = "\
fn alpha() {
    let a = 1;
    let b = 2;
}

fn beta() {
    let c = 3;
}

```rust
let fence = 1;
```
";
        let state = EditorState::create(doc, code_folding());

        // Line 0 (`fn alpha() {`) folds lines 0..=3; line 5 (`fn beta() {`) folds lines 5..=7;
        // line 9 (```rust) folds lines 9..=11.
        assert_eq!(
            foldable_range(&state, 0),
            Some(FoldRange {
                start_line: 0,
                end_line: 3
            })
        );
        assert_eq!(
            foldable_range(&state, 5),
            Some(FoldRange {
                start_line: 5,
                end_line: 7
            })
        );
        assert_eq!(
            foldable_range(&state, 9),
            Some(FoldRange {
                start_line: 9,
                end_line: 11
            })
        );

        // Toggle fold on line 5 -> emits 1 block replacement decoration.
        let folded = state
            .update(TransactionSpec::new().effect(ToggleFoldAtLine(5)))
            .unwrap()
            .into_state();
        assert!(folded.field::<FoldField>().is_folded_at(5));
        let decos = folded.facet::<DecorationsFacet>();
        assert!(decos.iter().any(|set| !set.is_empty()));

        // Insert a new line at byte 0 -> fold on line 5 shifts cleanly to line 6!
        let shifted = folded
            .update(TransactionSpec::new().insert(0, "// top\n"))
            .unwrap()
            .into_state();
        assert!(!shifted.field::<FoldField>().is_folded_at(5));
        assert!(shifted.field::<FoldField>().is_folded_at(6));

        // FoldAll folds alpha, beta, and fenced code block; UnfoldAll clears all.
        let all_folded = shifted
            .update(TransactionSpec::new().effect(FoldAll))
            .unwrap()
            .into_state();
        assert_eq!(all_folded.field::<FoldField>().spans().len(), 3);

        let expanded = all_folded
            .update(TransactionSpec::new().effect(UnfoldAll))
            .unwrap()
            .into_state();
        assert!(expanded.field::<FoldField>().spans().is_empty());
    }

    #[test]
    fn auto_indent_splits_braces_preserves_indent_and_dedents_closers() {
        // 1. Pressing Enter inside `fn f() {|}` splits onto indented middle line + closing `}`
        let state = EditorState::create_with_selection(
            "fn f() {}",
            EditorSelection::cursor(8),
            auto_indent(),
        );
        let after_enter = state
            .update(
                TransactionSpec::new()
                    .insert(8, "\n")
                    .cursor(9)
                    .user_event(UserEvent::input_type()),
            )
            .unwrap()
            .into_state();
        assert_eq!(after_enter.doc().to_string(), "fn f() {\n    \n}");
        assert_eq!(after_enter.selection().main().head, 13);

        // 2. Typing `}` on an indented whitespace-only line dedents by 1 tab stop
        let indented = EditorState::create_with_selection(
            "fn f() {\n    ",
            EditorSelection::cursor(13),
            auto_indent(),
        );
        let dedented = indented
            .update(
                TransactionSpec::new()
                    .insert(13, "}")
                    .cursor(14)
                    .user_event(UserEvent::input_type()),
            )
            .unwrap()
            .into_state();
        assert_eq!(dedented.doc().to_string(), "fn f() {\n}");
        assert_eq!(dedented.selection().main().head, 10);
    }

    #[test]
    fn syntax_tree_builds_nested_blocks_and_drives_indent_service() {
        let src = "\
fn demo(x: usize) {
    if x > 0 {
        let s = \"{\"; // brace in string must not distort nesting
    }
}
";
        let state = EditorState::create(src, rust_language());
        let tree = syntax_tree(&state).expect("SyntaxTreeField must be registered by language()");
        assert_eq!(tree.root().unwrap().kind.as_ref(), "Document");

        // Position inside `let s = "{";` sits inside two nested `BraceBlock`s.
        let inner_pos = src.find("let s").unwrap();
        let brace_ancestors: Vec<_> = tree
            .ancestors(inner_pos)
            .into_iter()
            .filter(|n| n.kind.as_ref() == "BraceBlock")
            .collect();
        assert_eq!(brace_ancestors.len(), 2);

        // `get_indentation` uses SyntaxTree nesting: line 1 -> 4 spaces, line 2 -> 8 spaces,
        // closing brace line 3 -> 4 spaces, outer closing brace line 4 -> 0 spaces.
        assert_eq!(
            get_indentation(&state, state.doc().line_info(1).from),
            Some(4)
        );
        assert_eq!(
            get_indentation(&state, state.doc().line_info(2).from),
            Some(8)
        );
        assert_eq!(
            get_indentation(&state, state.doc().line_info(3).from),
            Some(4)
        );
        assert_eq!(
            get_indentation(&state, state.doc().line_info(4).from),
            Some(0)
        );

        // Custom IndentService overrides DefaultIndentService cleanly AND receives the new
        // post-Enter document & line_start on Enter!
        let custom = EditorState::create_with_selection(
            "fn f():",
            EditorSelection::cursor(7),
            (
                indent_service_fn(|ctx| {
                    // Verify ctx points at the newly created line (line 1, byte 8) in post-Enter doc!
                    if ctx.line_index == 1
                        && ctx.line_start == 8
                        && ctx.prev_line_text().is_some_and(|l| l.ends_with(':'))
                    {
                        Some(6)
                    } else {
                        Some(2)
                    }
                }),
                auto_indent(),
            ),
        );
        let after_enter = custom
            .update(
                TransactionSpec::new()
                    .insert(7, "\n")
                    .cursor(8)
                    .user_event(UserEvent::input_type()),
            )
            .unwrap()
            .into_state();
        assert_eq!(after_enter.doc().to_string(), "fn f():\n      ");
        assert_eq!(after_enter.selection().main().head, 14);
        assert_eq!(get_indentation(&after_enter, 8), Some(6));

        let custom_reindent = EditorState::create(
            "line0\nline1",
            (indent_service_fn(|_| Some(6)), auto_indent()),
        );
        let reindented = custom_reindent
            .update(indent_line_spec(&custom_reindent, 1).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(reindented.doc().to_string(), "line0\n      line1");
    }

    #[test]
    fn custom_highlight_tags_support_hierarchical_dotted_fallback() {
        use damirror_view::MarkStyle;
        use gpui::rgb;

        let palette = HighlightStyle::catppuccin_mocha()
            .with_custom("rust.lifetime", MarkStyle::color(rgb(0xf5c2e7).into()));

        // Exact custom match
        assert!(
            palette
                .get(&HighlightTag::custom("rust.lifetime"))
                .is_some()
        );
        // Hierarchical dotted fallback -> `"function.method.async"` -> `"function"` -> built-in `FunctionName`
        assert!(std::ptr::eq(
            palette
                .get(&HighlightTag::custom("function.method.async"))
                .unwrap(),
            palette.get(&HighlightTag::FunctionName).unwrap(),
        ));
        // Hierarchical fallback to custom parent -> `"rust.lifetime.static"` -> `"rust.lifetime"`
        assert!(std::ptr::eq(
            palette
                .get(&HighlightTag::custom("rust.lifetime.static"))
                .unwrap(),
            palette.get(&HighlightTag::custom("rust.lifetime")).unwrap(),
        ));
    }

    #[test]
    fn incremental_provider_and_async_pushed_syntax_remap_across_edits() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountingIncrementalProvider(Arc<AtomicUsize>);
        impl SyntaxProvider for CountingIncrementalProvider {
            fn tokenize(&self, doc: &Text) -> Vec<Token> {
                vec![Token::new(0..doc.len_bytes(), HighlightTag::Keyword)]
            }
            fn parse_incremental(
                &self,
                old_doc: &Text,
                new_doc: &Text,
                changes: &damirror_state::ChangeSet,
                old_tokens: &[Token],
                old_tree: &SyntaxTree,
            ) -> ParseOutput {
                assert!(!changes.is_empty());
                assert_ne!(old_doc.len_bytes(), new_doc.len_bytes());
                assert!(!old_tokens.is_empty());
                assert!(!old_tree.is_empty());
                self.0.fetch_add(1, Ordering::SeqCst);
                let tokens = self.tokenize(new_doc);
                let tree = self.parse_tree(new_doc, &tokens);
                ParseOutput { tokens, tree }
            }
        }

        let inc_calls = Arc::new(AtomicUsize::new(0));
        let state = EditorState::create(
            "fn a() {}",
            language(CountingIncrementalProvider(Arc::clone(&inc_calls))),
        );
        assert_eq!(inc_calls.load(Ordering::SeqCst), 0);

        let edited = state
            .update(TransactionSpec::new().insert(0, "pub "))
            .unwrap()
            .into_state();
        assert_eq!(inc_calls.load(Ordering::SeqCst), 1);
        assert_eq!(edited.field::<SyntaxField>().len(), 1);

        // Async / off-UI-thread pushed syntax (`async_language` + `set_syntax_spec`)
        let async_state = EditorState::create("let value = 1;", async_language());
        assert!(async_state.field::<SyntaxField>().is_empty());

        let pushed = async_state
            .update(set_syntax_spec(
                [Token::new(4..9, HighlightTag::custom("variable.local"))],
                None,
            ))
            .unwrap()
            .into_state();
        assert_eq!(pushed.field::<SyntaxField>()[0].range, 4..9);

        // User types 6 bytes before `value` while background parser is busy -> token remaps to 10..15!
        let typed = pushed
            .update(TransactionSpec::new().insert(0, "/*a*/ "))
            .unwrap()
            .into_state();
        assert_eq!(typed.field::<SyntaxField>()[0].range, 10..15);
    }

    #[test]
    fn default_tree_builder_scales_linearly_on_large_document() {
        // 2,000 lines (~150,000 chars) packed with strings, comments, and braces.
        let mut big = String::with_capacity(160_000);
        for i in 0..2000 {
            big.push_str(&format!(
                "fn f{i}() {{ let s = \"{{not_a_brace_{i}}}\"; /* comment {{}} */ let x = {i}; }}\n"
            ));
        }
        let doc = Text::from(big);
        let tokens = RustTokenizer.tokenize(&doc);

        let started = std::time::Instant::now();
        let tree = SyntaxTree::from_tokens_and_delimiters(&doc, &tokens);
        let elapsed = started.elapsed();

        assert!(tree.len() > 2000);
        assert!(
            elapsed.as_millis() < 500,
            "O(N) tree build took {:?} on {} bytes",
            elapsed,
            doc.len_bytes()
        );
    }

    #[test]
    fn incremental_rust_tokenizer_matches_full_parse_across_tricky_edits() {
        let initial = concat!(
            "#[derive(Debug, Clone)]\n",
            "pub struct Demo<'a> {\n",
            "    name: &'a str,\n",
            "    raw: &'static str,\n",
            "}\n",
            "/* outer /* inner */ still comment */\n",
            "pub fn run() {\n",
            "    let s = r#\"multi\nline\nraw\"#;\n",
            "    let c = '\\'';\n",
            "    println!(\"{}\", s);\n",
            "}\n",
        );

        let mut state = EditorState::create(initial, rust_language());
        assert_eq!(
            state.field::<SyntaxField>().as_slice(),
            RustTokenizer.tokenize(state.doc()).as_slice()
        );

        let edits: Vec<TransactionSpec> = vec![
            // 1. Insert plain identifier in middle
            TransactionSpec::new().insert(35, "/* edited */ "),
            // 2. Open an unclosed block comment across lines, then close it
            TransactionSpec::new().insert(0, "/* open\n"),
            TransactionSpec::new().insert(14, " */ "),
            // 3. Delete a newline (line join)
            TransactionSpec::new().delete(23..24),
            // 4. Insert an attribute and later type its closing `]`
            TransactionSpec::new().insert(0, "#[cfg(test\n"),
            TransactionSpec::new().insert(10, ")]"),
            // 5. Append an unclosed block comment at EOF, then append text after it
            {
                let end = state.doc().len_bytes();
                TransactionSpec::new().insert(end, "/* eof comment\n")
            },
        ];

        for spec in edits {
            state = state.update(spec).unwrap().into_state();
            let expected = RustTokenizer.tokenize(state.doc());
            assert_eq!(
                state.field::<SyntaxField>().as_slice(),
                expected.as_slice(),
                "Rust incremental tokens diverged on doc:\n{}",
                state.doc()
            );
            let expected_tree = SyntaxTree::from_tokens_and_delimiters(state.doc(), &expected);
            assert_eq!(syntax_tree(&state).unwrap(), &expected_tree);
        }

        // Now append text AFTER the unclosed EOF block comment!
        let end = state.doc().len_bytes();
        state = state
            .update(TransactionSpec::new().insert(end, "fn still_commented() {}\n"))
            .unwrap()
            .into_state();
        let expected = RustTokenizer.tokenize(state.doc());
        assert_eq!(
            state.field::<SyntaxField>().as_slice(),
            expected.as_slice(),
            "Appending after unclosed EOF block comment must stay inside comment"
        );

        // Close it and append real code.
        let end = state.doc().len_bytes();
        state = state
            .update(TransactionSpec::new().insert(end, "*/\npub fn after() {}\n"))
            .unwrap()
            .into_state();
        let expected = RustTokenizer.tokenize(state.doc());
        assert_eq!(state.field::<SyntaxField>().as_slice(), expected.as_slice());
    }

    #[test]
    fn incremental_typst_tokenizer_matches_full_parse_across_tricky_edits() {
        let initial = concat!(
            "= Heading One\n",
            "#let x = 12pt\n",
            "Some *bold* text and $a + b$ math.\n",
            "```rust\n",
            "let z = 1;\n",
            "```\n",
            "/* block\ncomment */\n",
            "See @ref <label>\n",
        );

        let mut state = EditorState::create(initial, typst_language());
        assert_eq!(
            state.field::<SyntaxField>().as_slice(),
            TypstTokenizer.tokenize(state.doc()).as_slice()
        );

        let specs = [
            TransactionSpec::new().insert(0, "=="),
            TransactionSpec::new().insert(20, " $x$ "),
            TransactionSpec::new().insert(50, "```unclosed\n"),
            TransactionSpec::new().insert(62, "```\n"),
            TransactionSpec::new().delete(15..16),
        ];

        for spec in specs {
            state = state.update(spec).unwrap().into_state();
            let expected = TypstTokenizer.tokenize(state.doc());
            assert_eq!(
                state.field::<SyntaxField>().as_slice(),
                expected.as_slice(),
                "Typst incremental tokens diverged on doc:\n{}",
                state.doc()
            );
            let expected_tree = SyntaxTree::from_tokens_and_delimiters(state.doc(), &expected);
            assert_eq!(syntax_tree(&state).unwrap(), &expected_tree);
        }

        // Unclosed raw fence at EOF + append text
        let end = state.doc().len_bytes();
        state = state
            .update(TransactionSpec::new().insert(end, "```typst\n"))
            .unwrap()
            .into_state();
        let end = state.doc().len_bytes();
        state = state
            .update(TransactionSpec::new().insert(end, "#let inside_raw = 1\n"))
            .unwrap()
            .into_state();
        assert_eq!(
            state.field::<SyntaxField>().as_slice(),
            TypstTokenizer.tokenize(state.doc()).as_slice()
        );
    }

    #[test]
    fn large_doc_viewport_mode_recovers_on_shrink_and_preserves_lazy_tree() {
        // Exceed 256 KB threshold so RustTokenizer enters viewport-driven mode.
        let mut big = String::with_capacity(300_000);
        for i in 0..6_000 {
            big.push_str(&format!("pub fn f_{i}(x: usize) -> usize {{ x + {i} }}\n"));
        }
        assert!(big.len() > 256 * 1024);

        let state = EditorState::create(big.as_str(), rust_language());
        // Eager full-doc token list is deferred in huge-doc mode.
        assert!(state.field::<SyntaxField>().is_empty());

        // Lazy SyntaxTree still resolves accurately when explicitly queried.
        let tree = syntax_tree(&state).expect("SyntaxTreeField present");
        let mid_brace = big.find("{ x + 10 }").unwrap() + 2;
        assert!(tree.enclosing_of_kind(mid_brace, "BraceBlock").is_some());

        // Deleting back below 256 KB seamlessly re-populates SyntaxField.
        let shrunk = state
            .update(TransactionSpec::new().replace(0..state.doc().len_bytes(), "pub fn ok() {}\n"))
            .unwrap()
            .into_state();
        assert_eq!(
            shrunk.field::<SyntaxField>().as_slice(),
            RustTokenizer.tokenize(shrunk.doc()).as_slice()
        );
    }
}
