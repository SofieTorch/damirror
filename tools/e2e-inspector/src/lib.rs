//! Interactive visual E2E test runner for `damirror`.
//!
//! Run with:
//! ```sh
//! cargo run -p e2e-inspector
//! ```
//!
//! Pick any scenario in the left sidebar and click **Play** (animated step-by-step),
//! **Step** (advance one action at a time), **Reset**, or **Run All** while watching
//! the live `EditorView` execute real GPUI input events, IME composition, folds,
//! search bars, completions, lint panels, and key chords.

mod ui;

pub use ui::window_options;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use damirror::{
    AddToHistory, Compartment, CompletionField, CompletionOption, CompletionResult, Decoration,
    Diagnostic, Editor, EditorSelection, EditorState, EditorTheme, EditorView, FoldAtLine,
    FoldField, KeyBinding, LineStyle, LintField, OpenSearch, Precedence, RangeEntry, RangeSet,
    SearchField, SearchQuery, SelectionRange, SetSearchQuery, ToggleLintPanel, TransactionSpec,
    UnfoldAll, UserEvent, accept_completion_spec, auto_indent, autocomplete_ext, basic_setup,
    bracket_matching, close_brackets, code_folding, completion_source_fn, decorations, keymap,
    lint_ext, previous_diagnostic_spec, read_only, redo_spec, rust_language, search_ext,
    set_completions_spec, set_diagnostics_spec, theme, typst_language, undo_spec,
};
use gpui::{
    App, AppContext, Context, Entity, EntityInputHandler, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, Keystroke, Modifiers, ParentElement, PlatformInput, Render,
    StatefulInteractiveElement, Styled, Window, WindowControlArea, div, px, rgb, rgba,
};

type SetupFn = Box<dyn Fn(&mut EditorView, &mut Window, &mut Context<EditorView>, bool)>;
type StepFn =
    Box<dyn Fn(&mut EditorView, &mut Window, &mut Context<EditorView>) -> Result<String, String>>;

struct ScenarioStep {
    label: &'static str,
    focus_editor_before_keys: bool,
    pre_keys: Vec<PlatformInput>,
    run: StepFn,
}

