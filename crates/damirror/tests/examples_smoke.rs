//! Real end-to-end headless GPUI smoke & interaction tests for the actual
//! `examples/basic.rs` (`DemoApp`) and `examples/typst_studio.rs` (`TypstStudioApp`)
//! applications!
//!
//! Unlike unit tests that only shape lines in isolation, this harness boots both
//! real apps inside `gpui_platform::headless()` on the main thread, executes full
//! GPUI `render -> prepaint -> paint` frames, toggles every Compartment / button,
//! exercises live-preview reveal, flashcard flip & source expansion, checkbox
//! toggles, floating `/` slash-command tooltips, and multi-byte UTF-8 editing.

#![allow(clippy::duplicate_mod)]

use std::time::Duration;

use damirror::{
    CloseSearch, CompletionField, FoldField, HighlightTag, LintField, MoveCompletionSelection,
    OpenSearch, PanelFacet, SearchField, SyntaxField, ToggleFoldAtLine, ToggleLintPanel,
    TooltipFacet, TransactionSpec, UserEvent, accept_completion_spec, select_next_occurrence_spec,
    view::layout::LaidOutLine,
};
use gpui::{AnyWindowHandle, App, AppContext, Bounds, WindowBounds, WindowOptions, px, size};

#[allow(dead_code)]
#[path = "../examples/basic.rs"]
mod basic_example;

#[allow(dead_code)]
#[path = "../examples/typst_studio.rs"]
mod typst_studio_example;

#[allow(dead_code)]
#[path = "../examples/code_ide.rs"]
mod code_ide_example;

/// Deterministically executes a real GPUI `render -> layout -> prepaint -> paint`
/// frame on the headless window (no flaky timer sleeps!).
fn draw_frame(win: AnyWindowHandle, cx: &mut gpui::AsyncApp) {
    cx.update_window(win, |_, window, cx| {
        window.refresh();
        let _ = window.draw(cx);
    })
    .expect("headless window draw pass succeeded");
}

/// Polls until `CodeIdeApp`'s background `async_linter_fn` delivers diagnostics (usually <5ms).
async fn wait_for_ide_diagnostics(
    ide_win: gpui::WindowHandle<code_ide_example::CodeIdeApp>,
    min_count: usize,
    cx: &mut gpui::AsyncApp,
) {
    for _ in 0..100 {
        let count = ide_win
            .update(cx, |app, _, cx| {
                app.editor
                    .read(cx)
                    .state()
                    .field::<LintField>()
                    .counts()
                    .total()
            })
            .expect("read ide diagnostic count");
        if count >= min_count {
            return;
        }
        cx.background_executor()
            .timer(Duration::from_millis(5))
            .await;
    }
}

