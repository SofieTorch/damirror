//! Interactive end-to-end headless GPUI test suite (`harness = false`).
//!
//! Exercises the real GPUI view, layout, shaping, `EntityInputHandler` (IME /
//! typing), mouse/drag/multi-cursor, gutter clicks, key-chord precedence,
//! folding vertical navigation, and `SearchBarView` focus/IME isolation.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use damirror::{
    Compartment, Decoration, Diagnostic, EditorSelection, EditorState, EditorTheme, EditorView,
    FoldAtLine, FoldField, Gutter, GutterMarker, KeyBinding, LineInfo, LineStyle, OpenSearch,
    Precedence, RangeEntry, RangeSet, SearchField, SelectionRange, TransactionSpec, ViewPlugin,
    ViewUpdate, Viewport, Widget, basic_setup, code_folding, decorations,
    highlight_selection_matches, keymap, lint_ext, read_only, search_ext, set_diagnostics_spec,
    theme, view_plugin,
};
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext, Bounds, Entity, EntityInputHandler, IntoElement,
    KeyDownEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, PlatformInput, Styled, Window, WindowBounds, WindowOptions, div, point,
    px, rgb, size,
};

fn draw_frame(win: AnyWindowHandle, cx: &mut gpui::AsyncApp) {
    cx.update_window(win, |_, window, cx| {
        window.refresh();
        let _ = window.draw(cx);
    })
    .expect("headless GPUI draw frame succeeded");
}

fn mod_modifiers() -> Modifiers {
    Modifiers {
        platform: cfg!(target_os = "macos"),
        control: !cfg!(target_os = "macos"),
        ..Default::default()
    }
}

fn send_key(
    win: AnyWindowHandle,
    key: &str,
    key_char: Option<&str>,
    modifiers: Modifiers,
    cx: &mut gpui::AsyncApp,
) {
    let ev = PlatformInput::KeyDown(KeyDownEvent {
        keystroke: Keystroke {
            modifiers,
            key: key.to_string(),
            key_char: key_char.map(str::to_string),
        },
        is_held: false,
        prefer_character_input: false,
    });
    cx.update_window(win, |_, window, cx| {
        let _ = window.dispatch_event(ev, cx);
    })
    .expect("dispatch key");
}