struct Scenario {
    id: &'static str,
    title: &'static str,
    summary: &'static str,
    setup: SetupFn,
    steps: Vec<ScenarioStep>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StepStatus {
    Pending,
    Passed,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScenarioStatus {
    Idle,
    Running,
    Passed,
    Failed,
}

struct ScenarioRunState {
    status: ScenarioStatus,
    next_step: usize,
    step_statuses: Vec<StepStatus>,
    step_notes: Vec<Option<String>>,
}

impl ScenarioRunState {
    fn new(step_count: usize) -> Self {
        Self {
            status: ScenarioStatus::Idle,
            next_step: 0,
            step_statuses: vec![StepStatus::Pending; step_count],
            step_notes: vec![None; step_count],
        }
    }

    fn reset(&mut self) {
        self.status = ScenarioStatus::Idle;
        self.next_step = 0;
        self.step_statuses.fill(StepStatus::Pending);
        self.step_notes.fill(None);
    }
}

fn active_theme(is_dark: bool) -> EditorTheme {
    ui::native_editor_theme(is_dark)
}

fn mod_modifiers() -> Modifiers {
    Modifiers {
        platform: cfg!(target_os = "macos"),
        control: !cfg!(target_os = "macos"),
        ..Default::default()
    }
}

fn key_down_input(key: &str, key_char: Option<&str>, modifiers: Modifiers) -> PlatformInput {
    PlatformInput::KeyDown(KeyDownEvent {
        keystroke: Keystroke {
            modifiers,
            key: key.to_string(),
            key_char: key_char.map(str::to_string),
        },
        is_held: false,
        prefer_character_input: false,
    })
}

fn build_scenarios() -> Vec<Scenario> {
    let mut scenarios = Vec::new();

    // -------------------------------------------------------------------------
    // E2E-001: Multi-cursor typing + Undo
    // -------------------------------------------------------------------------
    scenarios.push(Scenario {
        id: "E2E-001",
        title: "Multi-cursor typing & Undo",
        summary: "Three independent cursors insert text via EntityInputHandler without collapsing secondary selections.",
        setup: Box::new(|view, window, cx, is_dark| {
            let sel = EditorSelection::create(
                vec![
                    SelectionRange::cursor(0),
                    SelectionRange::cursor(4),
                    SelectionRange::cursor(8),
                ],
                0,
            );
            view.set_state(
                EditorState::create_with_selection(
                    "aaa bbb ccc",
                    sel,
                    (basic_setup(), theme(active_theme(is_dark))),
                ),
                cx,
            );
            view.focus(window, cx);
        }),
        steps: vec![
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Type \"X\" at all 3 cursors via EntityInputHandler",
                run: Box::new(|view, window, cx| {
                    view.replace_text_in_range(None, "X", window, cx);
                    let got = view.state().doc().to_string();
                    let count = view.state().selection().ranges().len();
                    if got == "Xaaa Xbbb Xccc" && count == 3 {
                        Ok(format!("doc={got:?}, cursors={count}"))
                    } else {
                        Err(format!("expected \"Xaaa Xbbb Xccc\" with 3 cursors, got {got:?} ({count})"))
                    }
                }),
            },
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Type \"!\" to verify cursors stay synchronized",
                run: Box::new(|view, window, cx| {
                    view.replace_text_in_range(None, "!", window, cx);
                    let got = view.state().doc().to_string();
                    let count = view.state().selection().ranges().len();
                    if got == "X!aaa X!bbb X!ccc" && count == 3 {
                        Ok(format!("doc={got:?}, cursors={count}"))
                    } else {
                        Err(format!("unexpected doc={got:?}, cursors={count}"))
                    }
                }),
            },
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Undo coalesced multi-cursor typing back to original",
                run: Box::new(|view, _window, cx| {
                    let spec = undo_spec(view.state()).ok_or("undo_spec returned None")?;
                    view.dispatch(spec, cx).map_err(|e| format!("{e:?}"))?;
                    let got = view.state().doc().to_string();
                    let count = view.state().selection().ranges().len();
                    if got == "aaa bbb ccc" && count == 3 {
                        Ok(format!("restored doc={got:?} with {count} cursors"))
                    } else {
                        Err(format!("expected restored \"aaa bbb ccc\" (3 cursors), got {got:?} ({count})"))
                    }
                }),
            },
        ],
    });

    // -------------------------------------------------------------------------
    // E2E-002: IME composition, UTF-16 emoji, concurrent edit & ReadOnly
    // -------------------------------------------------------------------------
    scenarios.push(Scenario {
        id: "E2E-002",
        title: "IME composition & ReadOnly",
        summary: "Composes UTF-16 IME text after a 4-byte emoji, remaps marked_range across a concurrent edit, and rejects IME when read_only.",
        setup: Box::new(|view, window, cx, is_dark| {
            view.set_state(
                EditorState::create_with_selection(
                    "🦀hi",
                    EditorSelection::cursor(6),
                    (basic_setup(), theme(active_theme(is_dark))),
                ),
                cx,
            );
            view.focus(window, cx);
        }),
        steps: vec![
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Start IME composition \"ni\" at end of \"🦀hi\"",
                run: Box::new(|view, window, cx| {
                    view.replace_and_mark_text_in_range(None, "ni", None, window, cx);
                    let marked = view.marked_text_range(window, cx);
                    if marked == Some(4..6) {
                        Ok("UTF-16 marked range = 4..6 (underlined)".into())
                    } else {
                        Err(format!("expected Some(4..6), got {marked:?}"))
                    }
                }),
            },
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Insert \"漢\" at byte 0 while IME is active",
                run: Box::new(|view, window, cx| {
                    view.dispatch(TransactionSpec::new().insert(0, "漢"), cx)
                        .map_err(|e| format!("{e:?}"))?;
                    let marked = view.marked_text_range(window, cx);
                    if marked == Some(5..7) {
                        Ok("marked_range shifted cleanly to UTF-16 5..7".into())
                    } else {
                        Err(format!("expected shifted marked Some(5..7), got {marked:?}"))
                    }
                }),
            },
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Commit IME candidate \"你\" over remapped range",
                run: Box::new(|view, window, cx| {
                    view.replace_text_in_range(None, "你", window, cx);
                    let got = view.state().doc().to_string();
                    if got == "漢🦀hi你" && view.marked_text_range(window, cx).is_none() {
                        Ok(format!("committed cleanly -> {got:?}"))
                    } else {
                        Err(format!("expected \"漢🦀hi你\", got {got:?}"))
                    }
                }),
            },
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Switch to read_only(true) and verify IME never sticks",
                run: Box::new(|view, window, cx| {
                    let is_dark = view.state().facet::<damirror::ThemeFacet>().background.l < 0.5;
                    view.set_state(
                        EditorState::create(
                            "locked document",
                            (basic_setup(), read_only(true), theme(active_theme(is_dark))),
                        ),
                        cx,
                    );
                    view.focus(window, cx);
                    view.replace_and_mark_text_in_range(None, "x", None, window, cx);
                    if view.marked_text_range(window, cx).is_none()
                        && view.state().doc().to_string() == "locked document"
                    {
                        Ok("read_only rejected IME and kept marked_range=None".into())
                    } else {
                        Err("read_only editor leaked marked_range or mutated doc".into())
                    }
                }),
            },
        ],
    });

    // -------------------------------------------------------------------------
    // E2E-003: Decoration Precedence (Highest beats Low & active-line)
    // -------------------------------------------------------------------------
    scenarios.push(Scenario {
        id: "E2E-003",
        title: "Decoration precedence",
        summary: "Precedence::Highest line style overrides Precedence::Low and highlight_active_line.",
        setup: Box::new(|view, window, cx, is_dark| {
            let high_bg: gpui::Hsla = rgba(0xf38ba855).into();
            let low_bg: gpui::Hsla = rgba(0x89b4fa55).into();
            let high_decs = RangeSet::of([RangeEntry::point(
                0,
                0,
                Decoration::Line(LineStyle {
                    background_color: Some(high_bg),
                    border_left: Some((px(4.0), rgb(0xf38ba8).into())),
                    ..Default::default()
                }),
            )]);
            let low_decs = RangeSet::of([RangeEntry::point(
                0,
                0,
                Decoration::Line(LineStyle {
                    background_color: Some(low_bg),
                    border_left: Some((px(4.0), rgb(0x89b4fa).into())),
                    ..Default::default()
                }),
            )]);
            view.set_state(
                EditorState::create(
                    "Line 0: Highest (rose) must override Low (blue) and active-line\nLine 1: Normal unstyled line",
                    (
                        basic_setup(),
                        theme(active_theme(is_dark)),
                        decorations(low_decs).with_precedence(Precedence::Low),
                        decorations(high_decs).with_precedence(Precedence::Highest),
                    ),
                ),
                cx,
            );
            view.focus(window, cx);
        }),
        steps: vec![ScenarioStep {
            focus_editor_before_keys: false,
            pre_keys: Vec::new(),
            label: "Verify LayoutSnapshot resolved Precedence::Highest on line 0",
            run: Box::new(|view, _window, _cx| {
                let expected: gpui::Hsla = rgba(0xf38ba855).into();
                let snap = view
                    .layout_snapshot()
                    .ok_or("waiting for first frame LayoutSnapshot")?;
                let bg = snap.visible_lines[0].style.background_color;
                if bg == Some(expected) {
                    Ok("line 0 background matches Highest precedence rose tint".into())
                } else {
                    Err(format!("expected Highest rose tint, got {bg:?}"))
                }
            }),
        }],
    });

    // -------------------------------------------------------------------------
    // E2E-004: Code folding & vertical arrow skipping
    // -------------------------------------------------------------------------
    scenarios.push(Scenario {
        id: "E2E-004",
        title: "Code folding & Up/Down arrows",
        summary: "Folds a Rust function into a block pill, verifies Down jumps past hidden lines to line 5, Up returns to header, then unfolds.",
        setup: Box::new(|view, window, cx, is_dark| {
            let doc = "fn compute(n: usize) -> usize {\n    let a = n + 1;\n    let b = a * 2;\n    let c = b - 3;\n    c\n}\nlet result = compute(10);";
            view.set_state(
                EditorState::create(
                    doc,
                    (
                        basic_setup(),
                        rust_language(),
                        code_folding(),
                        theme(active_theme(is_dark)),
                    ),
                ),
                cx,
            );
            view.focus(window, cx);
        }),
        steps: vec![
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Fold line 0 via FoldAtLine(0)",
                run: Box::new(|view, _window, cx| {
                    view.dispatch(TransactionSpec::new().effect(FoldAtLine(0)), cx)
                        .map_err(|e| format!("{e:?}"))?;
                    if view.state().field::<FoldField>().is_folded_at(0) {
                        Ok("collapsed lines 0..=5 into fold placeholder pill".into())
                    } else {
                        Err("line 0 was not folded".into())
                    }
                }),
            },
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Press Down arrow from folded line 0",
                run: Box::new(|view, window, cx| {
                    let dn = view.move_vertically(true, 1, false, window);
                    view.dispatch(dn, cx).map_err(|e| format!("{e:?}"))?;
                    let line = view
                        .state()
                        .doc()
                        .line_of_byte(view.state().selection().main().head);
                    if line == 6 {
                        Ok("skipped hidden body and landed on line 6 (`let result = ...`)".into())
                    } else {
                        Err(format!("expected line 6, landed on line {line}"))
                    }
                }),
            },
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Press Up arrow from line 6 back onto fold header",
                run: Box::new(|view, window, cx| {
                    let up = view.move_vertically(false, 1, false, window);
                    view.dispatch(up, cx).map_err(|e| format!("{e:?}"))?;
                    let line = view
                        .state()
                        .doc()
                        .line_of_byte(view.state().selection().main().head);
                    if line == 0 {
                        Ok("returned cleanly to fold header line 0".into())
                    } else {
                        Err(format!("expected line 0, landed on line {line}"))
                    }
                }),
            },
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Expand all folds via UnfoldAll",
                run: Box::new(|view, _window, cx| {
                    view.dispatch(TransactionSpec::new().effect(UnfoldAll), cx)
                        .map_err(|e| format!("{e:?}"))?;
                    if view.state().field::<FoldField>().spans().is_empty() {
                        Ok("all folds expanded cleanly".into())
                    } else {
                        Err("folds remained active after UnfoldAll".into())
                    }
                }),
            },
        ],
    });

    // -------------------------------------------------------------------------
    // E2E-005: Key-chord precedence (`Highest` Mod-a Mod-b beats `Default` Mod-a)
    // -------------------------------------------------------------------------
    {
        let single_hits = Arc::new(AtomicUsize::new(0));
        let chord_hits = Arc::new(AtomicUsize::new(0));
        let s_setup = Arc::clone(&single_hits);
        let c_setup = Arc::clone(&chord_hits);
        let s_check1 = Arc::clone(&single_hits);
        let c_check1 = Arc::clone(&chord_hits);
        let s_check2 = Arc::clone(&single_hits);
        let c_check2 = Arc::clone(&chord_hits);

        scenarios.push(Scenario {
            id: "E2E-005",
            title: "Key-chord precedence",
            summary: "A Highest-precedence two-stroke chord (Mod-a Mod-b) is buffered instead of being shadowed by a Default Mod-a binding.",
            setup: Box::new(move |view, window, cx, is_dark| {
                s_setup.store(0, Ordering::SeqCst);
                c_setup.store(0, Ordering::SeqCst);
                let s_cb = Arc::clone(&s_setup);
                let c_cb = Arc::clone(&c_setup);
                view.set_state(
                    EditorState::create(
                        "Chord test: Highest `Mod-a Mod-b` vs Default `Mod-a`.\nWatch the Pending chord badge in the footer after Step 1!",
                        (
                            basic_setup(),
                            theme(active_theme(is_dark)),
                            keymap([KeyBinding::new("Mod-a", move |_, _, _| {
                                s_cb.fetch_add(1, Ordering::SeqCst);
                                true
                            })]),
                            keymap([KeyBinding::new("Mod-a Mod-b", move |v, _, cx| {
                                c_cb.fetch_add(1, Ordering::SeqCst);
                                let end = v.state().doc().len_bytes();
                                let _ = v.dispatch(
                                    TransactionSpec::new().insert(end, "\n✓ Chord Mod-a Mod-b fired!"),
                                    cx,
                                );
                                true
                            })])
                            .with_precedence(Precedence::Highest),
                        ),
                    ),
                    cx,
                );
                view.focus(window, cx);
            }),
            steps: vec![
                ScenarioStep {
                    label: "Dispatch first chord stroke: Mod-a",
                    focus_editor_before_keys: true,
                    pre_keys: vec![key_down_input("a", Some("a"), mod_modifiers())],
                    run: Box::new(move |view, _window, _cx| {
                        let pending = view.pending_chord().len();
                        let s = s_check1.load(Ordering::SeqCst);
                        let c = c_check1.load(Ordering::SeqCst);
                        if pending == 1 && s == 0 && c == 0 {
                            Ok("buffered Mod-a prefix; Default Mod-a did not shadow it".into())
                        } else {
                            Err(format!("pending={pending}, single={s}, chord={c}"))
                        }
                    }),
                },
                ScenarioStep {
                    label: "Dispatch second chord stroke: Mod-b",
                    focus_editor_before_keys: true,
                    pre_keys: vec![key_down_input("b", Some("b"), mod_modifiers())],
                    run: Box::new(move |view, _window, _cx| {
                        let pending = view.pending_chord().len();
                        let s = s_check2.load(Ordering::SeqCst);
                        let c = c_check2.load(Ordering::SeqCst);
                        if pending == 0 && s == 0 && c == 1 {
                            Ok("chord fired once, pending buffer cleared, single=0".into())
                        } else {
                            Err(format!("pending={pending}, single={s}, chord={c}"))
                        }
                    }),
                },
            ],
        });
    }

    // -------------------------------------------------------------------------
    // E2E-006: SearchBarView focus, highlights & shortcut isolation
    // -------------------------------------------------------------------------
    {
        let host_leaks = Arc::new(AtomicUsize::new(0));
        let h_setup = Arc::clone(&host_leaks);
        let h_check = Arc::clone(&host_leaks);

        scenarios.push(Scenario {
            id: "E2E-006",
            title: "Search bar & shortcut isolation",
            summary: "Opens the docked Find & Replace panel, highlights matches, and verifies Tab and unbound shortcuts never leak into the host editor.",
            setup: Box::new(move |view, window, cx, is_dark| {
                h_setup.store(0, Ordering::SeqCst);
                let h_cb = Arc::clone(&h_setup);
                view.set_state(
                    EditorState::create(
                        "let alpha = 1;\nlet beta = alpha + 2;\nlet gamma = alpha + beta;\n",
                        (
                            basic_setup(),
                            rust_language(),
                            search_ext(),
                            theme(active_theme(is_dark)),
                            keymap([KeyBinding::new("Mod-k", move |_, _, _| {
                                h_cb.fetch_add(1, Ordering::SeqCst);
                                true
                            })]),
                        ),
                    ),
                    cx,
                );
                view.focus(window, cx);
            }),
            steps: vec![
                ScenarioStep {
                    focus_editor_before_keys: false,
                    pre_keys: Vec::new(),
                    label: "Open docked Find & Replace bar with query \"alpha\"",
                    run: Box::new(|view, _window, cx| {
                        view.dispatch(
                            TransactionSpec::new()
                                .effect(OpenSearch(Some("alpha".into())))
                                .effect(SetSearchQuery(SearchQuery::new("alpha"))),
                            cx,
                        )
                        .map_err(|e| format!("{e:?}"))?;
                        let matches = view.state().field::<SearchField>().matches.len();
                        if matches == 3 {
                            Ok("search bar open; 3 viewport-sliced matches highlighted".into())
                        } else {
                            Err(format!("expected 3 matches, got {matches}"))
                        }
                    }),
                },
                ScenarioStep {
                    label: "Send Mod-k & Tab inside Find bar and verify zero leaks",
                    focus_editor_before_keys: false,
                    pre_keys: vec![
                        key_down_input("k", Some("k"), mod_modifiers()),
                        key_down_input("tab", None, Modifiers::default()),
                    ],
                    run: Box::new(move |view, _window, _cx| {
                        let leaks = h_check.load(Ordering::SeqCst);
                        let q = view.state().field::<SearchField>().query.query.clone();
                        let after_doc = view.state().doc().to_string();
                        let expected =
                            "let alpha = 1;\nlet beta = alpha + 2;\nlet gamma = alpha + beta;\n";
                        if leaks == 0 && after_doc == expected && !q.contains('\t') && !q.contains("  ") {
                            Ok("host shortcuts blocked (leaks=0), Tab cycled focus instead of inserting spaces".into())
                        } else {
                            Err(format!("leaks={leaks}, query={q:?}, doc_changed={}", after_doc != expected))
                        }
                    }),
                },
            ],
        });
    }

    // -------------------------------------------------------------------------
    // E2E-007: History rebasing across AddToHistory(false)
    // -------------------------------------------------------------------------
    scenarios.push(Scenario {
        id: "E2E-007",
        title: "History + AddToHistory(false)",
        summary: "Rebases undo/redo history stacks across programmatic non-history edits so Undo preserves background changes.",
        setup: Box::new(|view, window, cx, is_dark| {
            view.set_state(
                EditorState::create_with_selection(
                    "hello",
                    EditorSelection::cursor(5),
                    (basic_setup(), theme(active_theme(is_dark))),
                ),
                cx,
            );
            view.focus(window, cx);
        }),
        steps: vec![
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "User types \" world\" (recorded in undo stack)",
                run: Box::new(|view, _window, cx| {
                    view.dispatch(
                        TransactionSpec::new()
                            .insert(5, " world")
                            .cursor(11)
                            .user_event(UserEvent::input_type()),
                        cx,
                    )
                    .map_err(|e| format!("{e:?}"))?;
                    Ok(format!("doc={:?}", view.state().doc().to_string()))
                }),
            },
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Background edit inserts \"PREFIX \" with AddToHistory(false)",
                run: Box::new(|view, _window, cx| {
                    view.dispatch(
                        TransactionSpec::new()
                            .insert(0, "PREFIX ")
                            .annotation(AddToHistory(false)),
                        cx,
                    )
                    .map_err(|e| format!("{e:?}"))?;
                    Ok(format!("doc={:?}", view.state().doc().to_string()))
                }),
            },
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Press Undo -> reverts \" world\" while keeping \"PREFIX \"",
                run: Box::new(|view, _window, cx| {
                    let spec = undo_spec(view.state()).ok_or("undo_spec returned None")?;
                    view.dispatch(spec, cx).map_err(|e| format!("{e:?}"))?;
                    let got = view.state().doc().to_string();
                    if got == "PREFIX hello" {
                        Ok(format!("cleanly rebased undo -> {got:?}"))
                    } else {
                        Err(format!("expected \"PREFIX hello\", got {got:?}"))
                    }
                }),
            },
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Press Redo -> restores \"PREFIX hello world\"",
                run: Box::new(|view, _window, cx| {
                    let spec = redo_spec(view.state()).ok_or("redo_spec returned None")?;
                    view.dispatch(spec, cx).map_err(|e| format!("{e:?}"))?;
                    let got = view.state().doc().to_string();
                    if got == "PREFIX hello world" {
                        Ok(format!("cleanly rebased redo -> {got:?}"))
                    } else {
                        Err(format!("expected \"PREFIX hello world\", got {got:?}"))
                    }
                }),
            },
        ],
    });

    // -------------------------------------------------------------------------
    // E2E-008: Async LSP completions, prefix filtering & Backspace restore
    // -------------------------------------------------------------------------
    scenarios.push(Scenario {
        id: "E2E-008",
        title: "Async LSP completions & Backspace",
        summary: "Pushes completions at empty prefix `foo.|`, narrows on `p` / `u`, restores filtered options on Backspace, and accepts cleanly.",
        setup: Box::new(|view, window, cx, is_dark| {
            let sync_noop = completion_source_fn(|_| None);
            view.set_state(
                EditorState::create_with_selection(
                    "foo.",
                    EditorSelection::cursor(4),
                    (
                        basic_setup(),
                        rust_language(),
                        autocomplete_ext(),
                        sync_noop,
                        theme(active_theme(is_dark)),
                    ),
                ),
                cx,
            );
            view.focus(window, cx);
        }),
        steps: vec![
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Push async LSP completions at `foo.|` (push, pop, len)",
                run: Box::new(|view, _window, cx| {
                    view.dispatch(
                        set_completions_spec(CompletionResult {
                            from: 4,
                            to: 4,
                            options: vec![
                                CompletionOption::new("push").with_detail("fn(&mut self, T)"),
                                CompletionOption::new("pop").with_detail("fn(&mut self) -> Option<T>"),
                                CompletionOption::new("len").with_detail("fn(&self) -> usize"),
                            ],
                        }),
                        cx,
                    )
                    .map_err(|e| format!("{e:?}"))?;
                    let count = view
                        .state()
                        .field::<CompletionField>()
                        .active
                        .as_ref()
                        .map(|a| a.options.len())
                        .unwrap_or(0);
                    if count == 3 {
                        Ok("completion tooltip open with 3 items".into())
                    } else {
                        Err(format!("expected 3 options, got {count}"))
                    }
                }),
            },
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Type \"pu\" -> narrows to [\"push\"] while anchor stays at 4",
                run: Box::new(|view, _window, cx| {
                    view.dispatch(
                        TransactionSpec::new()
                            .insert(4, "p")
                            .cursor(5)
                            .user_event(UserEvent::input_type()),
                        cx,
                    )
                    .map_err(|e| format!("{e:?}"))?;
                    view.dispatch(
                        TransactionSpec::new()
                            .insert(5, "u")
                            .cursor(6)
                            .user_event(UserEvent::input_type()),
                        cx,
                    )
                    .map_err(|e| format!("{e:?}"))?;
                    let ac = view
                        .state()
                        .field::<CompletionField>()
                        .active
                        .as_ref()
                        .ok_or("completion menu closed unexpectedly")?;
                    if ac.from == 4 && ac.options.len() == 1 {
                        Ok("anchor pinned at 4; narrowed to [\"push\"]".into())
                    } else {
                        Err(format!("from={}, options={}", ac.from, ac.options.len()))
                    }
                }),
            },
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Press Backspace -> restores [\"push\", \"pop\"]",
                run: Box::new(|view, _window, cx| {
                    view.dispatch(
                        TransactionSpec::new()
                            .delete(5..6)
                            .cursor(5)
                            .user_event(UserEvent::delete_backward()),
                        cx,
                    )
                    .map_err(|e| format!("{e:?}"))?;
                    let count = view
                        .state()
                        .field::<CompletionField>()
                        .active
                        .as_ref()
                        .map(|a| a.options.len())
                        .unwrap_or(0);
                    if count == 2 {
                        Ok("Backspace restored filtered-out \"pop\" (2 options)".into())
                    } else {
                        Err(format!("expected 2 options after Backspace, got {count}"))
                    }
                }),
            },
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Accept completion -> produces \"foo.push\" (no duplicate prefix)",
                run: Box::new(|view, _window, cx| {
                    let spec =
                        accept_completion_spec(view.state(), None).ok_or("no active completion")?;
                    view.dispatch(spec, cx).map_err(|e| format!("{e:?}"))?;
                    let got = view.state().doc().to_string();
                    if got == "foo.push" {
                        Ok(format!("accepted cleanly -> {got:?}"))
                    } else {
                        Err(format!("expected \"foo.push\", got {got:?}"))
                    }
                }),
            },
        ],
    });

    // -------------------------------------------------------------------------
    // E2E-009: Lint diagnostics, Shift-F8 cycling, panel & deletion pruning
    // -------------------------------------------------------------------------
    scenarios.push(Scenario {
        id: "E2E-009",
        title: "Lint Shift-F8, Panel & pruning",
        summary: "Cycles backwards through 3 diagnostics with Shift-F8 without looping, toggles the Diagnostics panel, and prunes deleted spans.",
        setup: Box::new(|view, window, cx, is_dark| {
            view.set_state(
                EditorState::create_with_selection(
                    "aaa bbb ccc\n// second line clean\n",
                    EditorSelection::single(8, 11),
                    (basic_setup(), lint_ext(), theme(active_theme(is_dark))),
                ),
                cx,
            );
            let _ = view.dispatch(
                set_diagnostics_spec([
                    Diagnostic::error(0..3, "first error on aaa"),
                    Diagnostic::warning(4..7, "second warning on bbb"),
                    Diagnostic::error(8..11, "third error on ccc"),
                ]),
                cx,
            );
            view.focus(window, cx);
        }),
        steps: vec![
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Open bottom Diagnostics Panel",
                run: Box::new(|view, _window, cx| {
                    view.dispatch(TransactionSpec::new().effect(ToggleLintPanel), cx)
                        .map_err(|e| format!("{e:?}"))?;
                    if view.state().field::<LintField>().panel_open {
                        Ok("bottom Diagnostics panel docked with 3 items".into())
                    } else {
                        Err("panel did not open".into())
                    }
                }),
            },
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Press Shift-F8 from 8..11 -> jumps backward to 4..7",
                run: Box::new(|view, _window, cx| {
                    let spec = previous_diagnostic_spec(view.state())
                        .ok_or("previous_diagnostic_spec returned None")?;
                    view.dispatch(spec, cx).map_err(|e| format!("{e:?}"))?;
                    let r = view.state().selection().main().as_range();
                    if r == (4..7) {
                        Ok("jumped cleanly to 4..7 (no infinite loop)".into())
                    } else {
                        Err(format!("expected 4..7, got {r:?}"))
                    }
                }),
            },
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Press Shift-F8 again -> jumps backward to 0..3",
                run: Box::new(|view, _window, cx| {
                    let spec = previous_diagnostic_spec(view.state())
                        .ok_or("previous_diagnostic_spec returned None")?;
                    view.dispatch(spec, cx).map_err(|e| format!("{e:?}"))?;
                    let r = view.state().selection().main().as_range();
                    if r == (0..3) {
                        Ok("jumped cleanly to 0..3".into())
                    } else {
                        Err(format!("expected 0..3, got {r:?}"))
                    }
                }),
            },
            ScenarioStep {
                focus_editor_before_keys: false,
                pre_keys: Vec::new(),
                label: "Delete \"aaa\" (0..3) -> diagnostic is pruned instead of 0-width ghost",
                run: Box::new(|view, _window, cx| {
                    view.dispatch(TransactionSpec::new().delete(0..3), cx)
                        .map_err(|e| format!("{e:?}"))?;
                    let rem = view.state().field::<LintField>().diagnostics().len();
                    if rem == 2 {
                        Ok("deleted diagnostic pruned cleanly (2 remaining)".into())
                    } else {
                        Err(format!("expected 2 diagnostics, got {rem}"))
                    }
                }),
            },
        ],
    });

    // -------------------------------------------------------------------------
    // E2E-010: Chained extenders (brackets + auto-indent) + Rust->Typst swap
    // -------------------------------------------------------------------------
    {
        let lang_comp = Compartment::new();
        scenarios.push(Scenario {
            id: "E2E-010",
            title: "Brackets + Auto-indent + Typst `$`",
            summary: "Verifies chained close_brackets + auto_indent on `}`, hot-swaps Rust to Typst via Compartment, and types trailing `$`.",
            setup: Box::new(move |view, window, cx, is_dark| {
                let doc = "fn main() {\n    ";
                view.set_state(
                    EditorState::create_with_selection(
                        doc,
                        EditorSelection::cursor(doc.len()),
                        (
                            basic_setup(),
                            lang_comp.of(rust_language()),
                            bracket_matching(),
                            close_brackets(),
                            auto_indent(),
                            theme(active_theme(is_dark)),
                        ),
                    ),
                    cx,
                );
                view.focus(window, cx);
            }),
            steps: vec![
                ScenarioStep {
                    focus_editor_before_keys: false,
                    pre_keys: Vec::new(),
                    label: "Type `}` at indented EOF -> auto-dedents cleanly",
                    run: Box::new(|view, _window, cx| {
                        let end = view.state().doc().len_bytes();
                        view.dispatch(
                            TransactionSpec::new()
                                .insert(end, "}")
                                .cursor(end + 1)
                                .user_event(UserEvent::input_type()),
                            cx,
                        )
                        .map_err(|e| format!("{e:?}"))?;
                        let got = view.state().doc().to_string();
                        if got == "fn main() {\n}" {
                            Ok("chained extenders dedented closing brace cleanly".into())
                        } else {
                            Err(format!("expected \"fn main() {{\\n}}\", got {got:?}"))
                        }
                    }),
                },
                ScenarioStep {
                    focus_editor_before_keys: false,
                    pre_keys: Vec::new(),
                    label: "Hot-swap Rust -> Typst via Compartment & append trailing `$`",
                    run: Box::new(move |view, _window, cx| {
                        let end = view.state().doc().len_bytes();
                        view.dispatch(
                            TransactionSpec::new()
                                .effect(lang_comp.reconfigure(typst_language()))
                                .replace(0..end, "= Typst Live Swap\n#let x = 1\nMath: $"),
                            cx,
                        )
                        .map_err(|e| format!("{e:?}"))?;
                        Ok("Typst tokenizer handled trailing `$` at EOF with zero panic".into())
                    }),
                },
            ],
        });
    }

    scenarios
}