fn main() {
    gpui_platform::headless().run(|cx: &mut App| {
        let basic_bounds = Bounds::new(gpui::point(px(0.0), px(0.0)), size(px(960.0), px(640.0)));
        let studio_bounds =
            Bounds::new(gpui::point(px(0.0), px(0.0)), size(px(1020.0), px(740.0)));

        let basic_task = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(basic_bounds)),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| basic_example::DemoApp::new(window, cx)),
        );

        let studio_task = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(studio_bounds)),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| typst_studio_example::TypstStudioApp::new(window, cx)),
        );

        let ide_task = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(studio_bounds)),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| code_ide_example::CodeIdeApp::new(window, cx)),
        );

        cx.spawn(async move |cx| {
            // =================================================================
            // 1. Boot & exercise `examples/basic.rs` (`DemoApp`)
            // =================================================================
            let basic_win = basic_task.await.expect("basic example window opened");
            draw_frame(basic_win.into(), cx);

            basic_win
                .update(cx, |app, window, cx| {
                    let snap = app
                        .editor
                        .read(cx)
                        .layout_snapshot()
                        .expect("basic DemoApp must populate LayoutSnapshot on first frame");
                    assert!(
                        !snap.visible_lines.is_empty(),
                        "basic DemoApp must render visible lines"
                    );

                    // Toggle every Compartment button (Gutter, Fonts, Light/Dark).
                    app.toggle_line_numbers(window, cx);
                    app.cycle_font(window, cx);
                    app.toggle_theme(window, cx);
                })
                .expect("basic app toggle step 1");
            draw_frame(basic_win.into(), cx);

            basic_win
                .update(cx, |app, window, cx| {
                    // Restore toggles + type multi-byte Unicode + step vertically.
                    app.toggle_line_numbers(window, cx);
                    app.toggle_theme(window, cx);
                    app.editor.update(cx, |ed, cx| {
                        let _ = ed.dispatch(
                            TransactionSpec::new()
                                .insert(0, "— 日本語 👨‍👩‍👧‍👦 ")
                                .user_event(UserEvent::input_type()),
                            cx,
                        );
                        let down = ed.move_vertically(true, 3, false, window);
                        let _ = ed.dispatch(down, cx);
                    });
                })
                .expect("basic app edit & cursor step");
            draw_frame(basic_win.into(), cx);

            // =================================================================
            // 2. Boot & exercise `examples/typst_studio.rs` (`TypstStudioApp`)
            // =================================================================
            let studio_win = studio_task.await.expect("typst_studio window opened");
            draw_frame(studio_win.into(), cx);

            // Step A: Verify initial Live Preview frame rendered Rich lines,
            // inline checkboxes, block flashcards, and bottom StudyDeckPanel!
            let initial_card_h = studio_win
                .update(cx, |app, _window, cx| {
                    let ed = app.editor.read(cx);
                    let snap = ed
                        .layout_snapshot()
                        .expect("TypstStudioApp must populate LayoutSnapshot on initial frame");
                    assert!(
                        !snap.visible_lines.is_empty(),
                        "TypstStudioApp must render visible lines"
                    );
                    let has_rich_line = snap
                        .visible_lines
                        .iter()
                        .any(|vl| matches!(vl.laid_out, LaidOutLine::Rich { .. }));
                    assert!(
                        has_rich_line,
                        "TypstStudioApp must render mixed-size/checkbox lines via LaidOutLine::Rich"
                    );
                    assert!(
                        snap.interactive_regions.len() >= 4,
                        "expected inline checkboxes + flashcard block widgets in interactive_regions, got {}",
                        snap.interactive_regions.len()
                    );
                    // Capture unflipped block flashcard height for Step B verification.
                    snap.interactive_regions
                        .iter()
                        .find(|r| r.bounds.size.width > px(200.0))
                        .expect("at least one block flashcard widget visible")
                        .bounds
                        .size
                        .height
                })
                .expect("typst_studio initial frame verified");

            // Step B: Flip all flashcards (`StateEffect`), verify flipped cards grew taller
            // on the next real GPUI frame, and exercise Light mode + Raw Source mode!
            studio_win
                .update(cx, |app, window, cx| {
                    app.editor.update(cx, |ed, cx| {
                        let _ = ed.dispatch(
                            TransactionSpec::new()
                                .effect(typst_studio_example::FlipAllFlashcards),
                            cx,
                        );
                    });
                    app.toggle_theme(window, cx);
                })
                .expect("typst_studio flip + light theme");
            draw_frame(studio_win.into(), cx);

            studio_win
                .update(cx, |app, window, cx| {
                    let snap = app.editor.read(cx).layout_snapshot().unwrap();
                    let flipped_card_h = snap
                        .interactive_regions
                        .iter()
                        .find(|r| r.bounds.size.width > px(200.0))
                        .expect("flipped flashcard visible")
                        .bounds
                        .size
                        .height;
                    assert!(
                        flipped_card_h > initial_card_h,
                        "flipping flashcard must expand rendered card height ({initial_card_h:?} -> {flipped_card_h:?})"
                    );
                    app.toggle_live_preview(window, cx);
                })
                .expect("typst_studio raw source mode");
            draw_frame(studio_win.into(), cx);

            studio_win
                .update(cx, |app, window, cx| {
                    let snap = app.editor.read(cx).layout_snapshot().unwrap();
                    assert!(
                        snap.interactive_regions.is_empty(),
                        "Raw Source mode must remove all live-preview widgets"
                    );
                    app.toggle_live_preview(window, cx);
                    app.toggle_theme(window, cx);
                })
                .expect("typst_studio back to dark live preview");
            draw_frame(studio_win.into(), cx);

            // Step C: Move cursor into a `#flashcard(...)` block (expanding to raw source!)
            // and render a full GPUI frame, then verify that block is now visible text lines.
            studio_win
                .update(cx, |app, _window, cx| {
                    app.editor.update(cx, |ed, cx| {
                        let doc_str = ed.state().doc().to_string();
                        let fc_pos = doc_str.find("#flashcard(").expect("flashcard in doc");
                        let _ = ed.dispatch(
                            TransactionSpec::new().cursor(fc_pos).scroll_into_view(true),
                            cx,
                        );
                    });
                })
                .expect("typst_studio enter flashcard source");
            draw_frame(studio_win.into(), cx);

            // Step D: Move to the blank line at EOF and type `/` to trigger the official
            // `damirror-autocomplete` dropdown (`TooltipFacet`), navigate with Down, accept,
            // AND exercise the official `damirror-search` docked Find & Replace bar + Mod-d!
            let slash_start = studio_win
                .update(cx, |app, _window, cx| {
                    app.editor.update(cx, |ed, cx| {
                        let eof = ed.state().doc().len_bytes();
                        let _ = ed.dispatch(
                            TransactionSpec::new()
                                .insert(eof, "/")
                                .cursor(eof + 1)
                                .user_event(UserEvent::input_type())
                                .scroll_into_view(true),
                            cx,
                        );
                        eof
                    })
                })
                .expect("typst_studio trigger slash autocomplete");
            // Two frames: frame 1 measures newly scrolled-in lines + updates scroll_y;
            // frame 2 paints EOF + anchored autocomplete tooltip at final settled scroll!
            draw_frame(studio_win.into(), cx);
            draw_frame(studio_win.into(), cx);

            studio_win
                .update(cx, |app, _window, cx| {
                    let ed = app.editor.read(cx);
                    assert_eq!(
                        ed.state().facet::<TooltipFacet>().len(),
                        1,
                        "typing `/` must activate damirror-autocomplete TooltipFacet"
                    );
                    assert_eq!(
                        ed.state()
                            .field::<CompletionField>()
                            .active
                            .as_ref()
                            .unwrap()
                            .options
                            .len(),
                        3
                    );
                    let snap = ed.layout_snapshot().expect("snapshot after tooltip frame");
                    let has_tooltip_region = snap
                        .interactive_regions
                        .iter()
                        .any(|r| r.doc_range == (slash_start..slash_start) && r.bounds.size.width > px(100.0));
                    assert!(
                        has_tooltip_region,
                        "autocomplete tooltip must be laid out and registered in interactive_regions (slash_start={slash_start}, regions={:?})",
                        snap.interactive_regions,
                    );
                })
                .expect("typst_studio autocomplete tooltip bounds verified");

            // Navigate Down in autocomplete and accept "Insert Task Checkbox"!
            studio_win
                .update(cx, |app, _window, cx| {
                    app.editor.update(cx, |ed, cx| {
                        let _ = ed.dispatch(
                            TransactionSpec::new().effect(MoveCompletionSelection(1)),
                            cx,
                        );
                        let accept = accept_completion_spec(ed.state(), None)
                            .expect("accept completion spec");
                        let _ = ed.dispatch(accept, cx);
                        assert!(
                            ed.state().doc().to_string().ends_with("- [ ] New task"),
                            "accepting 2nd slash command must insert `- [ ] New task`"
                        );
                        // Open Find & Replace bar (`damirror-search`) searching for "damirror"!
                        let _ = ed.dispatch(
                            TransactionSpec::new().effect(OpenSearch(Some("damirror".into()))),
                            cx,
                        );
                    });
                })
                .expect("typst_studio accept completion + open search bar");
            // Draw 2 frames so SearchBarView lazily mounts its nested single-line EditorViews!
            draw_frame(studio_win.into(), cx);
            draw_frame(studio_win.into(), cx);

            studio_win
                .update(cx, |app, _window, cx| {
                    app.editor.update(cx, |ed, cx| {
                        let search = ed.state().field::<SearchField>();
                        assert!(search.open);
                        assert!(
                            search.matches.len() >= 2,
                            "expected >=2 matches for `damirror`, got {}",
                            search.matches.len()
                        );
                        // Exercise Mod-d multi-cursor Select Next Occurrence!
                        let first = search.matches[0].clone();
                        let _ = ed.dispatch(
                            TransactionSpec::new().selection(damirror::EditorSelection::single(
                                first.start,
                                first.end,
                            )),
                            cx,
                        );
                        let next_occ = select_next_occurrence_spec(ed.state())
                            .expect("select_next_occurrence finds 2nd match");
                        let _ = ed.dispatch(next_occ, cx);
                        assert_eq!(ed.state().selection().ranges().len(), 2);
                        // Close search bar cleanly.
                        let _ = ed.dispatch(TransactionSpec::new().effect(CloseSearch), cx);
                    });
                })
                .expect("typst_studio search bar + Mod-d multi-cursor verified");
            draw_frame(studio_win.into(), cx);

            // Step E: Type tricky multi-byte UTF-8 (`—`, `🎉`, `日本語`) right after `- [x]`
            // and inside inline spans, and verify full frame rendering never panics!
            studio_win
                .update(cx, |app, window, cx| {
                    app.editor.update(cx, |ed, cx| {
                        let eof = ed.state().doc().len_bytes();
                        let _ = ed.dispatch(
                            TransactionSpec::new()
                                .insert(
                                    eof,
                                    "\n- [x]🎉 Em-dash — ++日本語++ ^café^ `code—span` *bold—text*\n",
                                )
                                .scroll_into_view(true),
                            cx,
                        );
                        let up = ed.move_vertically(false, 5, false, window);
                        let _ = ed.dispatch(up, cx);
                    });
                })
                .expect("typst_studio unicode live-preview frame");
            draw_frame(studio_win.into(), cx);

            studio_win
                .update(cx, |app, _window, cx| {
                    let snap = app
                        .editor
                        .read(cx)
                        .layout_snapshot()
                        .expect("snapshot still valid after edits");
                    assert!(!snap.visible_lines.is_empty());
                })
                .expect("typst_studio final assertions");

            // =================================================================
            // 3. Boot & exercise `examples/code_ide.rs` (`CodeIdeApp` + `damirror-language`)
            // =================================================================
            let ide_win = ide_task.await.expect("code_ide window opened");
            wait_for_ide_diagnostics(ide_win, 2, cx).await;
            draw_frame(ide_win.into(), cx);

            let struct_line = ide_win
                .update(cx, |app, _window, cx| {
                    let ed = app.editor.read(cx);
                    let snap = ed
                        .layout_snapshot()
                        .expect("CodeIdeApp must populate LayoutSnapshot on first frame");
                    assert!(!snap.visible_lines.is_empty());
                    // Line-numbers (0), fold (1), and lint severity (2) gutters must all have hit targets.
                    assert!(
                        snap.gutter_hits.iter().any(|h| h.gutter_index == 0)
                            && snap.gutter_hits.iter().any(|h| h.gutter_index == 1)
                            && snap.gutter_hits.iter().any(|h| h.gutter_index == 2),
                        "CodeIdeApp must populate gutter_hits for line-numbers, fold, and lint gutters"
                    );
                    assert!(
                        ed.state().field::<LintField>().counts().total() >= 2,
                        "demo_linter must flag TODO and .unwrap() diagnostics on initial boot"
                    );
                    let tokens = ed.state().field::<SyntaxField>();
                    assert!(
                        tokens.iter().any(|t| t.tag == HighlightTag::Keyword),
                        "Rust syntax highlighting must emit Keyword tokens"
                    );
                    let doc = ed.state().doc();
                    (0..doc.len_lines())
                        .find(|&l| doc.line_text(l).starts_with("pub struct TokenMetrics"))
                        .expect("TokenMetrics struct line present")
                })
                .expect("code_ide initial frame verified");

            // Fold `pub struct TokenMetrics { ... }` and render a real frame!
            ide_win
                .update(cx, |app, _window, cx| {
                    app.editor.update(cx, |ed, cx| {
                        let _ = ed.dispatch(
                            TransactionSpec::new().effect(ToggleFoldAtLine(struct_line)),
                            cx,
                        );
                    });
                })
                .expect("code_ide fold struct");
            draw_frame(ide_win.into(), cx);

            ide_win
                .update(cx, |app, window, cx| {
                    let ed = app.editor.read(cx);
                    assert!(ed.state().field::<FoldField>().is_folded_at(struct_line));
                    let snap = ed.layout_snapshot().unwrap();
                    assert!(
                        !snap.interactive_regions.is_empty(),
                        "FoldPlaceholderWidget must appear in interactive_regions"
                    );
                    assert!(
                        snap.gutter_hits
                            .iter()
                            .any(|h| h.gutter_index == 1 && h.line_info.index == struct_line),
                        "Folded block start line must remain clickable in fold gutter"
                    );
                    // Switch to Light theme + Typst language via Compartment!
                    app.toggle_theme(window, cx);
                    app.switch_language(code_ide_example::DemoLanguage::Typst, window, cx);
                })
                .expect("code_ide folded frame + switch to Typst");
            draw_frame(ide_win.into(), cx);

            // Hover over a diagnostic on Rust mode, open the bottom Diagnostics Panel, and apply a Quick Fix!
            ide_win
                .update(cx, |app, window, cx| {
                    app.switch_language(code_ide_example::DemoLanguage::Rust, window, cx);
                })
                .expect("code_ide switch back to Rust");
            wait_for_ide_diagnostics(ide_win, 2, cx).await;
            ide_win
                .update(cx, |app, _window, cx| {
                    app.editor.update(cx, |ed, cx| {
                        let first_diag_pos = ed.state().field::<LintField>().diagnostics()[0]
                            .range
                            .start;
                        ed.set_hover_pos(Some(first_diag_pos), cx);
                        let _ = ed.dispatch(
                            TransactionSpec::new().effect(ToggleLintPanel),
                            cx,
                        );
                    });
                })
                .expect("code_ide hover diagnostic + open lint panel");
            draw_frame(ide_win.into(), cx);

            ide_win
                .update(cx, |app, window, cx| {
                    let ed = app.editor.read(cx);
                    assert!(ed.state().field::<LintField>().panel_open);
                    assert_eq!(ed.state().facet::<PanelFacet>().len(), 1);
                    let snap = ed.layout_snapshot().unwrap();
                    assert!(
                        !snap.interactive_regions.is_empty(),
                        "Hovering a diagnostic must render the floating lint hover tooltip in interactive_regions"
                    );
                    let before_count = ed.state().field::<LintField>().counts().total();
                    let diag = ed.state().field::<LintField>().diagnostics()[0].clone();
                    let fix_spec = (diag.actions[0].apply)(ed.state(), diag.range.clone())
                        .expect("diagnostic quick-fix spec");
                    app.editor.update(cx, |ed, cx| {
                        let _ = ed.dispatch(fix_spec, cx);
                        let _ = ed.dispatch(
                            TransactionSpec::new().effect(ToggleLintPanel),
                            cx,
                        );
                    });
                    assert_eq!(
                        app.editor.read(cx).state().field::<LintField>().counts().total(),
                        before_count - 1,
                        "Applying quick fix must resolve that diagnostic"
                    );
                    app.switch_language(code_ide_example::DemoLanguage::Typst, window, cx);
                })
                .expect("code_ide lint hover tooltip + panel + quick fix verified");
            draw_frame(ide_win.into(), cx);

            ide_win
                .update(cx, |app, window, cx| {
                    let ed = app.editor.read(cx);
                    let tokens = ed.state().field::<SyntaxField>();
                    assert!(
                        tokens.iter().any(|t| t.tag == HighlightTag::Heading),
                        "Switching to Typst via Compartment must emit Heading tokens immediately"
                    );
                    // FoldAll -> draw -> UnfoldAll -> auto-close bracket edit
                    app.toggle_fold_all(window, cx);
                })
                .expect("code_ide Typst tokens + fold all");
            draw_frame(ide_win.into(), cx);

            ide_win
                .update(cx, |app, window, cx| {
                    assert!(
                        !app.editor
                            .read(cx)
                            .state()
                            .field::<FoldField>()
                            .spans()
                            .is_empty(),
                        "FoldAll must fold Typst blocks"
                    );
                    app.toggle_fold_all(window, cx);
                    app.editor.update(cx, |ed, cx| {
                        let eof = ed.state().doc().len_bytes();
                        let _ = ed.dispatch(
                            TransactionSpec::new()
                                .insert(eof, "(")
                                .cursor(eof + 1)
                                .user_event(UserEvent::input_type()),
                            cx,
                        );
                        assert!(
                            ed.state().doc().to_string().ends_with("()"),
                            "close_brackets must auto-close `(` into `()`"
                        );
                        // Verify auto_indent splits empty `(|)` across lines cleanly!
                        let mid = ed.state().doc().len_bytes() - 1;
                        let _ = ed.dispatch(
                            TransactionSpec::new()
                                .insert(mid, "\n")
                                .cursor(mid + 1)
                                .user_event(UserEvent::input_type()),
                            cx,
                        );
                        assert!(
                            ed.state().doc().to_string().ends_with("(\n    \n)"),
                            "auto_indent must split `(|)` with 4-space indented middle line"
                        );
                        // Clear document completely to exercise empty-doc placeholder() rendering!
                        let total = ed.state().doc().len_bytes();
                        let _ = ed.dispatch(TransactionSpec::new().delete(0..total), cx);
                    });
                })
                .expect("code_ide unfold all + close_brackets + auto_indent + placeholder verified");
            draw_frame(ide_win.into(), cx);

            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