struct DummyBlockWidget;
impl Widget for DummyBlockWidget {
    fn to_element(
        &self,
        _state: &EditorState,
        _view: &Entity<EditorView>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> AnyElement {
        div()
            .w(px(300.0))
            .h(px(600.0))
            .bg(rgb(0x313244))
            .child("Tall block replacement")
            .into_any_element()
    }
    fn eq_key(&self) -> u64 {
        0x5151_5151
    }
}

struct ClickGutter {
    clicks: Arc<AtomicUsize>,
}
impl Gutter for ClickGutter {
    fn width(&self, _state: &EditorState, _theme: &EditorTheme) -> Pixels {
        px(24.0)
    }
    fn marker(
        &self,
        _state: &EditorState,
        _line: LineInfo,
        _is_active_line: bool,
        _theme: &EditorTheme,
    ) -> Option<GutterMarker> {
        Some(GutterMarker::text("●"))
    }
    fn on_click(
        &self,
        _line: LineInfo,
        _view: &mut EditorView,
        _window: &mut Window,
        _cx: &mut gpui::Context<EditorView>,
    ) -> bool {
        self.clicks.fetch_add(1, Ordering::SeqCst);
        true
    }
}

fn main() {
    gpui_platform::headless().run(|cx: &mut App| {
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(560.0), px(480.0)));
        let init_state = EditorState::create("", basic_setup());
        let win_task = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| EditorView::new(init_state, window, cx)),
        );

        cx.spawn(async move |cx| {
            let win = win_task.await.expect("headless window opened");
            let mut failures: Vec<String> = Vec::new();

            macro_rules! check {
                ($cond:expr, $($arg:tt)+) => {
                    if !$cond {
                        failures.push(format!("FAIL: {}", format!($($arg)+)));
                    }
                };
            }

            // -----------------------------------------------------------------
            // E2E-001 (P0 #1): Multi-cursor typing via `EntityInputHandler`
            // -----------------------------------------------------------------
            {
                win.update(cx, |view, window, cx| {
                    let sel = EditorSelection::create(
                        vec![
                            SelectionRange::cursor(0),
                            SelectionRange::cursor(4),
                            SelectionRange::cursor(8),
                        ],
                        0,
                    );
                    view.set_state(
                        EditorState::create_with_selection("aaa bbb ccc", sel, basic_setup()),
                        cx,
                    );
                    view.focus(window, cx);
                    view.replace_text_in_range(None, "X", window, cx);
                })
                .unwrap();

                win.update(cx, |view, _, _| {
                    let text = view.state().doc().to_string();
                    let count = view.state().selection().ranges().len();
                    check!(
                        text == "Xaaa Xbbb Xccc" && count == 3,
                        "E2E-001: multi-cursor typing collapsed selections (got text={text:?}, cursors={count})"
                    );
                })
                .unwrap();
            }

            // -----------------------------------------------------------------
            // E2E-002 (P0 #7): IME composition, UTF-16 emoji offsets, ReadOnly
            // rejection, and concurrent programmatic edit remapping
            // -----------------------------------------------------------------
            {
                // 2a: UTF-16 text_for_range & IME composition with 4-byte emoji
                win.update(cx, |view, window, cx| {
                    view.set_state(
                        EditorState::create_with_selection(
                            "🦀hi",
                            EditorSelection::cursor(6),
                            basic_setup(),
                        ),
                        cx,
                    );
                    view.focus(window, cx);
                    let mut actual = None;
                    // "🦀" is 2 UTF-16 code units; "hi" is UTF-16 2..4.
                    let slice = view.text_for_range(2..4, &mut actual, window, cx);
                    check!(
                        slice.as_deref() == Some("hi") && actual == Some(2..4),
                        "E2E-002a: UTF-16 text_for_range failed: slice={slice:?}, actual={actual:?}"
                    );
                    // Compose IME text at end (UTF-16 offset 4..4).
                    view.replace_and_mark_text_in_range(None, "ni", None, window, cx);
                    let marked = view.marked_text_range(window, cx);
                    check!(
                        marked == Some(4..6),
                        "E2E-002a: marked_text_range should be Some(4..6), got {marked:?}"
                    );
                    // Programmatic edit inserts 3-byte "é" (2 bytes) / "漢" (3 bytes, 1 UTF-16) at start!
                    let _ = view.dispatch(TransactionSpec::new().insert(0, "漢"), cx);
                    // Now commit "你" over the marked range -> must NOT panic or corrupt UTF-8!
                    view.replace_text_in_range(None, "你", window, cx);
                    let doc_str = view.state().doc().to_string();
                    check!(
                        doc_str == "漢🦀hi你",
                        "E2E-002a: IME marked_range must remap across concurrent edits (got {doc_str:?})"
                    );
                })
                .unwrap();

                // 2b: IME on read_only(true) must NOT set marked_range or lock out keyboard
                win.update(cx, |view, window, cx| {
                    view.set_state(
                        EditorState::create("locked", (basic_setup(), read_only(true))),
                        cx,
                    );
                    view.focus(window, cx);
                    view.replace_and_mark_text_in_range(None, "x", None, window, cx);
                    let marked = view.marked_text_range(window, cx);
                    check!(
                        marked.is_none(),
                        "E2E-002b: read_only editor must not retain marked_range after rejected IME (got {marked:?})"
                    );
                })
                .unwrap();
            }

            // -----------------------------------------------------------------
            // E2E-003 (P0 #3): Stale LayoutSnapshot invalidation on `set_state`
            // -----------------------------------------------------------------
            {
                win.update(cx, |view, window, cx| {
                    view.set_state(
                        EditorState::create(
                            "0123456789\nabcdefghij\nklmnopqrst",
                            basic_setup(),
                        ),
                        cx,
                    );
                    view.focus(window, cx);
                })
                .unwrap();
                draw_frame(win.into(), cx);

                // Hover over text so `hover_pos` is populated, then call `set_state`
                // with a much shorter UTF-8 doc WITHOUT drawing a new frame yet.
                let pt = win
                    .update(cx, |view, _, _| {
                        let snap = view.layout_snapshot().expect("snapshot exists");
                        point(snap.content_origin.x + px(40.0), snap.content_origin.y + px(8.0))
                    })
                    .unwrap();
                cx.update_window(win.into(), |_, window, cx| {
                    let _ = window.dispatch_event(
                        PlatformInput::MouseMove(MouseMoveEvent {
                            position: pt,
                            pressed_button: None,
                            modifiers: Modifiers::default(),
                        }),
                        cx,
                    );
                })
                .unwrap();

                win.update(cx, |view, window, cx| {
                    view.set_state(EditorState::create("🦀", basic_setup()), cx);
                    check!(
                        view.hover_pos().is_none(),
                        "E2E-003: set_state must clear stale hover_pos"
                    );
                    check!(
                        view.layout_snapshot().is_none(),
                        "E2E-003: set_state must clear stale layout_snapshot"
                    );
                    // Bounds query before next frame must safely return None instead of stale coords.
                    let bounds = view.bounds_for_range(
                        0..2,
                        Bounds::new(point(px(0.0), px(0.0)), size(px(560.0), px(480.0))),
                        window,
                        cx,
                    );
                    check!(
                        bounds.is_none(),
                        "E2E-003: bounds_for_range must not read stale snapshot after set_state"
                    );
                })
                .unwrap();
            }

            // -----------------------------------------------------------------
            // E2E-004 (P0 #4): Decoration `Precedence::Highest` beats `Low`
            // -----------------------------------------------------------------
            {
                let high_bg: gpui::Hsla = rgb(0xff0000).into();
                let low_bg: gpui::Hsla = rgb(0x0000ff).into();
                let high_decs = RangeSet::of([RangeEntry::point(
                    0,
                    0,
                    Decoration::Line(LineStyle {
                        background_color: Some(high_bg),
                        ..Default::default()
                    }),
                )]);
                let low_decs = RangeSet::of([RangeEntry::point(
                    0,
                    0,
                    Decoration::Line(LineStyle {
                        background_color: Some(low_bg),
                        ..Default::default()
                    }),
                )]);

                win.update(cx, |view, _, cx| {
                    view.set_state(
                        EditorState::create(
                            "styled line",
                            (
                                basic_setup(),
                                decorations(low_decs).with_precedence(Precedence::Low),
                                decorations(high_decs).with_precedence(Precedence::Highest),
                            ),
                        ),
                        cx,
                    );
                })
                .unwrap();
                draw_frame(win.into(), cx);

                win.update(cx, |view, _, _| {
                    let snap = view.layout_snapshot().expect("snapshot ready");
                    let bg = snap.visible_lines[0].style.background_color;
                    check!(
                        bg == Some(high_bg),
                        "E2E-004: Precedence::Highest LineStyle must beat Low (expected red, got {bg:?})"
                    );
                })
                .unwrap();
            }

            // -----------------------------------------------------------------
            // E2E-005 (P0 #9): Vertical cursor movement skips folded lines
            // -----------------------------------------------------------------
            {
                let doc = "fn a() {\n    line1;\n    line2;\n    line3;\n}\nafter_fold";
                win.update(cx, |view, window, cx| {
                    view.set_state(
                        EditorState::create(doc, (basic_setup(), code_folding())),
                        cx,
                    );
                    let _ = view.dispatch(TransactionSpec::new().effect(FoldAtLine(0)), cx);
                    let _ = view.dispatch(TransactionSpec::new().cursor(0), cx);
                    view.focus(window, cx);
                })
                .unwrap();
                draw_frame(win.into(), cx);

                win.update(cx, |view, window, cx| {
                    let dn = view.move_vertically(true, 1, false, window);
                    let _ = view.dispatch(dn, cx);
                    let head = view.state().selection().main().head;
                    let line = view.state().doc().line_of_byte(head);
                    check!(
                        line == 5,
                        "E2E-005: Down arrow from folded line 0 must skip hidden lines 1..=4 and land on line 5 (got line {line}, head={head})"
                    );
                })
                .unwrap();
            }

            // -----------------------------------------------------------------
            // E2E-006 (P0 #10): Higher-precedence key chord beats lower prefix
            // -----------------------------------------------------------------
            {
                let single_hits = Arc::new(AtomicUsize::new(0));
                let chord_hits = Arc::new(AtomicUsize::new(0));
                let s_cb = Arc::clone(&single_hits);
                let c_cb = Arc::clone(&chord_hits);

                win.update(cx, |view, window, cx| {
                    view.set_state(
                        EditorState::create(
                            "chord test",
                            (
                                basic_setup(),
                                keymap([KeyBinding::new("Mod-a", move |_, _, _| {
                                    s_cb.fetch_add(1, Ordering::SeqCst);
                                    true
                                })]),
                                keymap([KeyBinding::new("Mod-a Mod-b", move |_, _, _| {
                                    c_cb.fetch_add(1, Ordering::SeqCst);
                                    true
                                })])
                                .with_precedence(Precedence::Highest),
                            ),
                        ),
                        cx,
                    );
                    view.focus(window, cx);
                })
                .unwrap();
                draw_frame(win.into(), cx);

                send_key(win.into(), "a", Some("a"), mod_modifiers(), cx);
                send_key(win.into(), "b", Some("b"), mod_modifiers(), cx);

                check!(
                    chord_hits.load(Ordering::SeqCst) == 1
                        && single_hits.load(Ordering::SeqCst) == 0,
                    "E2E-006: Highest-precedence chord Mod-a Mod-b must not be shadowed by Default Mod-a (chord={}, single={})",
                    chord_hits.load(Ordering::SeqCst),
                    single_hits.load(Ordering::SeqCst)
                );
            }

            // -----------------------------------------------------------------
            // E2E-007 (P0 #13): SearchBarView isolates focus, shortcuts & Tab
            // -----------------------------------------------------------------
            {
                let host_shortcut_hits = Arc::new(AtomicUsize::new(0));
                let h_cb = Arc::clone(&host_shortcut_hits);
                win.update(cx, |view, window, cx| {
                    view.set_state(
                        EditorState::create(
                            "hello world",
                            (
                                basic_setup(),
                                search_ext(),
                                keymap([KeyBinding::new("Mod-k", move |_, _, _| {
                                    h_cb.fetch_add(1, Ordering::SeqCst);
                                    true
                                })]),
                            ),
                        ),
                        cx,
                    );
                    view.focus(window, cx);
                    let _ = view.dispatch(
                        TransactionSpec::new().effect(OpenSearch(None)),
                        cx,
                    );
                })
                .unwrap();
                draw_frame(win.into(), cx);
                draw_frame(win.into(), cx);

                // While SearchBarView's Find input is focused, pressing Mod-k or Tab
                // must NOT trigger host's Mod-k binding or insert tabs into Find query.
                send_key(win.into(), "k", Some("k"), mod_modifiers(), cx);
                send_key(win.into(), "tab", None, Modifiers::default(), cx);
                draw_frame(win.into(), cx);

                win.update(cx, |view, _, _| {
                    let q = view.state().field::<SearchField>().query.query.clone();
                    check!(
                        host_shortcut_hits.load(Ordering::SeqCst) == 0,
                        "E2E-007: unbound shortcut Mod-k in SearchBarView leaked to host editor"
                    );
                    check!(
                        !q.contains('\t') && !q.contains("  "),
                        "E2E-007: Tab inside SearchBarView inserted spaces/tab into query ({q:?})"
                    );
                    check!(
                        view.state().doc().to_string() == "hello world",
                        "E2E-007: host document was mutated while SearchBarView was focused"
                    );
                })
                .unwrap();
            }

            // -----------------------------------------------------------------
            // E2E-008: Interactive mouse clicks, double/triple click, Shift-click,
            // Alt+Click multi-cursor, gutter hit on wrapped row 1, ViewPlugin
            // create/update lifecycle, and BlockReplacement viewport stability
            // -----------------------------------------------------------------
            {
                let gutter_clicks = Arc::new(AtomicUsize::new(0));
                let gc = Arc::clone(&gutter_clicks);
                let long_wrap = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau upsilon phi chi psi omega";

                win.update(cx, |view, window, cx| {
                    view.set_state(
                        EditorState::create(
                            long_wrap,
                            (
                                basic_setup(),
                                damirror::gutter(ClickGutter { clicks: gc }),
                            ),
                        ),
                        cx,
                    );
                    view.focus(window, cx);
                })
                .unwrap();
                draw_frame(win.into(), cx);

                // Double-click word "alpha" near start -> selects "alpha".
                let (word_pt, alt_pt, wrapped_gutter_pt) = win
                    .update(cx, |view, _, _| {
                        let snap = view.layout_snapshot().expect("snapshot ready");
                        let wpt = point(snap.content_origin.x + px(12.0), snap.content_origin.y + px(8.0));
                        let apt = point(snap.content_origin.x + px(60.0), snap.content_origin.y + px(8.0));
                        // Second visual row Y for the soft-wrapped line 0, at gutter X:
                        let row1_y = snap.visual_rows.get(1).map(|r| r.y_top + px(6.0)).unwrap_or(snap.content_origin.y + px(28.0));
                        let gx = snap
                            .gutter_hits
                            .last()
                            .map(|g| g.bounds.origin.x + px(8.0))
                            .unwrap_or(px(10.0));
                        (wpt, apt, point(gx, row1_y))
                    })
                    .unwrap();

                cx.update_window(win.into(), |_, window, cx| {
                    let _ = window.dispatch_event(
                        PlatformInput::MouseDown(MouseDownEvent {
                            button: MouseButton::Left,
                            position: word_pt,
                            modifiers: Modifiers::default(),
                            click_count: 2,
                            first_mouse: false,
                        }),
                        cx,
                    );
                    let _ = window.dispatch_event(
                        PlatformInput::MouseUp(MouseUpEvent {
                            button: MouseButton::Left,
                            position: word_pt,
                            modifiers: Modifiers::default(),
                            click_count: 2,
                        }),
                        cx,
                    );
                })
                .unwrap();

                win.update(cx, |view, _, _| {
                    let sel = view.state().selection().main().as_range();
                    check!(
                        view.state().doc().slice_str(sel.clone()) == "alpha",
                        "E2E-008a: double-click must select 'alpha', got {:?}",
                        view.state().doc().slice_str(sel)
                    );
                })
                .unwrap();

                // Alt+Click adds a second cursor.
                cx.update_window(win.into(), |_, window, cx| {
                    let _ = window.dispatch_event(
                        PlatformInput::MouseDown(MouseDownEvent {
                            button: MouseButton::Left,
                            position: alt_pt,
                            modifiers: Modifiers {
                                alt: true,
                                ..Default::default()
                            },
                            click_count: 1,
                            first_mouse: false,
                        }),
                        cx,
                    );
                    let _ = window.dispatch_event(
                        PlatformInput::MouseUp(MouseUpEvent {
                            button: MouseButton::Left,
                            position: alt_pt,
                            modifiers: Modifiers {
                                alt: true,
                                ..Default::default()
                            },
                            click_count: 1,
                        }),
                        cx,
                    );
                })
                .unwrap();

                win.update(cx, |view, _, _| {
                    check!(
                        view.state().selection().ranges().len() == 2,
                        "E2E-008b: Alt+Click must add a second cursor (got {})",
                        view.state().selection().ranges().len()
                    );
                })
                .unwrap();

                // Click gutter on row 1 of soft-wrapped line 0 -> should fire Gutter::on_click (P2).
                cx.update_window(win.into(), |_, window, cx| {
                    let _ = window.dispatch_event(
                        PlatformInput::MouseDown(MouseDownEvent {
                            button: MouseButton::Left,
                            position: wrapped_gutter_pt,
                            modifiers: Modifiers::default(),
                            click_count: 1,
                            first_mouse: false,
                        }),
                        cx,
                    );
                })
                .unwrap();
                check!(
                    gutter_clicks.load(Ordering::SeqCst) == 1,
                    "E2E-008c: gutter click on wrapped row 1 must invoke Gutter::on_click (hits={})",
                    gutter_clicks.load(Ordering::SeqCst)
                );

                // P2: Newly added ViewPlugin must NOT receive update() on the same tx as create().
                let creates = Arc::new(AtomicUsize::new(0));
                let updates = Arc::new(AtomicUsize::new(0));
                let c_ref = Arc::clone(&creates);
                let u_ref = Arc::clone(&updates);
                struct LifePlugin {
                    u: Arc<AtomicUsize>,
                }
                impl ViewPlugin for LifePlugin {
                    fn update(
                        &mut self,
                        _u: &ViewUpdate,
                        _vp: Viewport,
                        _cx: &mut gpui::Context<EditorView>,
                    ) {
                        self.u.fetch_add(1, Ordering::SeqCst);
                    }
                }
                let comp = Compartment::new();
                win.update(cx, |view, _, cx| {
                    view.set_state(EditorState::create("abc", (basic_setup(), comp.of(()))), cx);
                    let plugin_ext = view_plugin(move |_, _| {
                        c_ref.fetch_add(1, Ordering::SeqCst);
                        LifePlugin {
                            u: Arc::clone(&u_ref),
                        }
                    });
                    let _ = view.dispatch(
                        TransactionSpec::new().effect(comp.reconfigure(plugin_ext)),
                        cx,
                    );
                })
                .unwrap();
                check!(
                    creates.load(Ordering::SeqCst) == 1 && updates.load(Ordering::SeqCst) == 0,
                    "E2E-008d: newly added ViewPlugin must not run update() on the creating tx (creates={}, updates={})",
                    creates.load(Ordering::SeqCst),
                    updates.load(Ordering::SeqCst)
                );

                // P2: BlockReplacement filling entire viewport must not collapse viewport to 0..0.
                let seen_vp = Arc::new(std::sync::Mutex::new(Viewport::default()));
                let seen_vp_cb = Arc::clone(&seen_vp);
                struct VpObserver(Arc<std::sync::Mutex<Viewport>>);
                impl ViewPlugin for VpObserver {
                    fn decorations(
                        &self,
                        _state: &EditorState,
                        viewport: Viewport,
                        _is_focused: bool,
                    ) -> Option<RangeSet<Decoration>> {
                        *self.0.lock().unwrap() = viewport;
                        None
                    }
                }
                let block_decs = RangeSet::of([RangeEntry::new(
                    0,
                    15,
                    Decoration::Replace {
                        widget: Some(Arc::new(DummyBlockWidget)),
                        inclusive: false,
                        block: true,
                    },
                )]);
                win.update(cx, |view, _, cx| {
                    view.set_state(
                        EditorState::create(
                            "line0\nline1\nline2\nline3\nline4",
                            (
                                basic_setup(),
                                decorations(block_decs),
                                view_plugin(move |_, _| VpObserver(Arc::clone(&seen_vp_cb))),
                            ),
                        ),
                        cx,
                    );
                })
                .unwrap();
                draw_frame(win.into(), cx);
                draw_frame(win.into(), cx);
                let vp = *seen_vp.lock().unwrap();
                check!(
                    vp.to > vp.from,
                    "E2E-008e: Viewport must not collapse to 0..0 when covered by a BlockReplacement (got {vp:?})"
                );
            }

            // -----------------------------------------------------------------
            // E2E-009: highlight_selection_matches + LintGutter + 2,000-line scroll
            // -----------------------------------------------------------------
            {
                let mut big = String::new();
                for i in 0..2000 {
                    big.push_str(&format!("fn func_{i}() {{ let token = {i}; }}\n"));
                }
                win.update(cx, |view, window, cx| {
                    let st = EditorState::create_with_selection(
                        big.as_str(),
                        EditorSelection::single(21, 26), // "token"
                        (
                            basic_setup(),
                            theme(EditorTheme::dark()),
                            highlight_selection_matches(),
                            lint_ext(),
                        ),
                    );
                    view.set_state(st, cx);
                    let _ = view.dispatch(
                        set_diagnostics_spec([Diagnostic::error(0..2, "err on line 0")]),
                        cx,
                    );
                    view.focus(window, cx);
                })
                .unwrap();
                draw_frame(win.into(), cx);
                win.update(cx, |view, _, _| {
                    let snap = view.layout_snapshot().expect("2000-line snapshot ready");
                    check!(
                        !snap.visible_lines.is_empty() && snap.visible_lines.len() < 100,
                        "E2E-009: virtualized viewport should only lay out visible lines (got {})",
                        snap.visible_lines.len()
                    );
                    let _ = view.plugin_decorations(true);
                    let _ = view.state().try_field::<FoldField>();
                })
                .unwrap();
            }

            // =================================================================
            // E2E-010: Mod-x cuts the whole line when nothing is selected, and
            //          falls through to normal selection cut when text is selected.
            // =================================================================
            {
                win.update(cx, |view, window, cx| {
                    let st = EditorState::create_with_selection(
                        "first\nsecond\nthird",
                        EditorSelection::cursor(8), // inside "second"
                        basic_setup(),
                    );
                    view.set_state(st, cx);
                    view.focus(window, cx);
                })
                .unwrap();
                draw_frame(win.into(), cx);

                let mod_mods = Modifiers {
                    platform: cfg!(target_os = "macos"),
                    control: !cfg!(target_os = "macos"),
                    ..Default::default()
                };
                send_key(win.into(), "x", None, mod_mods, cx);
                draw_frame(win.into(), cx);
                let after_empty_cut = win
                    .update(cx, |view, _, _| view.state().doc().to_string())
                    .unwrap();
                check!(
                    after_empty_cut == "first\nthird",
                    "E2E-010: Mod-x with empty selection should cut whole line (got {after_empty_cut:?})"
                );

                // Paste at start of line 0 restores the cut line as a full line.
                win.update(cx, |view, _, cx| {
                    let _ = view.dispatch(TransactionSpec::new().cursor(0), cx);
                })
                .unwrap();
                send_key(win.into(), "v", None, mod_mods, cx);
                draw_frame(win.into(), cx);
                let after_paste = win
                    .update(cx, |view, _, _| view.state().doc().to_string())
                    .unwrap();
                check!(
                    after_paste == "second\nfirst\nthird",
                    "E2E-010: Mod-v after line cut should paste full line (got {after_paste:?})"
                );

                // With a non-empty selection, Mod-x cuts only the selected range.
                win.update(cx, |view, _, cx| {
                    let _ = view.dispatch(
                        TransactionSpec::new().selection(EditorSelection::single(0, 3)),
                        cx,
                    );
                })
                .unwrap();
                send_key(win.into(), "x", None, mod_mods, cx);
                draw_frame(win.into(), cx);
                let after_sel_cut = win
                    .update(cx, |view, _, _| view.state().doc().to_string())
                    .unwrap();
                check!(
                    after_sel_cut == "ond\nfirst\nthird",
                    "E2E-010: Mod-x with selection should cut only selection (got {after_sel_cut:?})"
                );
            }

            if !failures.is_empty() {
                for f in &failures {
                    eprintln!("{f}");
                }
                panic!(
                    "e2e_interactive failed with {} failure(s) (see stderr above)",
                    failures.len()
                );
            }

            println!("e2e_interactive: all 10 E2E checks passed!");
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