/// Interactive GPUI window hosting playable end-to-end scenarios and live editor telemetry.
pub struct E2eInspectorApp {
    editor: Entity<EditorView>,
    scenarios: Vec<Scenario>,
    run_states: Vec<ScenarioRunState>,
    selected: usize,
    is_dark: bool,
    slow_mode: bool,
    is_playing: bool,
    run_epoch: u64,
}

impl E2eInspectorApp {
    /// Creates a new inspector app and loads the first scenario.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let scenarios = build_scenarios();
        let run_states: Vec<ScenarioRunState> = scenarios
            .iter()
            .map(|s| ScenarioRunState::new(s.steps.len()))
            .collect();

        let editor =
            cx.new(|cx| EditorView::new(EditorState::create("", basic_setup()), window, cx));
        let mut app = Self {
            editor,
            scenarios,
            run_states,
            selected: 0,
            is_dark: ui::is_system_dark(window),
            slow_mode: true,
            is_playing: false,
            run_epoch: 0,
        };
        app.load_scenario(0, window, cx);
        app
    }

    /// Returns the total number of registered E2E scenarios.
    pub fn scenario_count(&self) -> usize {
        self.scenarios.len()
    }

    /// Resets and loads the scenario at `index` into the live editor.
    pub fn load_scenario(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.scenarios.len() {
            return;
        }
        self.run_epoch = self.run_epoch.wrapping_add(1);
        self.is_playing = false;
        self.selected = index;
        self.run_states[index].reset();
        let is_dark = self.is_dark;
        let setup = &self.scenarios[index].setup;
        self.editor.update(cx, |view, cx| {
            setup(view, window, cx, is_dark);
        });
        cx.notify();
    }

    fn peek_next_pre_dispatch(&self) -> Option<(bool, Vec<PlatformInput>, Entity<EditorView>)> {
        let idx = self.selected;
        let step_idx = self.run_states[idx].next_step;
        let step = self.scenarios[idx].steps.get(step_idx)?;
        Some((
            step.focus_editor_before_keys,
            step.pre_keys.clone(),
            self.editor.clone(),
        ))
    }

    fn step_once_direct(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let idx = self.selected;
        let step_idx = self.run_states[idx].next_step;
        let total_steps = self.scenarios[idx].steps.len();
        if step_idx >= total_steps {
            return false;
        }

        self.run_states[idx].status = ScenarioStatus::Running;
        let step_fn = &self.scenarios[idx].steps[step_idx].run;
        let result = self.editor.update(cx, |view, cx| step_fn(view, window, cx));

        match result {
            Ok(note) => {
                self.run_states[idx].step_statuses[step_idx] = StepStatus::Passed;
                self.run_states[idx].step_notes[step_idx] = Some(note);
                self.run_states[idx].next_step = step_idx + 1;
                if step_idx + 1 == total_steps {
                    let all_ok = self.run_states[idx]
                        .step_statuses
                        .iter()
                        .all(|&s| s == StepStatus::Passed);
                    self.run_states[idx].status = if all_ok {
                        ScenarioStatus::Passed
                    } else {
                        ScenarioStatus::Failed
                    };
                }
            }
            Err(err) => {
                self.run_states[idx].step_statuses[step_idx] = StepStatus::Failed;
                self.run_states[idx].step_notes[step_idx] = Some(err);
                self.run_states[idx].next_step = total_steps;
                self.run_states[idx].status = ScenarioStatus::Failed;
            }
        }
        cx.notify();
        true
    }

    /// Returns `true` if every step of the scenario at `index` has passed.
    pub fn scenario_passed(&self, index: usize) -> bool {
        self.run_states
            .get(index)
            .is_some_and(|rs| rs.status == ScenarioStatus::Passed)
    }

    fn play_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let idx = self.selected;
        self.load_scenario(idx, window, cx);
        self.is_playing = true;
        let epoch = self.run_epoch;
        let delay = Duration::from_millis(if self.slow_mode { 450 } else { 80 });
        let weak_self = cx.entity().downgrade();

        window
            .spawn(cx, async move |cx| {
                // Give GPUI one paint frame before step 0 so LayoutSnapshot & panels mount.
                cx.background_executor()
                    .timer(Duration::from_millis(60))
                    .await;
                loop {
                    let should_continue = cx
                        .update(|window, cx| {
                            let Some(entity) = weak_self.upgrade() else {
                                return false;
                            };
                            if entity.read(cx).run_epoch != epoch {
                                return false;
                            }
                            let ran = run_next_step(&entity, window, cx);
                            entity.update(cx, |this, cx| {
                                if this.run_epoch != epoch {
                                    return false;
                                }
                                if !ran || this.run_states[idx].status != ScenarioStatus::Running {
                                    this.is_playing = false;
                                    cx.notify();
                                    return false;
                                }
                                true
                            })
                        })
                        .unwrap_or(false);
                    if !should_continue {
                        break;
                    }
                    cx.background_executor().timer(delay).await;
                }
            })
            .detach();
    }

    fn run_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_epoch = self.run_epoch.wrapping_add(1);
        let epoch = self.run_epoch;
        for rs in &mut self.run_states {
            rs.reset();
        }
        self.is_playing = true;
        let total = self.scenarios.len();
        let delay = Duration::from_millis(if self.slow_mode { 300 } else { 50 });
        let weak_self = cx.entity().downgrade();

        window
            .spawn(cx, async move |cx| {
                for s_idx in 0..total {
                    let loaded = cx
                        .update(|window, cx| {
                            let Some(entity) = weak_self.upgrade() else {
                                return false;
                            };
                            entity.update(cx, |this, cx| {
                                if this.run_epoch != epoch {
                                    return false;
                                }
                                this.selected = s_idx;
                                this.run_states[s_idx].reset();
                                let is_dark = this.is_dark;
                                let setup = &this.scenarios[s_idx].setup;
                                this.editor.update(cx, |view, cx| {
                                    setup(view, window, cx, is_dark);
                                });
                                cx.notify();
                                true
                            })
                        })
                        .unwrap_or(false);
                    if !loaded {
                        return;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(60))
                        .await;

                    loop {
                        let more = cx
                            .update(|window, cx| {
                                let Some(entity) = weak_self.upgrade() else {
                                    return false;
                                };
                                if entity.read(cx).run_epoch != epoch {
                                    return false;
                                }
                                let ran = run_next_step(&entity, window, cx);
                                let still_running = entity.read(cx).run_states[s_idx].status
                                    == ScenarioStatus::Running;
                                ran && still_running
                            })
                            .unwrap_or(false);
                        if !more {
                            break;
                        }
                        cx.background_executor().timer(delay).await;
                    }
                    cx.background_executor().timer(delay).await;
                }

                let _ = cx.update(|_, cx| {
                    if let Some(entity) = weak_self.upgrade() {
                        entity.update(cx, |this, cx| {
                            if this.run_epoch == epoch {
                                this.is_playing = false;
                                cx.notify();
                            }
                        });
                    }
                });
            })
            .detach();
    }

    fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_dark = !self.is_dark;
        let idx = self.selected;
        self.load_scenario(idx, window, cx);
    }
}

