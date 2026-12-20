//! Headless GPUI end-to-end stress test for large documents (15,000 – 1,000,000 lines).
//!
//! Reproduces the exact README editor configuration (`basic_setup`, `rust_language`,
//! `bracket_matching`, `close_brackets`, `auto_indent`, `code_folding`, `lint_ext`,
//! `search_ext`, `theme`) under:
//! 1. Repeated 150-paragraph lorem ipsum paste bursts growing the document from 0 to 15,000+ lines.
//! 2. Interactive single-character typing, Enter, Backspace, and GPUI frame rendering on
//!    15,000-line and 50,000-line documents.
//! 3. Jump-scrolling and smooth wheel scrolling across a 50,000-line document.
//! 4. Editing 15,000 lines of structured Rust code with incremental syntax verification.
//! 5. 100k -> 500k line multi-megabyte pastes with immediate frame-1 cursor visibility.
//! 6. 1,000,000-line (~134 MB) rendering, exact `f64` 1px trackpad scrolling past `2^24 px`,
//!    typing/Enter/Backspace, `Cmd+A` selection rendering, and macOS `EntityInputHandler::text_for_range`
//!    OOB/EOF crash regression checks.
//! 7. Giant 500,000-line block fold rendering (`O(log R)` `HeightMap::set_range_height_f64`).
//! 8. 100 KB single wrapped minified line shaping and typing.
//! 9. Smooth upward scrolling through soft-wrapped paragraphs (scroll anchoring, no jumps).

use std::time::{Duration, Instant};

#[allow(dead_code, clippy::duplicate_mod)]
#[path = "../examples/code_ide.rs"]
mod code_ide_example;

use damirror::{
    Decoration, EditorState, EditorTheme, EditorView, Extension, IntoExtension, RangeEntry,
    RangeSet, TransactionSpec, UserEvent, auto_indent, basic_setup, bracket_matching,
    close_brackets, code_folding, decorations, highlight_selection_matches, lint_ext,
    rust_language, search_ext, select_all_spec, syntax_tree, theme,
};
use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, EntityInputHandler, KeyDownEvent, Keystroke,
    Modifiers, PlatformInput, WindowBounds, WindowOptions, point, px, size,
};

const LOREM_PARAGRAPHS: &[&str] = &[
    "Lorem ipsum dolor sit amet, consectetur adipiscing elit. Sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat. Duis aute irure dolor in reprehenderit in voluptate velit esse cillum dolore eu fugiat nulla pariatur.",
    "Excepteur sint occaecat cupidatat non proident, sunt in culpa qui officia deserunt mollit anim id est laborum. Pellentesque habitant morbi tristique senectus et netus et malesuada fames ac turpis egestas. Vestibulum tortor quam, feugiat vitae, ultricies eget, tempor sit amet, ante.",
    "Donec eu libero sit amet quam egestas semper. Aenean ultricies mi vitae est. Mauris placerat eleifend leo. Quisque sit amet est et sapien ullamcorper pharetra. Vestibulum erat wisi, condimentum sed, commodo vitae, ornare sit amet, wisi.",
    "Aenean fermentum, elit eget tincidunt condimentum, eros ipsum rutrum orci, sagittis tempus lacus enim ac dui. Donec non enim in turpis pulvinar facilisis. Ut felis. Praesent dapibus, neque id cursus faucibus, tortor neque egestas augue, eu vulputate magna eros eu erat.",
    "Aliquam erat volutpat. Nam dui mi, tincidunt quis, accumsan porttitor, facilisis luctus, metus. Phasellus ultrices nulla quis nibh. Quisque a lectus. Donec consectetuer ligula vulputate sem tristique cursus. Nam nulla quam, gravida non, commodo a, sodales sit amet, nisi.",
];

fn budget(debug_ms: u64, release_ms: u64) -> Duration {
    if cfg!(debug_assertions) {
        Duration::from_millis(debug_ms)
    } else {
        Duration::from_millis(release_ms)
    }
}

fn make_lorem_chunk(paragraphs: usize) -> String {
    let mut out = String::with_capacity(paragraphs * 320);
    for i in 0..paragraphs {
        out.push_str(LOREM_PARAGRAPHS[i % LOREM_PARAGRAPHS.len()]);
        out.push_str("\n\n");
    }
    out
}

fn make_rust_code(functions: usize) -> String {
    let mut out = String::with_capacity(functions * 160);
    for i in 0..functions {
        out.push_str(&format!(
            "/// Computes value for item {i}.\npub fn compute_{i}(x: usize) -> usize {{\n    let msg = \"item_{i}\";\n    x.wrapping_add({i} + msg.len())\n}}\n"
        ));
    }
    out
}

fn readme_extensions() -> Extension {
    (
        basic_setup(),
        rust_language(),
        bracket_matching(),
        close_brackets(),
        auto_indent(),
        code_folding(),
        lint_ext(),
        search_ext(),
        theme(EditorTheme::dark()),
    )
        .into_extension()
}

fn draw_frame(win: AnyWindowHandle, cx: &mut gpui::AsyncApp) -> Duration {
    let t0 = Instant::now();
    cx.update_window(win, |_, window, cx| {
        window.refresh();
        let _ = window.draw(cx);
    })
    .expect("headless GPUI draw frame succeeded");
    t0.elapsed()
}

fn main() {
    gpui_platform::headless().run(|cx: &mut App| {
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(960.0), px(720.0)));
        let init_state = EditorState::create("", readme_extensions());
        let win_task = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| EditorView::new(init_state, window, cx)),
        );

        cx.spawn(async move |cx| {
            let win = win_task.await.expect("open headless window");
            win.update(cx, |v, window, cx| v.focus(window, cx))
                .expect("focus editor");
            let any_win: AnyWindowHandle = win.into();
            let mut failures: Vec<String> = Vec::new();

            macro_rules! check {
                ($cond:expr, $($arg:tt)+) => {{
                    let ok: bool = $cond;
                    if !ok {
                        failures.push(format!("FAIL: {}", format!($($arg)+)));
                    }
                }};
            }

            // Warm up text system / Metal pipeline with one initial frame.
            let _ = draw_frame(any_win, cx);

            // -----------------------------------------------------------------
            // STRESS-001: Repeated 150-paragraph paste burst (0 -> 15,001 lines)
            // -----------------------------------------------------------------
            {
                let chunk_150 = make_lorem_chunk(150); // 300 lines (~42 KB) per paste
                let mut max_paste_dispatch = Duration::ZERO;
                let mut max_paste_frame = Duration::ZERO;
                let mut paste_10_dispatch = Duration::ZERO;
                let mut paste_50_dispatch = Duration::ZERO;

                for step in 1..=50usize {
                    let t0 = Instant::now();
                    win.update(cx, |v, _, cx| {
                        let end = v.state().doc().len_bytes();
                        let spec = TransactionSpec::new()
                            .insert(end, chunk_150.as_str())
                            .cursor(end + chunk_150.len())
                            .user_event(UserEvent::input_paste())
                            .scroll_into_view(true);
                        v.dispatch(spec, cx).expect("paste dispatch");
                    })
                    .expect("paste update");
                    let disp_t = t0.elapsed();
                    let frame_t = draw_frame(any_win, cx);

                    // The cursor at the end of the 150-paragraph wrapped paste MUST be
                    // immediately visible inside the viewport on that very first frame
                    // (no multi-frame scroll catch-up crawl).
                    let caret_visible_on_frame_1 = win
                        .update(cx, |v, _, _| {
                            let snap = v.layout_snapshot()?;
                            let main = v.state().selection().main();
                            let cb = snap.caret_bounds_for_offset(
                                main.head,
                                main.affinity,
                                v.state().doc(),
                                px(2.0),
                            )?;
                            Some(
                                cb.origin.y >= snap.bounds.origin.y
                                    && cb.origin.y + cb.size.height
                                        <= snap.bounds.origin.y + snap.bounds.size.height + px(1.0),
                            )
                        })
                        .unwrap()
                        .unwrap_or(false);
                    check!(
                        caret_visible_on_frame_1,
                        "paste #{step}: cursor was NOT visible inside viewport on frame 1!"
                    );

                    // Ignore frame #1 font-atlas warmup in the steady-state frame max.
                    if step > 1 {
                        max_paste_frame = max_paste_frame.max(frame_t);
                    }
                    max_paste_dispatch = max_paste_dispatch.max(disp_t);
                    if step == 10 {
                        paste_10_dispatch = disp_t;
                    }
                    if step == 50 {
                        paste_50_dispatch = disp_t;
                    }
                }

                let (final_lines, has_viewport_highlights) = win
                    .update(cx, |v, _, _| {
                        let doc = v.state().doc();
                        let decos = v.plugin_decorations(true);
                        let any_marks = decos.iter().any(|s| !s.is_empty());
                        (doc.len_lines(), any_marks)
                    })
                    .unwrap();

                eprintln!(
                    "[stress] 50x 150-para pastes ({final_lines} lines): p10={paste_10_dispatch:?}, p50={paste_50_dispatch:?}, max_dispatch={max_paste_dispatch:?}, max_frame={max_paste_frame:?}"
                );

                check!(
                    final_lines == 15_001,
                    "expected 15,001 lines after 50 pastes, got {final_lines}"
                );
                check!(
                    has_viewport_highlights,
                    "expected viewport syntax highlights to remain active on 15k-line doc"
                );
                let paste_budget = budget(80, 15);
                check!(
                    max_paste_dispatch <= paste_budget,
                    "paste dispatch exceeded budget: {max_paste_dispatch:?} > {paste_budget:?}"
                );
                let frame_budget = budget(100, 20);
                check!(
                    max_paste_frame <= frame_budget,
                    "paste draw_frame exceeded budget: {max_paste_frame:?} > {frame_budget:?}"
                );
            }

            // -----------------------------------------------------------------
            // STRESS-002: Typing at 15,001 lines via EntityInputHandler
            // -----------------------------------------------------------------
            {
                let mut max_type = Duration::ZERO;
                let mut max_frame = Duration::ZERO;
                let typed = "hello world";
                let start_len = win
                    .update(cx, |v, _, _| v.state().doc().len_bytes())
                    .unwrap();

                for ch in typed.chars() {
                    let s = ch.to_string();
                    let t0 = Instant::now();
                    win.update(cx, |v, window, cx| {
                        v.replace_text_in_range(None, &s, window, cx);
                    })
                    .expect("type 15k");
                    max_type = max_type.max(t0.elapsed());
                    max_frame = max_frame.max(draw_frame(any_win, cx));
                }

                let tail = win
                    .update(cx, |v, _, _| {
                        let doc = v.state().doc();
                        doc.slice_str(start_len..doc.len_bytes()).into_owned()
                    })
                    .unwrap();

                eprintln!(
                    "[stress] 15k lines typing: max_dispatch={max_type:?}, max_frame={max_frame:?}"
                );

                check!(
                    tail == typed,
                    "typed text mismatch at 15k lines: got {tail:?}"
                );
                let type_budget = budget(40, 8);
                check!(
                    max_type <= type_budget,
                    "15k typing dispatch exceeded budget: {max_type:?} > {type_budget:?}"
                );
                let frame_budget = budget(100, 20);
                check!(
                    max_frame <= frame_budget,
                    "15k typing draw_frame exceeded budget: {max_frame:?} > {frame_budget:?}"
                );
            }

            // -----------------------------------------------------------------
            // STRESS-003: 50,000-line document — jump-scroll, typing & wheel scroll
            // -----------------------------------------------------------------
            {
                let big_doc = make_lorem_chunk(25_000); // 50,001 lines (~6.7 MB)
                let big_state = EditorState::create(big_doc.as_str(), readme_extensions());
                win.update(cx, |v, _, cx| v.set_state(big_state, cx))
                    .expect("set 50k state");
                let first_frame = draw_frame(any_win, cx);

                // Jump cursor to the midpoint and verify frame draw stays virtualized.
                let mid_offset = win
                    .update(cx, |v, _, cx| {
                        let mid = v
                            .state()
                            .doc()
                            .floor_char_boundary(v.state().doc().len_bytes() / 2);
                        v.dispatch(
                            TransactionSpec::new().cursor(mid).scroll_into_view(true),
                            cx,
                        )
                        .expect("jump mid");
                        mid
                    })
                    .unwrap();
                let mid_frame = draw_frame(any_win, cx);
                let mid_caret_visible_frame_1 = win
                    .update(cx, |v, _, _| {
                        let snap = v.layout_snapshot()?;
                        let main = v.state().selection().main();
                        let cb = snap.caret_bounds_for_offset(
                            main.head,
                            main.affinity,
                            v.state().doc(),
                            px(2.0),
                        )?;
                        Some(
                            cb.origin.y >= snap.bounds.origin.y
                                && cb.origin.y + cb.size.height
                                    <= snap.bounds.origin.y + snap.bounds.size.height + px(1.0),
                        )
                    })
                    .unwrap()
                    .unwrap_or(false);
                check!(
                    mid_caret_visible_frame_1,
                    "50k jump-to-middle: cursor was NOT visible inside viewport on frame 1!"
                );

                let mut max_type_50k = Duration::ZERO;
                let mut max_frame_50k = Duration::ZERO;
                for ch in "damirror50k".chars() {
                    let s = ch.to_string();
                    let t0 = Instant::now();
                    win.update(cx, |v, window, cx| {
                        v.replace_text_in_range(None, &s, window, cx);
                    })
                    .expect("type 50k");
                    max_type_50k = max_type_50k.max(t0.elapsed());
                    max_frame_50k = max_frame_50k.max(draw_frame(any_win, cx));
                }

                let inserted = win
                    .update(cx, |v, _, _| {
                        v.state()
                            .doc()
                            .slice_str(mid_offset..(mid_offset + "damirror50k".len()))
                            .into_owned()
                    })
                    .unwrap();

                let mut max_scroll_frame = Duration::ZERO;
                for _ in 0..20 {
                    win.update(cx, |v, _, cx| v.scroll_by(px(400.0), cx))
                        .expect("scroll 50k");
                    max_scroll_frame = max_scroll_frame.max(draw_frame(any_win, cx));
                }

                eprintln!(
                    "[stress] 50k lines: first_frame={first_frame:?}, mid_frame={mid_frame:?}, max_type={max_type_50k:?}, max_frame={max_frame_50k:?}, max_scroll_frame={max_scroll_frame:?}"
                );

                check!(
                    inserted == "damirror50k",
                    "50k midpoint insert mismatch: got {inserted:?}"
                );
                let type_50k_budget = budget(80, 15);
                check!(
                    max_type_50k <= type_50k_budget,
                    "50k typing dispatch exceeded budget: {max_type_50k:?} > {type_50k_budget:?}"
                );
                let frame_budget = budget(100, 20);
                check!(
                    first_frame <= frame_budget
                        && mid_frame <= frame_budget
                        && max_frame_50k <= frame_budget
                        && max_scroll_frame <= frame_budget,
                    "50k frame budget exceeded: first={first_frame:?}, mid={mid_frame:?}, type_frame={max_frame_50k:?}, scroll={max_scroll_frame:?} (limit {frame_budget:?})"
                );
            }

            // -----------------------------------------------------------------
            // STRESS-004: 15,000 lines of real Rust code — editing + Enter + SyntaxTree
            // -----------------------------------------------------------------
            {
                let rust_src = make_rust_code(3_000); // 15,001 lines of structured Rust
                let rust_state = EditorState::create(rust_src.as_str(), readme_extensions());
                win.update(cx, |v, _, cx| v.set_state(rust_state, cx))
                    .expect("set 15k rust state");
                let _ = draw_frame(any_win, cx);

                // Place cursor inside a function body near the middle (`x.wrapping_add(...)`).
                let target_pos = win
                    .update(cx, |v, _, cx| {
                        let doc = v.state().doc();
                        let line_info = doc.line_info(7_503); // inside compute_1500
                        v.dispatch(
                            TransactionSpec::new()
                                .cursor(line_info.to)
                                .scroll_into_view(true),
                            cx,
                        )
                        .expect("cursor into rust fn");
                        line_info.to
                    })
                    .unwrap();
                let _ = draw_frame(any_win, cx);

                let mut max_rust_edit = Duration::ZERO;
                let mut max_rust_frame = Duration::ZERO;
                for text in ["\n", "let ", "y", " ", "=", " ", "42", ";"] {
                    let t0 = Instant::now();
                    win.update(cx, |v, window, cx| {
                        v.replace_text_in_range(None, text, window, cx);
                    })
                    .expect("edit rust");
                    max_rust_edit = max_rust_edit.max(t0.elapsed());
                    max_rust_frame = max_rust_frame.max(draw_frame(any_win, cx));
                }

                let (has_viewport_marks, inside_brace_block) = win
                    .update(cx, |v, _, _| {
                        let st = v.state();
                        let any_marks = v.plugin_decorations(true).iter().any(|s| !s.is_empty());
                        // Query lazy SyntaxTree explicitly to confirm on-demand build works!
                        let in_block = syntax_tree(st)
                            .and_then(|t| t.enclosing_of_kind(target_pos + 1, "BraceBlock"))
                            .is_some();
                        (any_marks, in_block)
                    })
                    .unwrap();

                eprintln!(
                    "[stress] 15k lines Rust code: max_edit={max_rust_edit:?}, max_frame={max_rust_frame:?}, viewport_marks={has_viewport_marks}, in_brace_block={inside_brace_block}"
                );

                check!(
                    has_viewport_marks,
                    "15k Rust viewport syntax highlights missing"
                );
                check!(
                    inside_brace_block,
                    "lazy SyntaxTree failed to locate enclosing BraceBlock on 15k Rust file"
                );
                let edit_budget = budget(60, 12);
                check!(
                    max_rust_edit <= edit_budget,
                    "15k Rust edit exceeded budget: {max_rust_edit:?} > {edit_budget:?}"
                );
                let frame_budget = budget(100, 20);
                check!(
                    max_rust_frame <= frame_budget,
                    "15k Rust frame exceeded budget: {max_rust_frame:?} > {frame_budget:?}"
                );
            }

            // -----------------------------------------------------------------
            // STRESS-005: 100k -> 500k lines (~67 MB) via 4x 100k-line pastes + typing + scroll
            // -----------------------------------------------------------------
            {
                let chunk_100k = make_lorem_chunk(50_000); // 100,000 lines (~13.4 MB)
                let t0 = Instant::now();
                let st_100k = EditorState::create(chunk_100k.as_str(), readme_extensions());
                let create_100k = t0.elapsed();
                win.update(cx, |v, _, cx| v.set_state(st_100k, cx))
                    .expect("set 100k state");
                let frame_100k = draw_frame(any_win, cx);

                let mut max_100k_paste_dispatch = Duration::ZERO;
                let mut max_100k_paste_frame = Duration::ZERO;
                for step in 1..=4usize {
                    let t0 = Instant::now();
                    win.update(cx, |v, _, cx| {
                        let end = v.state().doc().len_bytes();
                        let spec = TransactionSpec::new()
                            .insert(end, chunk_100k.as_str())
                            .cursor(end + chunk_100k.len())
                            .user_event(UserEvent::input_paste())
                            .scroll_into_view(true);
                        v.dispatch(spec, cx).expect("100k paste dispatch");
                    })
                    .expect("100k paste");
                    let disp_t = t0.elapsed();
                    let frame_t = draw_frame(any_win, cx);
                    max_100k_paste_dispatch = max_100k_paste_dispatch.max(disp_t);
                    max_100k_paste_frame = max_100k_paste_frame.max(frame_t);

                    let (lines, caret_ok) = win
                        .update(cx, |v, _, _| {
                            let lines = v.state().doc().len_lines();
                            let ok = v
                                .layout_snapshot()
                                .and_then(|snap| {
                                    let main = v.state().selection().main();
                                    let cb = snap.caret_bounds_for_offset(
                                        main.head,
                                        main.affinity,
                                        v.state().doc(),
                                        px(2.0),
                                    )?;
                                    Some(
                                        cb.origin.y >= snap.bounds.origin.y
                                            && cb.origin.y + cb.size.height
                                                <= snap.bounds.origin.y
                                                    + snap.bounds.size.height
                                                    + px(1.0),
                                    )
                                })
                                .unwrap_or(false);
                            (lines, ok)
                        })
                        .unwrap();
                    eprintln!(
                        "  [500k] paste +{step} ({lines} lines): dispatch={disp_t:?}, draw_frame={frame_t:?}, caret_visible={caret_ok}"
                    );
                    check!(
                        caret_ok,
                        "500k paste #{step}: cursor was NOT visible on frame 1!"
                    );
                }

                // Type 10 characters + Enter at 500,001 lines (~67 MB).
                let mut max_type_500k = Duration::ZERO;
                let mut max_enter_500k = Duration::ZERO;
                let mut max_frame_500k = Duration::ZERO;
                for ch in "hello 500k".chars() {
                    let s = ch.to_string();
                    let t0 = Instant::now();
                    win.update(cx, |v, window, cx| {
                        v.replace_text_in_range(None, &s, window, cx);
                    })
                    .expect("type 500k");
                    max_type_500k = max_type_500k.max(t0.elapsed());
                    max_frame_500k = max_frame_500k.max(draw_frame(any_win, cx));
                }
                {
                    let t0 = Instant::now();
                    win.update(cx, |v, window, cx| {
                        v.replace_text_in_range(None, "\n", window, cx);
                    })
                    .expect("enter 500k");
                    max_enter_500k = max_enter_500k.max(t0.elapsed());
                    max_frame_500k = max_frame_500k.max(draw_frame(any_win, cx));
                }

                let mut max_scroll_500k = Duration::ZERO;
                for _ in 0..10 {
                    win.update(cx, |v, _, cx| v.scroll_by(px(-400.0), cx))
                        .expect("scroll 500k");
                    max_scroll_500k = max_scroll_500k.max(draw_frame(any_win, cx));
                }

                eprintln!(
                    "[stress] 500k lines (~67 MB): create_100k={create_100k:?}, frame_100k={frame_100k:?}, max_100k_paste={max_100k_paste_dispatch:?}, max_type={max_type_500k:?}, enter={max_enter_500k:?}, max_frame={max_frame_500k:?}, max_scroll={max_scroll_500k:?}"
                );

                let type_500k_budget = budget(25, 5);
                check!(
                    max_type_500k <= type_500k_budget,
                    "500k typing dispatch exceeded budget: {max_type_500k:?} > {type_500k_budget:?}"
                );
                let frame_500k_budget = budget(100, 20);
                check!(
                    max_frame_500k <= frame_500k_budget
                        && max_scroll_500k <= frame_500k_budget
                        && max_100k_paste_frame <= frame_500k_budget,
                    "500k frame budget exceeded: frame={max_frame_500k:?}, scroll={max_scroll_500k:?}, paste_frame={max_100k_paste_frame:?}"
                );
            }

            // -----------------------------------------------------------------
            // STRESS-006: 1,000,000 lines (~134 MB) — f64 1px scroll precision,
            // typing at EOF, Cmd+A rendering, and macOS `text_for_range` crash guard
            // -----------------------------------------------------------------
            {
                let line = "pub fn million_line_entry(v: usize) -> usize { v.wrapping_add(42) } // stress test row with realistic width for wrapping and lexing\n";
                let mut doc_1m = String::with_capacity(1_000_000 * line.len());
                for _ in 0..1_000_000 {
                    doc_1m.push_str(line);
                }
                let st_1m = EditorState::create(
                    doc_1m,
                    (readme_extensions(), highlight_selection_matches()),
                );
                win.update(cx, |v, _, cx| v.set_state(st_1m, cx))
                    .expect("set 1M state");
                let _ = draw_frame(any_win, cx);

                // Jump to line 999,990 (scroll_y_f64 > 22,000,000 px, past f32's 2^24 limit!).
                let target_off = win
                    .update(cx, |v, _, cx| {
                        let off = v.state().doc().line_info(999_990).to;
                        v.dispatch(
                            TransactionSpec::new().cursor(off).scroll_into_view(true),
                            cx,
                        )
                        .expect("jump 1M");
                        off
                    })
                    .unwrap();
                let jump_1m_frame = draw_frame(any_win, cx);

                let (scroll_before, caret_1m_ok) = win
                    .update(cx, |v, _, _| {
                        let ok = v
                            .layout_snapshot()
                            .and_then(|snap| {
                                let main = v.state().selection().main();
                                let cb = snap.caret_bounds_for_offset(
                                    main.head,
                                    main.affinity,
                                    v.state().doc(),
                                    px(2.0),
                                )?;
                                Some(
                                    cb.origin.y >= snap.bounds.origin.y
                                        && cb.origin.y + cb.size.height
                                            <= snap.bounds.origin.y
                                                + snap.bounds.size.height
                                                + px(1.0),
                                )
                            })
                            .unwrap_or(false);
                        (v.scroll_y_f64(), ok)
                    })
                    .unwrap();
                check!(
                    caret_1m_ok,
                    "1M jump to line 999,990: cursor was NOT visible on frame 1!"
                );
                check!(
                    scroll_before > 16_777_216.0,
                    "expected scroll_y_f64 > 2^24 px to test f64 precision, got {scroll_before}"
                );

                // 10× 1px trackpad scroll deltas past 2^24 px MUST move by exact -10.0 px!
                for _ in 0..10 {
                    win.update(cx, |v, _, cx| v.scroll_by(px(-1.0), cx))
                        .expect("1px scroll 1M");
                }
                let scroll_after = win.update(cx, |v, _, _| v.scroll_y_f64()).unwrap();
                let scroll_delta = scroll_before - scroll_after;
                check!(
                    (scroll_delta - 10.0).abs() < 0.05,
                    "f64 subpixel scroll failed past 2^24 px: moved {scroll_delta} px instead of 10.0 px"
                );
                let scroll_1m_frame = draw_frame(any_win, cx);

                // Type + Enter at line 999,990.
                let mut max_type_1m = Duration::ZERO;
                let mut max_frame_1m = Duration::ZERO;
                for s in ["a", "b", "c", "\n", "d"] {
                    let t0 = Instant::now();
                    win.update(cx, |v, window, cx| {
                        v.replace_text_in_range(None, s, window, cx);
                    })
                    .expect("type 1M");
                    max_type_1m = max_type_1m.max(t0.elapsed());
                    max_frame_1m = max_frame_1m.max(draw_frame(any_win, cx));
                }

                // Reproduce exact macOS NSTextInputClient `text_for_range` crash conditions:
                // OOB range past EOF and huge 100M-code-unit range must NOT panic, must cap
                // output size, and must leave `actual_range = None` when clamped so
                // `gpui_platform_macos` never dereferences a NULL `actualRange` pointer!
                let (oob_ok, huge_ok, exact_ok) = win
                    .update(cx, |v, window, cx| {
                        let mut adjusted_oob = None;
                        let oob_res = v.text_for_range(
                            (target_off + 999_999)..(target_off + 1_000_050),
                            &mut adjusted_oob,
                            window,
                            cx,
                        );
                        let oob_ok = oob_res.is_none() && adjusted_oob.is_none();

                        let mut adjusted_huge = None;
                        let huge_res = v.text_for_range(0..100_000_000, &mut adjusted_huge, window, cx);
                        let huge_ok = huge_res.is_none() && adjusted_huge.is_none();

                        let mut adjusted_exact = None;
                        let exact_res = v.text_for_range(0..10, &mut adjusted_exact, window, cx);
                        let exact_ok =
                            exact_res.is_some() && adjusted_exact == Some(0..10);
                        (oob_ok, huge_ok, exact_ok)
                    })
                    .unwrap();
                check!(oob_ok, "text_for_range OOB did not return (None, None)");
                check!(
                    huge_ok,
                    "text_for_range oversized range must return (None, None) cleanly!"
                );
                check!(exact_ok, "text_for_range valid short range failed");

                // Cmd+A selecting all 134 MB + draw_frame must stay fast (no 134 MB slice copy).
                let t_sel_all = Instant::now();
                win.update(cx, |v, _, cx| {
                    let spec = select_all_spec(v.state());
                    v.dispatch(spec, cx).expect("select all 1M");
                })
                .expect("select all");
                let sel_all_frame = draw_frame(any_win, cx);
                let sel_all_total = t_sel_all.elapsed();

                eprintln!(
                    "[stress] 1M lines (~134 MB): jump_frame={jump_1m_frame:?}, scroll_frame={scroll_1m_frame:?}, max_type={max_type_1m:?}, max_frame={max_frame_1m:?}, cmd_a_total={sel_all_total:?}"
                );
                check!(
                    max_type_1m <= budget(30, 6),
                    "1M typing dispatch exceeded budget: {max_type_1m:?}"
                );
                check!(
                    jump_1m_frame <= budget(150, 25)
                        && scroll_1m_frame <= budget(120, 20)
                        && max_frame_1m <= budget(120, 20)
                        && sel_all_frame <= budget(120, 20),
                    "1M frame budget exceeded: jump={jump_1m_frame:?}, scroll={scroll_1m_frame:?}, type_frame={max_frame_1m:?}, sel_all={sel_all_frame:?}"
                );
            }

            // -----------------------------------------------------------------
            // STRESS-007: Giant 500,000-line block fold rendering (`O(log R)`)
            // -----------------------------------------------------------------
            {
                let mut doc_fold = String::with_capacity(500_100 * 12);
                for _ in 0..500_100 {
                    doc_fold.push_str("fold line!\n");
                }
                let fold_doc_tmp = damirror::Text::from(doc_fold.as_str());
                let f_from = fold_doc_tmp.line_info(10).from;
                let f_to = fold_doc_tmp.line_info(500_010).to;
                let giant_fold = decorations(RangeSet::of([RangeEntry::new(
                    f_from,
                    f_to,
                    Decoration::replace_block(None),
                )]));
                let st_fold = EditorState::create(doc_fold, (basic_setup(), giant_fold));
                win.update(cx, |v, _, cx| v.set_state(st_fold, cx))
                    .expect("set giant fold state");
                let fold_frame = draw_frame(any_win, cx);
                eprintln!("[stress] 500k-line giant fold frame: {fold_frame:?}");
                check!(
                    fold_frame <= budget(120, 25),
                    "500k-line giant fold frame exceeded budget: {fold_frame:?}"
                );
            }

            // -----------------------------------------------------------------
            // STRESS-008: 100 KB single wrapped minified line shaping + typing
            // -----------------------------------------------------------------
            {
                let minified = "const x = 12345; ".repeat(6_000); // ~102 KB on 1 line
                let st_min = EditorState::create(minified, readme_extensions());
                win.update(cx, |v, _, cx| v.set_state(st_min, cx))
                    .expect("set 100KB minified state");
                let min_frame = draw_frame(any_win, cx);
                let t_type = Instant::now();
                win.update(cx, |v, window, cx| {
                    v.replace_text_in_range(None, "!", window, cx);
                })
                .expect("type minified");
                let min_type_t = t_type.elapsed();
                let min_frame2 = draw_frame(any_win, cx);
                eprintln!(
                    "[stress] 100KB single minified line: frame1={min_frame:?}, type={min_type_t:?}, frame2={min_frame2:?}"
                );
                check!(
                    min_frame <= budget(250, 60) && min_frame2 <= budget(250, 60),
                    "100KB single-line shaping froze: frame1={min_frame:?}, frame2={min_frame2:?}"
                );
            }

            // -----------------------------------------------------------------
            // STRESS-009: Real `examples/code_ide.rs` (`CodeIdeApp`) on >120k lines
            //             (async linter, streaming fold gutter, incremental open search)
            // -----------------------------------------------------------------
            {
                let ide_win_task = cx.update(|cx| {
                    cx.open_window(
                        WindowOptions {
                            window_bounds: Some(WindowBounds::Windowed(bounds)),
                            ..Default::default()
                        },
                        |window, cx| cx.new(|cx| code_ide_example::CodeIdeApp::new(window, cx)),
                    )
                });
                let ide_win = ide_win_task.await.expect("open code_ide window");
                let ide_any: AnyWindowHandle = ide_win.into();
                let _ = draw_frame(ide_any, cx);

                // Build ~122k lines of repeated Rust sample (~4.4 MB, ~4,800 TODO/.unwrap() hits).
                let sample_once = ide_win
                    .update(cx, |app, _, cx| app.editor.read(cx).state().doc().to_string())
                    .unwrap();
                let mut big_rust = String::with_capacity(sample_once.len() * 2_400);
                for _ in 0..2_400 {
                    big_rust.push_str(&sample_once);
                }

                let t_paste = Instant::now();
                ide_win
                    .update(cx, |app, _, cx| {
                        app.editor.update(cx, |v, cx| {
                            let end = v.state().doc().len_bytes();
                            v.dispatch(
                                TransactionSpec::new()
                                    .insert(end, big_rust.as_str())
                                    .cursor(end + big_rust.len())
                                    .user_event(UserEvent::input_paste())
                                    .scroll_into_view(true),
                                cx,
                            )
                            .expect("paste big rust into code_ide");
                        });
                    })
                    .unwrap();
                let paste_disp = t_paste.elapsed();
                let paste_frame = draw_frame(ide_any, cx);

                // Type rapidly (including an unclosed `{` to stress DefaultFoldService + FoldGutter!).
                let mut max_type_disp = Duration::ZERO;
                let mut max_type_frame = Duration::ZERO;
                for ch in ["a", "b", "c", "d", "{", "\n", "x"] {
                    let t0 = Instant::now();
                    ide_win
                        .update(cx, |app, window, cx| {
                            app.editor.update(cx, |v, cx| {
                                v.replace_text_in_range(None, ch, window, cx);
                            });
                        })
                        .unwrap();
                    max_type_disp = max_type_disp.max(t0.elapsed());
                    max_type_frame = max_type_frame.max(draw_frame(ide_any, cx));
                }

                // Wait for debounced background linter (250ms) to deliver capped diagnostics off UI thread.
                let mut diag_count = 0usize;
                for _ in 0..80 {
                    diag_count = ide_win
                        .update(cx, |app, _, cx| {
                            app.editor
                                .read(cx)
                                .state()
                                .field::<damirror::LintField>()
                                .counts()
                                .total()
                        })
                        .unwrap();
                    if diag_count >= 100 {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(10))
                        .await;
                }

                // Type again AFTER 500 diagnostics are active in LintField (tests remap + merge speed!).
                let mut max_type_with_diags = Duration::ZERO;
                for ch in ["p", "q", "r"] {
                    let t0 = Instant::now();
                    ide_win
                        .update(cx, |app, window, cx| {
                            app.editor.update(cx, |v, cx| {
                                v.replace_text_in_range(None, ch, window, cx);
                            });
                        })
                        .unwrap();
                    max_type_with_diags = max_type_with_diags.max(t0.elapsed());
                    let _ = draw_frame(ide_any, cx);
                }

                // Open Search panel on the 122k-line Rust doc and type while Search is open!
                ide_win
                    .update(cx, |app, _, cx| {
                        app.editor.update(cx, |v, cx| {
                            v.dispatch(
                                TransactionSpec::new()
                                    .effect(damirror::OpenSearch(Some("TokenMetrics".into()))),
                                cx,
                            )
                            .expect("open search on 122k code_ide");
                        });
                    })
                    .unwrap();
                let _ = draw_frame(ide_any, cx);

                let mut max_type_search_open = Duration::ZERO;
                for ch in ["1", "2", "3"] {
                    let t0 = Instant::now();
                    ide_win
                        .update(cx, |app, window, cx| {
                            app.editor.update(cx, |v, cx| {
                                v.replace_text_in_range(None, ch, window, cx);
                            });
                        })
                        .unwrap();
                    max_type_search_open = max_type_search_open.max(t0.elapsed());
                    let _ = draw_frame(ide_any, cx);
                }

                // Close search bar before the 150k-line Lorem test.
                ide_win
                    .update(cx, |app, _, cx| {
                        app.editor.update(cx, |v, cx| {
                            v.dispatch(TransactionSpec::new().effect(damirror::CloseSearch), cx)
                                .expect("close search");
                        });
                    })
                    .unwrap();

                let (line_count, byte_count) = ide_win
                    .update(cx, |app, _, cx| {
                        let doc = app.editor.read(cx).state().doc();
                        (doc.len_lines(), doc.len_bytes())
                    })
                    .unwrap();

                // Measure 150k lines (~20.5 MB) of wrapped lorem ipsum inside CodeIdeApp!
                let big_lorem = make_lorem_chunk(75_000);
                let t_lorem_paste = Instant::now();
                ide_win
                    .update(cx, |app, _, cx| {
                        app.editor.update(cx, |v, cx| {
                            let len = v.state().doc().len_bytes();
                            v.dispatch(
                                TransactionSpec::new()
                                    .replace(0..len, big_lorem.as_str())
                                    .cursor(big_lorem.len())
                                    .user_event(UserEvent::input_paste())
                                    .scroll_into_view(true),
                                cx,
                            )
                            .expect("replace with 150k lorem");
                        });
                    })
                    .unwrap();
                let lorem_paste_disp = t_lorem_paste.elapsed();
                let lorem_paste_frame = draw_frame(ide_any, cx);

                let mut max_lorem_type_disp = Duration::ZERO;
                let mut max_lorem_type_frame = Duration::ZERO;
                for ch in ["x", "y", "z"] {
                    let t0 = Instant::now();
                    ide_win
                        .update(cx, |app, window, cx| {
                            app.editor.update(cx, |v, cx| {
                                v.replace_text_in_range(None, ch, window, cx);
                            });
                        })
                        .unwrap();
                    max_lorem_type_disp = max_lorem_type_disp.max(t0.elapsed());
                    max_lorem_type_frame = max_lorem_type_frame.max(draw_frame(ide_any, cx));
                }

                // Measure cached FoldGutter blink/hover frames (no doc mutation).
                let blink_frame = draw_frame(ide_any, cx);

                eprintln!(
                    "[stress] code_ide Rust ({line_count} lines, {} KB, {diag_count} async diags): paste_disp={paste_disp:?}, paste_frame={paste_frame:?}, max_type={max_type_disp:?}, max_type_with_diags={max_type_with_diags:?}, max_type_search_open={max_type_search_open:?}, max_type_frame={max_type_frame:?}",
                    byte_count / 1024
                );
                eprintln!(
                    "[stress] code_ide Lorem (150k lines, {} KB): paste_disp={lorem_paste_disp:?}, paste_frame={lorem_paste_frame:?}, max_type={max_lorem_type_disp:?}, max_type_frame={max_lorem_type_frame:?}, blink_frame={blink_frame:?}",
                    big_lorem.len() / 1024
                );

                check!(
                    (100..=500).contains(&diag_count),
                    "code_ide async linter should cap diagnostics cleanly (got {diag_count})"
                );
                let ide_type_budget = budget(15, 3);
                check!(
                    max_type_disp <= ide_type_budget
                        && max_type_with_diags <= ide_type_budget
                        && max_type_search_open <= budget(25, 5)
                        && max_lorem_type_disp <= ide_type_budget,
                    "code_ide typing dispatch exceeded budget: rust={max_type_disp:?}, with_diags={max_type_with_diags:?}, search_open={max_type_search_open:?}, lorem={max_lorem_type_disp:?}"
                );
                let ide_frame_budget = budget(120, 20);
                check!(
                    paste_frame <= ide_frame_budget
                        && max_type_frame <= ide_frame_budget
                        && lorem_paste_frame <= ide_frame_budget
                        && max_lorem_type_frame <= ide_frame_budget,
                    "code_ide frame exceeded budget: paste={paste_frame:?}, type={max_type_frame:?}, lorem_paste={lorem_paste_frame:?}, lorem_type={max_lorem_type_frame:?}"
                );
            }

            // -----------------------------------------------------------------
            // STRESS-010: 2,000,000 lines — select bottom-to-top, Control+Shift+Down,
            //             Shift+Down / Shift+PageDown deselect, O(1) Alt+Down move,
            //             unbounded Shift+Alt+Down duplicate & coalesced bulk indent/comment
            // -----------------------------------------------------------------
            {
                let mut doc_2m = String::with_capacity(2_000_000 * 24);
                for i in 0..2_000_000usize {
                    if i == 0 {
                        doc_2m.push_str("first line of 2m file\n");
                    } else if i == 1_999_999 {
                        doc_2m.push_str("last line of 2m file\n");
                    } else {
                        doc_2m.push_str("line payload 0123456789\n");
                    }
                }
                let st_2m = EditorState::create(doc_2m, readme_extensions());
                win.update(cx, |v, _, cx| v.set_state(st_2m, cx))
                    .expect("set 2M state");
                let _ = draw_frame(any_win, cx);

                // Jump to EOF, then select from bottom all the way to line 0 (`Cmd+Shift+Up`).
                let doc_len_2m = win
                    .update(cx, |v, _, cx| {
                        let end = v.state().doc().len_bytes();
                        v.dispatch(
                            TransactionSpec::new().cursor(end).scroll_into_view(true),
                            cx,
                        )
                        .expect("cursor to EOF 2M");
                        end
                    })
                    .unwrap();
                let _ = draw_frame(any_win, cx);

                let t_sel_top = Instant::now();
                win.update(cx, |v, _, cx| {
                    let spec = damirror::move_doc_boundary_spec(v.state(), false, true);
                    v.dispatch(spec, cx).expect("select bottom-to-top 2M");
                })
                .unwrap();
                let sel_top_frame = draw_frame(any_win, cx);
                let sel_top_total = t_sel_top.elapsed();

                // 1. Dispatch `Control + Shift + Down` directly through GPUI window input:
                //    must be cleanly consumed (`!propagate`) so it NEVER leaks into macOS
                //    `NSTextInputContext::handleEvent:` with a 2M-line selection!
                let t_ctrl = Instant::now();
                let ctrl_ev = PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke {
                        modifiers: Modifiers {
                            control: true,
                            shift: true,
                            ..Default::default()
                        },
                        key: "down".into(),
                        key_char: None,
                    },
                    is_held: true,
                    prefer_character_input: false,
                });
                let ctrl_res = cx
                    .update_window(any_win, |_, window, cx| window.dispatch_event(ctrl_ev, cx))
                    .expect("dispatch Ctrl+Shift+Down");
                let ctrl_elapsed = t_ctrl.elapsed();
                check!(
                    !ctrl_res.propagate,
                    "Control+Shift+Down must stop propagation inside EditorView (prevent macOS NSTextInputContext stall)"
                );

                // 2. Stray macOS PUA function-key text (`\u{F701}`) via `replace_text_in_range`
                //    must NOT wipe the 2M-line selection.
                win.update(cx, |v, window, cx| {
                    v.replace_text_in_range(None, "\u{F701}", window, cx);
                })
                .unwrap();
                let still_intact = win
                    .update(cx, |v, _, _| v.state().doc().len_bytes() == doc_len_2m)
                    .unwrap();
                check!(still_intact, "stray macOS function-key codepoint wiped 2M doc!");

                // 3. Fast deselect from top with `Shift+Down` (20×) + `Shift+PageDown` (5×).
                let mut max_shift_down = Duration::ZERO;
                let mut max_shift_frame = Duration::ZERO;
                for _ in 0..20 {
                    let t0 = Instant::now();
                    win.update(cx, |v, window, cx| {
                        let spec = v.move_vertically(true, 1, true, window);
                        v.dispatch(spec, cx).expect("Shift+Down 2M");
                    })
                    .unwrap();
                    max_shift_down = max_shift_down.max(t0.elapsed());
                    max_shift_frame = max_shift_frame.max(draw_frame(any_win, cx));
                }
                let mut max_shift_pgdn = Duration::ZERO;
                for _ in 0..5 {
                    let t0 = Instant::now();
                    win.update(cx, |v, window, cx| {
                        let steps = v.page_row_steps();
                        let spec = v.move_vertically(true, steps, true, window);
                        v.dispatch(spec, cx).expect("Shift+PageDown 2M");
                    })
                    .unwrap();
                    max_shift_pgdn = max_shift_pgdn.max(t0.elapsed());
                    max_shift_frame = max_shift_frame.max(draw_frame(any_win, cx));
                }

                // 4. `Alt+Down` / `Alt+Up` (`move_line_down_spec` / `move_line_up_spec`) on
                //    ~1,999,900 selected lines must be O(1) (~80 bytes, zero 250 MB copy!).
                let t_move_2m = Instant::now();
                let moved_ok = win
                    .update(cx, |v, _, cx| {
                        // Select lines 0..=1_999_998 (leaving line 1_999_999 below to swap with).
                        let doc = v.state().doc();
                        let penultimate_end = doc.line_info(1_999_998).to;
                        v.dispatch(
                            TransactionSpec::new().selection(damirror::EditorSelection::single(
                                penultimate_end,
                                0,
                            )),
                            cx,
                        )
                        .expect("select 1.999M lines");
                        let down_spec =
                            damirror::move_line_down_spec(v.state()).expect("move_line_down 2M");
                        v.dispatch(down_spec, cx).expect("dispatch move_line_down 2M");
                        let l0_after = v.state().doc().line_text(0).into_owned();
                        let up_spec =
                            damirror::move_line_up_spec(v.state()).expect("move_line_up 2M");
                        v.dispatch(up_spec, cx).expect("dispatch move_line_up 2M");
                        let l0_restored = v.state().doc().line_text(0).into_owned();
                        l0_after == "last line of 2m file"
                            && l0_restored == "first line of 2m file"
                    })
                    .unwrap();
                let move_2m_elapsed = t_move_2m.elapsed();

                // 5. `Shift+Alt+Down` (via real GPUI `KeyDownEvent`!) on a single line AND on a
                //    750,000-line (~18 MiB) block inside the 2M-line doc must actually duplicate
                //    lines (no silent cap!), and coalesced bulk `indent_more`, `indent_less`,
                //    and `toggle_line_comment` on 100,000 lines must all edit cleanly & fast.
                let base_lines = win
                    .update(cx, |v, _, cx| {
                        let base = v.state().doc().len_lines();
                        v.dispatch(
                            TransactionSpec::new()
                                .selection(damirror::EditorSelection::cursor(0)),
                            cx,
                        )
                        .expect("cursor at 0");
                        base
                    })
                    .unwrap();
                let t_dup_single = Instant::now();
                let dup_key_ev = PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke {
                        modifiers: Modifiers {
                            shift: true,
                            alt: true,
                            ..Default::default()
                        },
                        key: "down".into(),
                        key_char: None,
                    },
                    is_held: false,
                    prefer_character_input: false,
                });
                let dup_key_res = cx
                    .update_window(any_win, |_, window, cx| window.dispatch_event(dup_key_ev, cx))
                    .expect("dispatch Shift+Alt+Down");
                let dup_single_elapsed = t_dup_single.elapsed();
                let (dup_single_ok, dup_block_ok, dup_block_elapsed, bulk_ops_ok, bulk_ops_elapsed) =
                    win.update(cx, |v, _, cx| {
                        let single_ok = !dup_key_res.propagate
                            && v.state().doc().len_lines() == base_lines + 1
                            && v.state().doc().line_text(0) == "first line of 2m file"
                            && v.state().doc().line_text(1) == "first line of 2m file";

                        // Undo the single-line duplicate back to `base_lines`.
                        let undo_spec = damirror::undo_spec(v.state()).expect("undo dup single");
                        v.dispatch(undo_spec, cx).expect("dispatch undo single");

                        // Duplicate a 750,000-line (~18 MiB) block inside the 2M-line doc.
                        let t_dup_block = Instant::now();
                        let end_750k = v.state().doc().line_info(749_999).to;
                        v.dispatch(
                            TransactionSpec::new()
                                .selection(damirror::EditorSelection::single(0, end_750k)),
                            cx,
                        )
                        .expect("select 750k lines");
                        let dup_block_spec = damirror::copy_line_down_spec(v.state());
                        v.dispatch(dup_block_spec, cx)
                            .expect("dispatch 750k copy_line_down");
                        let block_ok = v.state().doc().len_lines() == base_lines + 750_000
                            && v.state().doc().line_text(750_000) == "first line of 2m file";
                        let dup_block_elapsed = t_dup_block.elapsed();

                        // Undo the 750k duplicate in O(log N).
                        let undo_block = damirror::undo_spec(v.state()).expect("undo 750k dup");
                        v.dispatch(undo_block, cx).expect("dispatch undo 750k dup");

                        // Coalesced bulk indent_more + indent_less + toggle_line_comment (2x)
                        // on 100,000 contiguous lines inside the 2M-line doc.
                        let t_bulk = Instant::now();
                        let end_100k = v.state().doc().line_info(99_999).to;
                        let orig_l0 = v.state().doc().line_text(0).into_owned();
                        let orig_l99999 = v.state().doc().line_text(99_999).into_owned();
                        let orig_l100000 = v.state().doc().line_text(100_000).into_owned();
                        v.dispatch(
                            TransactionSpec::new()
                                .selection(damirror::EditorSelection::single(0, end_100k)),
                            cx,
                        )
                        .expect("select 100k lines");

                        let ind_more = damirror::indent_more_spec(v.state());
                        v.dispatch(ind_more, cx).expect("100k indent_more");
                        let ind_more_ok = v.state().doc().line_text(0) == format!("    {orig_l0}")
                            && v.state().doc().line_text(99_999) == format!("    {orig_l99999}")
                            && v.state().doc().line_text(100_000) == orig_l100000;

                        let ind_less =
                            damirror::indent_less_spec(v.state()).expect("100k indent_less");
                        v.dispatch(ind_less, cx).expect("dispatch 100k indent_less");
                        let ind_less_ok = v.state().doc().line_text(0) == orig_l0
                            && v.state().doc().line_text(99_999) == orig_l99999;

                        let c1 = damirror::toggle_line_comment_spec(v.state());
                        v.dispatch(c1, cx).expect("100k comment");
                        let commented_ok = v.state().doc().line_text(0)
                            == format!("// {orig_l0}")
                            && v.state().doc().line_text(99_999) == format!("// {orig_l99999}")
                            && v.state().doc().line_text(100_000) == orig_l100000;

                        let c2 = damirror::toggle_line_comment_spec(v.state());
                        v.dispatch(c2, cx).expect("100k uncomment");
                        let uncommented_ok = v.state().doc().line_text(0) == orig_l0
                            && v.state().doc().line_text(99_999) == orig_l99999;

                        let bulk_elapsed = t_bulk.elapsed();
                        (
                            single_ok,
                            block_ok,
                            dup_block_elapsed,
                            ind_more_ok && ind_less_ok && commented_ok && uncommented_ok,
                            bulk_elapsed,
                        )
                    })
                    .unwrap();

                eprintln!(
                    "[stress] 2M lines selection: sel_top={sel_top_total:?} (frame={sel_top_frame:?}), ctrl_shift_down={ctrl_elapsed:?}, max_shift_down={max_shift_down:?}, max_shift_pgdn={max_shift_pgdn:?}, max_frame={max_shift_frame:?}, move_2m_up_down={move_2m_elapsed:?}, dup_single={dup_single_elapsed:?}, dup_750k={dup_block_elapsed:?}, bulk_100k_4ops={bulk_ops_elapsed:?}"
                );

                check!(moved_ok, "O(1) move_line_down/up on 2M lines did not swap lines accurately");
                check!(dup_single_ok, "Shift+Alt+Down single-line duplicate failed on 2M-line doc");
                check!(dup_block_ok, "Shift+Alt+Down 750k-line (~18 MiB) duplicate failed on 2M-line doc");
                check!(bulk_ops_ok, "coalesced 100k-line indent/dedent/comment/uncomment failed on 2M-line doc");
                check!(
                    max_shift_down <= budget(20, 4)
                        && max_shift_pgdn <= budget(40, 8)
                        && move_2m_elapsed <= budget(40, 8)
                        && dup_single_elapsed <= budget(40, 8)
                        && dup_block_elapsed <= budget(2_500, 350)
                        && bulk_ops_elapsed <= budget(4_000, 600),
                    "2M-line selection ops exceeded budget: shift_down={max_shift_down:?}, pgdn={max_shift_pgdn:?}, move_2m={move_2m_elapsed:?}, dup_single={dup_single_elapsed:?}, dup_750k={dup_block_elapsed:?}, bulk_100k={bulk_ops_elapsed:?}"
                );
            }

            // -----------------------------------------------------------------
            // STRESS-011: smooth upward scrolling through soft-wrapped paragraphs.
            //             Lines entering from the top are measured for the first time;
            //             content already on screen must move by exactly the scroll delta
            //             (no jumps from estimated -> measured height corrections).
            // -----------------------------------------------------------------
            {
                let st_wrap = EditorState::create(make_lorem_chunk(2_000), readme_extensions());
                win.update(cx, |v, _, cx| v.set_state(st_wrap, cx))
                    .expect("set wrapped lorem state");
                let _ = draw_frame(any_win, cx);
                win.update(cx, |v, _, cx| {
                    let end = v.state().doc().len_bytes();
                    v.dispatch(TransactionSpec::new().cursor(end).scroll_into_view(true), cx)
                        .expect("cursor to EOF wrapped");
                })
                .unwrap();
                for _ in 0..3 {
                    let _ = draw_frame(any_win, cx);
                }

                let visible_tops = |v: &EditorView| -> Vec<(usize, f32)> {
                    v.layout_snapshot()
                        .map(|snap| {
                            snap.visible_lines
                                .iter()
                                .map(|vl| (vl.line_info.index, f32::from(vl.origin.y)))
                                .collect()
                        })
                        .unwrap_or_default()
                };

                let step = 60.0f32;
                let mut max_jump = 0.0f32;
                let mut compared = 0usize;
                let mut max_scroll_up_frame = Duration::ZERO;
                for _ in 0..60 {
                    let (before, scroll_before) = win
                        .update(cx, |v, _, _| (visible_tops(v), v.scroll_y_f64()))
                        .unwrap();
                    if scroll_before < f64::from(step) * 4.0 {
                        break;
                    }
                    win.update(cx, |v, _, cx| v.scroll_by(px(-step), cx))
                        .expect("scroll up wrapped");
                    max_scroll_up_frame = max_scroll_up_frame.max(draw_frame(any_win, cx));
                    let after = win.update(cx, |v, _, _| visible_tops(v)).unwrap();
                    for (line, y_after) in &after {
                        if let Some((_, y_before)) = before.iter().find(|(l, _)| l == line) {
                            let moved = y_after - y_before;
                            max_jump = max_jump.max((moved - step).abs());
                            compared += 1;
                        }
                    }
                }

                eprintln!(
                    "[stress] wrapped scroll-up: compared_lines={compared}, max_jump={max_jump:.2}px, max_frame={max_scroll_up_frame:?}"
                );
                check!(compared > 0, "wrapped scroll-up compared no lines");
                check!(
                    max_jump <= 0.5,
                    "scrolling up through wrapped lines jumped by {max_jump:.2}px (content on screen must move by exactly the scroll delta)"
                );
                check!(
                    max_scroll_up_frame <= budget(60, 12),
                    "wrapped scroll-up frame exceeded budget: {max_scroll_up_frame:?}"
                );
            }

            if !failures.is_empty() {
                for f in &failures {
                    eprintln!("{f}");
                }
                panic!(
                    "e2e_stress_large_doc failed with {} error(s)",
                    failures.len()
                );
            }

            eprintln!("[stress] ALL 11 large-document & million-line E2E stress scenarios PASSED!");
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