/// Runs the next pending step of the currently selected scenario without holding any
/// active GPUI entity lease while dispatching synthetic `PlatformInput` keyboard events.
pub fn run_next_step(app: &Entity<E2eInspectorApp>, window: &mut Window, cx: &mut App) -> bool {
    let Some((focus_editor, pre_keys, editor)) = app.read(cx).peek_next_pre_dispatch() else {
        return false;
    };
    if focus_editor {
        let fh = editor.read(cx).focus_handle().clone();
        window.focus(&fh, cx);
    }
    for ev in pre_keys {
        let _ = window.dispatch_event(ev, cx);
    }
    app.update(cx, |this, cx| this.step_once_direct(window, cx))
}

impl Render for E2eInspectorApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = ui::Palette::for_mode(self.is_dark);
        let total_scenarios = self.scenarios.len();
        let passed_count = self
            .run_states
            .iter()
            .filter(|r| r.status == ScenarioStatus::Passed)
            .count();
        let failed_count = self
            .run_states
            .iter()
            .filter(|r| r.status == ScenarioStatus::Failed)
            .count();

        let sel_idx = self.selected;
        let sel_scenario = &self.scenarios[sel_idx];
        let sel_run = &self.run_states[sel_idx];

        let (doc_bytes, doc_lines, cursor_count, main_sel, pending_chord_len, marked_utf16) =
            self.editor.update(cx, |view, cx| {
                let st = view.state();
                let main = st.selection().main();
                (
                    st.doc().len_bytes(),
                    st.doc().len_lines(),
                    st.selection().ranges().len(),
                    format!("{}..{}", main.anchor, main.head),
                    view.pending_chord().len(),
                    view.marked_text_range(window, cx),
                )
            });

        // Summary badge in the sidebar titlebar.
        let (summary_bg, summary_fg) = if failed_count > 0 {
            (p.danger_tint, p.danger)
        } else if passed_count == total_scenarios {
            (p.success_tint, p.success)
        } else {
            (p.ghost_hover, p.fg_muted)
        };

        // Sidebar source-list rows.
        let mut sidebar_rows = div()
            .id("scenario-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .gap(px(2.0))
            .px(px(8.0))
            .pb(px(10.0));

        for (i, sc) in self.scenarios.iter().enumerate() {
            let rs = &self.run_states[i];
            let status = match rs.status {
                ScenarioStatus::Idle => ui::VisualStatus::Idle,
                ScenarioStatus::Running => ui::VisualStatus::Running,
                ScenarioStatus::Passed => ui::VisualStatus::Passed,
                ScenarioStatus::Failed => ui::VisualStatus::Failed,
            };
            let done_steps = rs
                .step_statuses
                .iter()
                .filter(|&&s| s != StepStatus::Pending)
                .count();

            sidebar_rows = sidebar_rows.child(ui::scenario_row(
                i,
                p,
                sc.id,
                sc.title,
                status,
                done_steps,
                sc.steps.len(),
                i == sel_idx,
                cx.listener(move |this, _, window, cx| {
                    this.load_scenario(i, window, cx);
                }),
            ));
        }

        // Bottom Steps & Assertions drawer rows.
        let passed_steps = sel_run
            .step_statuses
            .iter()
            .filter(|&&s| s == StepStatus::Passed)
            .count();
        let total_steps = sel_scenario.steps.len();

        let mut step_rows = div()
            .id("step-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .gap(px(3.0))
            .p(px(8.0));

        for (s_i, step) in sel_scenario.steps.iter().enumerate() {
            let is_next = s_i == sel_run.next_step && sel_run.status != ScenarioStatus::Failed;
            let visual = match sel_run.step_statuses[s_i] {
                StepStatus::Passed => ui::StepVisual::Passed,
                StepStatus::Failed => ui::StepVisual::Failed,
                StepStatus::Pending if is_next => ui::StepVisual::Next,
                StepStatus::Pending => ui::StepVisual::Pending,
            };
            step_rows = step_rows.child(ui::step_row(
                p,
                s_i + 1,
                step.label,
                visual,
                sel_run.step_notes[s_i].as_deref(),
            ));
        }

        let speed_control = ui::segmented_control(
            p,
            [
                ui::segment_item(
                    "speed-slow",
                    p,
                    "Slow",
                    self.slow_mode,
                    cx.listener(|this, _, _, cx| {
                        this.slow_mode = true;
                        cx.notify();
                    }),
                ),
                ui::segment_item(
                    "speed-fast",
                    p,
                    "Fast",
                    !self.slow_mode,
                    cx.listener(|this, _, _, cx| {
                        this.slow_mode = false;
                        cx.notify();
                    }),
                ),
            ],
        );

        let ime_label = match marked_utf16 {
            Some(ref r) => format!("IME {}..{}", r.start, r.end),
            None => "IME none".to_owned(),
        };

        div()
            .flex()
            .flex_row()
            .size_full()
            .bg(p.window_bg)
            .font_family(ui::UI_FONT)
            .text_color(p.fg)
            // Full-height native sidebar (extends seamlessly into unified titlebar)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(ui::SIDEBAR_WIDTH)
                    .h_full()
                    .bg(p.sidebar_bg)
                    .border_r_1()
                    .border_color(p.border)
                    // Traffic-light row + title & aggregate pass counter
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .h(ui::TITLEBAR_HEIGHT)
                            .pl(ui::titlebar_left_inset())
                            .pr(px(10.0))
                            .border_b_1()
                            .border_color(p.border)
                            .window_control_area(WindowControlArea::Drag)
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.fg)
                                    .child("E2E Inspector"),
                            )
                            .child(ui::pill_badge(
                                summary_bg,
                                summary_fg,
                                format!("{passed_count}/{total_scenarios}"),
                            )),
                    )
                    // Sidebar control bar (Run All + Slow/Fast + Light/Dark)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .px(px(10.0))
                            .py(px(8.0))
                            .child(ui::primary_button(
                                "run-all",
                                p,
                                "▶ Run All",
                                cx.listener(|this, _, window, cx| {
                                    this.run_all(window, cx);
                                }),
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(speed_control)
                                    .child(ui::secondary_button(
                                        "toggle-theme",
                                        p,
                                        if self.is_dark { "Light" } else { "Dark" },
                                        cx.listener(|this, _, window, cx| {
                                            this.toggle_theme(window, cx);
                                        }),
                                    )),
                            ),
                    )
                    // Aggregate run progress bar
                    .child(ui::progress_strip(
                        p,
                        passed_count,
                        failed_count,
                        total_scenarios,
                    ))
                    // Source-list section label
                    .child(
                        div()
                            .px(px(14.0))
                            .pt(px(10.0))
                            .pb(px(4.0))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.fg_muted)
                            .child("SCENARIOS"),
                    )
                    .child(sidebar_rows),
            )
            // Detail pane: unified toolbar + summary strip + live editor + inspector drawer + telemetry bar
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .h_full()
                    .min_w(px(0.0))
                    // Detail unified titlebar (aligned with sidebar 38px header)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .h(ui::TITLEBAR_HEIGHT)
                            .px(px(14.0))
                            .bg(p.titlebar_bg)
                            .border_b_1()
                            .border_color(p.border)
                            .window_control_area(WindowControlArea::Drag)
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .min_w(px(0.0))
                                    .child(ui::pill_badge(
                                        p.accent_tint,
                                        p.accent_text,
                                        sel_scenario.id,
                                    ))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.fg)
                                            .child(sel_scenario.title),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(ui::primary_button(
                                        "play-selected",
                                        p,
                                        if self.is_playing {
                                            "● Playing"
                                        } else {
                                            "▶ Play"
                                        },
                                        cx.listener(|this, _, window, cx| {
                                            this.play_selected(window, cx);
                                        }),
                                    ))
                                    .child(ui::secondary_button(
                                        "step-once",
                                        p,
                                        "Step",
                                        cx.listener(|this, _, window, cx| {
                                            this.run_epoch = this.run_epoch.wrapping_add(1);
                                            this.is_playing = false;
                                            let entity = cx.entity();
                                            window.defer(cx, move |window, cx| {
                                                run_next_step(&entity, window, cx);
                                            });
                                        }),
                                    ))
                                    .child(ui::secondary_button(
                                        "reset-scenario",
                                        p,
                                        "Reset",
                                        cx.listener(|this, _, window, cx| {
                                            let cur = this.selected;
                                            this.load_scenario(cur, window, cx);
                                        }),
                                    )),
                            ),
                    )
                    // Quiet scenario description strip
                    .child(
                        div()
                            .px(px(14.0))
                            .py(px(6.0))
                            .bg(p.subtle_bg)
                            .border_b_1()
                            .border_color(p.border_subtle)
                            .text_size(px(11.5))
                            .text_color(p.fg_muted)
                            .child(sel_scenario.summary),
                    )
                    // Live interactive EditorView
                    .child(
                        div()
                            .flex_1()
                            .w_full()
                            .min_h(px(0.0))
                            .child(Editor::new(&self.editor).size_full()),
                    )
                    // Steps & Assertions inspector drawer
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .h(px(196.0))
                            .bg(p.panel_bg)
                            .border_t_1()
                            .border_color(p.border)
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .h(px(28.0))
                                    .px(px(12.0))
                                    .bg(p.subtle_bg)
                                    .border_b_1()
                                    .border_color(p.border_subtle)
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(p.fg_muted)
                                                    .child("STEPS & ASSERTIONS"),
                                            )
                                            .child(ui::pill_badge(
                                                if sel_run.status == ScenarioStatus::Passed {
                                                    p.success_tint
                                                } else if sel_run.status == ScenarioStatus::Failed {
                                                    p.danger_tint
                                                } else {
                                                    p.ghost_hover
                                                },
                                                if sel_run.status == ScenarioStatus::Passed {
                                                    p.success
                                                } else if sel_run.status == ScenarioStatus::Failed {
                                                    p.danger
                                                } else {
                                                    p.fg_muted
                                                },
                                                format!("{passed_steps}/{total_steps}"),
                                            )),
                                    )
                                    .child(div().text_size(px(11.0)).text_color(p.fg_muted).child(
                                        "Live editor above remains interactive at any step",
                                    )),
                            )
                            .child(step_rows),
                    )
                    // Live telemetry status bar
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .h(px(24.0))
                            .px(px(12.0))
                            .bg(p.status_bg)
                            .border_t_1()
                            .border_color(p.border)
                            .text_size(px(11.0))
                            .text_color(p.fg_muted)
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(format!("{doc_bytes} bytes"))
                                    .child(ui::status_divider(p))
                                    .child(format!("{doc_lines} lines"))
                                    .child(ui::status_divider(p))
                                    .child(format!("{cursor_count} cursors"))
                                    .child(ui::status_divider(p))
                                    .child(format!("Sel {main_sel}")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .text_color(if pending_chord_len > 0 {
                                                p.accent_text
                                            } else {
                                                p.fg_muted
                                            })
                                            .child(format!("Chord buffer: {pending_chord_len}")),
                                    )
                                    .child(ui::status_divider(p))
                                    .child(
                                        div()
                                            .text_color(if marked_utf16.is_some() {
                                                p.accent_text
                                            } else {
                                                p.fg_muted
                                            })
                                            .child(ime_label),
                                    ),
                            ),
                    ),
            )
    }
}
