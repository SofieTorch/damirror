//! Named regression test suite locking down every historical bug fixed in `damirror`
//! so none can silently reappear.
//!
//! Runs on the main thread (`harness = false`) using real synchronous GPUI
//! `window.draw(cx)` frames (zero timer sleeps).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use damirror::{
    Affinity, AtomicRanges, CloseSearch, CompletionField, CompletionKind, CompletionOption,
    CompletionResult, Decoration, EditorSelection, EditorState, EditorTheme, EditorView, Gutter,
    GutterMarker, KeyBinding, LineInfo, LineStyle, MoveCompletionSelection, OpenSearch, Panel,
    PanelPosition, RangeEntry, RangeSet, SearchField, SearchQuery, SetSearchQuery, TooltipSpec,
    TransactionSpec, UserEvent, ViewPlugin, Viewport, Widget, accept_completion_spec,
    autocomplete_ext, basic_setup, completion_source_fn, decorations,
    delete_backward_with_decorations_spec, facet_of, find_all_matches, gutter, keymap,
    move_horizontal_with_decorations_spec, on_editor_mouse_down, panel, search_ext,
    set_hover_tooltip_spec, skip_atomic_ranges, theme, view::cursor::visual_line_range_at,
    view_plugin,
};
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext, Bounds, Entity, FontWeight, IntoElement,
    KeyDownEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement,
    Pixels, PlatformInput, Styled, Window, WindowBounds, WindowOptions, div, point, px, rgb, size,
};

fn draw_frame(win: AnyWindowHandle, cx: &mut gpui::AsyncApp) {
    cx.update_window(win, |_, window, cx| {
        window.refresh();
        let _ = window.draw(cx);
    })
    .expect("headless GPUI draw frame succeeded");
}

fn main() {
    gpui_platform::headless().run(|cx: &mut App| {
        let bounds = Bounds::new(gpui::point(px(0.0), px(0.0)), size(px(560.0), px(480.0)));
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

            // -----------------------------------------------------------------
            // REG-001 & REG-002: Padded quote Up-arrow & H1 Down-arrow goal_x
            // Historical bug: pixel-probing (`caret.y ± 2px`) got stuck inside
            // quote padding_top and jumped H1 Down-arrow to column 0.
            // -----------------------------------------------------------------
            {
                let doc = "\
= Welcome to damirror

Body line directly beneath the heading.

> A padded blockquote mentioning headings that soft-wraps across multiple visual rows cleanly.";
                let text = damirror::Text::from(doc);
                let l0 = text.line_info(0);
                let l4 = text.line_info(4);
                let decs = RangeSet::of([
                    RangeEntry::point(
                        l0.from,
                        0,
                        Decoration::Line(LineStyle {
                            font_size: Some(px(28.0)),
                            line_height: Some(px(38.0)),
                            font_weight: Some(FontWeight::BOLD),
                            padding_top: px(12.0),
                            padding_bottom: px(8.0),
                            ..Default::default()
                        }),
                    ),
                    RangeEntry::point(
                        l4.from,
                        0,
                        Decoration::Line(LineStyle {
                            border_left: Some((px(3.0), rgb(0xcba6f7).into())),
                            padding_top: px(6.0),
                            padding_bottom: px(6.0),
                            ..Default::default()
                        }),
                    ),
                ]);

                win.update(cx, |view, _w, cx| {
                    let st = EditorState::create(
                        text.clone(),
                        (basic_setup(), theme(EditorTheme::dark()), decorations(decs)),
                    );
                    view.set_state(st, cx);
                })
                .unwrap();
                draw_frame(win.into(), cx);

                win.update(cx, |view, window, cx| {
                    // REG-001: Up from "headings" in padded quote must exit to blank line 3.
                    let headings_pos = doc.find("headings").unwrap() + 2;
                    let _ = view.dispatch(TransactionSpec::new().cursor(headings_pos), cx);
                    let up = view.move_vertically(false, 1, false, window);
                    let _ = view.dispatch(up, cx);
                    assert_eq!(
                        view.state().doc().line_of_byte(view.state().selection().main().head),
                        3,
                        "REG-001: Up arrow inside padded quote must escape to line 3"
                    );

                    // REG-002: Down from "Welcome" in H1 -> blank line 1 -> line 2 preserving goal_x (> 40px).
                    let welcome_pos = doc.find("Welcome").unwrap() + 4;
                    let _ = view.dispatch(TransactionSpec::new().cursor(welcome_pos), cx);
                    let dn1 = view.move_vertically(true, 1, false, window);
                    let _ = view.dispatch(dn1, cx);
                    assert_eq!(
                        view.state().doc().line_of_byte(view.state().selection().main().head),
                        1
                    );
                    let dn2 = view.move_vertically(true, 1, false, window);
                    let _ = view.dispatch(dn2, cx);
                    let m = view.state().selection().main();
                    assert_eq!(view.state().doc().line_of_byte(m.head), 2);
                    assert!(
                        m.head > view.state().doc().line_info(2).from,
                        "REG-002: H1 Down arrow must preserve horizontal goal_x, not jump to col 0"
                    );
                })
                .unwrap();
            }

            // -----------------------------------------------------------------
            // REG-003: Triple-click visual row never paints phantom rect on prev line
            // Historical bug: closed interval check painted a 7px selection rect at
            // the trailing newline of the preceding heading.
            // -----------------------------------------------------------------
            {
                let doc = "== Features Heading\nTry selecting this visual row when it wraps cleanly across a narrow viewport width.";
                win.update(cx, |view, _w, cx| {
                    view.set_state(
                        EditorState::create(doc, (basic_setup(), theme(EditorTheme::dark()))),
                        cx,
                    );
                })
                .unwrap();
                draw_frame(win.into(), cx);

                win.update(cx, |view, window, _cx| {
                    let snap = view.layout_snapshot().expect("snapshot populated");
                    let l1 = view.state().doc().line_info(1);
                    let vis_row0 = visual_line_range_at(
                        view.state(),
                        Some(snap),
                        l1.from + 4,
                        Affinity::Downstream,
                        window,
                    );
                    let rects = snap.selection_rects_for_range(vis_row0);
                    let l1_vl = snap.visible_line(1).unwrap();
                    assert_eq!(
                        rects.len(),
                        1,
                        "REG-003: visual-row selection must produce exactly 1 rect, got {rects:?}"
                    );
                    assert_eq!(
                        rects[0].origin.y,
                        l1_vl.origin.y + l1_vl.style.padding_top,
                        "REG-003: selection rect must sit strictly on line 1, never leak onto line 0"
                    );
                })
                .unwrap();
            }

            // -----------------------------------------------------------------
            // REG-004: Pressing Enter repeatedly at EOF never resets scroll_y to 0
            // Historical bug: HeightMap::sync_line_count reset measured heights on
            // line-count change, shrinking total_height and clamping scroll_y to 0.
            // -----------------------------------------------------------------
            {
                let mut long = String::from("= Tall Heading\n\n");
                for i in 0..35 {
                    long.push_str(&format!("Paragraph line number {i} with sample prose.\n"));
                }
                let eof = long.len();
                win.update(cx, |view, _w, cx| {
                    view.set_state(
                        EditorState::create_with_selection(
                            long,
                            EditorSelection::cursor(eof),
                            (basic_setup(), theme(EditorTheme::dark())),
                        ),
                        cx,
                    );
                })
                .unwrap();
                draw_frame(win.into(), cx);

                let mut prev_scroll = px(0.0);
                for step in 0..6 {
                    win.update(cx, |view, _w, cx| {
                        let end = view.state().doc().len_bytes();
                        let _ = view.dispatch(
                            TransactionSpec::new()
                                .insert(end, "\n")
                                .cursor(end + 1)
                                .scroll_into_view(true),
                            cx,
                        );
                    })
                    .unwrap();
                    draw_frame(win.into(), cx);
                    win.update(cx, |view, _w, _cx| {
                        let cur = view.scroll_y();
                        assert!(
                            cur >= prev_scroll && cur > px(0.0),
                            "REG-004: Enter step {step} reset scroll_y ({prev_scroll:?} -> {cur:?})"
                        );
                        prev_scroll = cur;
                    })
                    .unwrap();
                }
            }

            // -----------------------------------------------------------------
            // REG-005: Panel::to_element calling `view.read(cx)` never panics
            // Historical bug: synchronous Panel::to_element inside EditorView::render
            // triggered GPUI `cannot read EditorView while it is already being updated`.
            // -----------------------------------------------------------------
            {
                struct ReentrantCheckPanel(Arc<AtomicUsize>);
                impl Panel for ReentrantCheckPanel {
                    fn position(&self) -> PanelPosition {
                        PanelPosition::Bottom
                    }
                    fn to_element(
                        &self,
                        state: &EditorState,
                        view: &Entity<EditorView>,
                        _window: &mut Window,
                        cx: &mut App,
                    ) -> AnyElement {
                        assert_eq!(
                            state.doc().len_bytes(),
                            view.read(cx).state().doc().len_bytes()
                        );
                        self.0.fetch_add(1, Ordering::SeqCst);
                        div().h(px(22.0)).child("OK").into_any_element()
                    }
                }

                let hits = Arc::new(AtomicUsize::new(0));
                let hits_in = Arc::clone(&hits);
                win.update(cx, |view, _w, cx| {
                    view.set_state(
                        EditorState::create("Panel test", (basic_setup(), panel(ReentrantCheckPanel(hits_in)))),
                        cx,
                    );
                })
                .unwrap();
                draw_frame(win.into(), cx);
                assert!(
                    hits.load(Ordering::SeqCst) >= 1,
                    "REG-005: PanelSlot must execute Panel::to_element without re-entrancy panic"
                );
            }

            // -----------------------------------------------------------------
            // REG-006 & REG-007: SearchBarView nested EditorView never panics on
            // entity re-entrancy, and case-insensitive UTF-8 search handles em-dashes
            // and multi-byte chars cleanly.
            // -----------------------------------------------------------------
            {
                let utf8_doc = "Café — damirror — CAFÉ — 日本語 — Damirror!";
                win.update(cx, |view, _w, cx| {
                    view.set_state(
                        EditorState::create(utf8_doc, (basic_setup(), search_ext())),
                        cx,
                    );
                    let _ = view.dispatch(
                        TransactionSpec::new()
                            .effect(OpenSearch(Some("café".into())))
                            .effect(SetSearchQuery(SearchQuery::new("café"))),
                        cx,
                    );
                })
                .unwrap();
                // Two synchronous frames mount & seed nested Find/Replace EditorViews!
                draw_frame(win.into(), cx);
                draw_frame(win.into(), cx);

                win.update(cx, |view, _w, cx| {
                    let s = view.state().field::<SearchField>();
                    assert!(s.open);
                    assert_eq!(
                        s.matches.len(),
                        2,
                        "REG-007: case-insensitive UTF-8 search must find both Café & CAFÉ"
                    );
                    let dash_matches = find_all_matches(view.state().doc(), &SearchQuery::new("—"));
                    assert_eq!(dash_matches.len(), 4);
                    let _ = view.dispatch(TransactionSpec::new().effect(CloseSearch), cx);
                })
                .unwrap();
                draw_frame(win.into(), cx);
            }

            // -----------------------------------------------------------------
            // REG-008: AtomicRanges skip cleanly without spinning on boundaries
            // and step one-by-one across adjacent atomic spans.
            // -----------------------------------------------------------------
            {
                let state = EditorState::create(
                    "x[AAA][BBB]y",
                    (
                        facet_of::<AtomicRanges>(RangeSet::of([RangeEntry::new(1, 6, ())])),
                        decorations(RangeSet::of([RangeEntry::new(
                            6,
                            11,
                            Decoration::replace(None),
                        )])),
                    ),
                );
                assert_eq!(skip_atomic_ranges(&state, 1, 2, false), 6);
                assert_eq!(skip_atomic_ranges(&state, 6, 7, false), 11);
                assert_eq!(skip_atomic_ranges(&state, 11, 10, true), 6);
                assert_eq!(skip_atomic_ranges(&state, 6, 5, true), 1);
            }

            // -----------------------------------------------------------------
            // REG-009: Autocomplete triggers on `/`, draws TooltipFacet in a real
            // GPUI frame, cycles selection, and accepts cleanly.
            // -----------------------------------------------------------------
            {
                let src = completion_source_fn(|ctx| {
                    let range = ctx.match_before(|c| c == '/' || c.is_ascii_alphabetic())?;
                    let typed = ctx.doc.slice_str(range.clone());
                    typed.strip_prefix('/')?;
                    Some(CompletionResult {
                        from: range.start,
                        to: range.end,
                        options: vec![
                            CompletionOption::new("Alpha")
                                .with_kind(CompletionKind::Command)
                                .with_apply("ALPHA"),
                            CompletionOption::new("Beta")
                                .with_kind(CompletionKind::Command)
                                .with_apply("BETA"),
                        ],
                    })
                });

                win.update(cx, |view, _w, cx| {
                    view.set_state(
                        EditorState::create("", (basic_setup(), autocomplete_ext(), src)),
                        cx,
                    );
                    let _ = view.dispatch(
                        TransactionSpec::new()
                            .insert(0, "/")
                            .cursor(1)
                            .user_event(UserEvent::input_type()),
                        cx,
                    );
                })
                .unwrap();
                draw_frame(win.into(), cx);

                win.update(cx, |view, _w, cx| {
                    assert!(view.state().field::<CompletionField>().active.is_some());
                    let _ = view.dispatch(
                        TransactionSpec::new().effect(MoveCompletionSelection(1)),
                        cx,
                    );
                    let accept = accept_completion_spec(view.state(), None).unwrap();
                    let _ = view.dispatch(accept, cx);
                    assert_eq!(view.state().doc().to_string(), "BETA");
                })
                .unwrap();
                draw_frame(win.into(), cx);
            }

            // -----------------------------------------------------------------
            // REG-010: ViewPlugin-hidden text (Decoration::replace without manual
            // AtomicRanges) is skipped cleanly on horizontal motion and Backspace.
            // -----------------------------------------------------------------
            {
                struct HideSpanPlugin;
                impl ViewPlugin for HideSpanPlugin {
                    fn decorations(
                        &self,
                        _state: &EditorState,
                        _viewport: Viewport,
                        _is_focused: bool,
                    ) -> Option<RangeSet<Decoration>> {
                        Some(RangeSet::of([RangeEntry::new(
                            2,
                            7,
                            Decoration::replace(None),
                        )]))
                    }
                }

                win.update(cx, |view, _w, cx| {
                    view.set_state(
                        EditorState::create_with_selection(
                            "ab[HID]cd",
                            EditorSelection::cursor(2),
                            (basic_setup(), view_plugin(|_, _| HideSpanPlugin)),
                        ),
                        cx,
                    );
                    assert_eq!(view.skip_atomic_ranges(2, 3, false), 7);
                    assert_eq!(view.skip_atomic_ranges(7, 6, true), 2);

                    let decos = view.plugin_decorations(true);
                    let right =
                        move_horizontal_with_decorations_spec(view.state(), &decos, false, false, false);
                    let _ = view.dispatch(right, cx);
                    assert_eq!(
                        view.state().selection().main().head,
                        7,
                        "Right arrow must skip over ViewPlugin-hidden span 2..7"
                    );

                    // Backspace right after 2..7 deletes the entire hidden span cleanly.
                    let decos = view.plugin_decorations(true);
                    let del = delete_backward_with_decorations_spec(view.state(), &decos);
                    let _ = view.dispatch(del, cx);
                    assert_eq!(view.state().doc().to_string(), "abcd");
                })
                .unwrap();
                draw_frame(win.into(), cx);
            }

            // -----------------------------------------------------------------
            // REG-011: Multi-stroke key chords (`Ctrl-k Ctrl-s`) buffer prefix
            // strokes, execute on completion, and cancel cleanly on mismatch.
            // -----------------------------------------------------------------
            {
                let chord_hits = Arc::new(AtomicUsize::new(0));
                let chord_hits_cb = Arc::clone(&chord_hits);

                win.update(cx, |view, window, cx| {
                    view.set_state(
                        EditorState::create(
                            "hello",
                            (
                                basic_setup(),
                                keymap([KeyBinding::new("Ctrl-k Ctrl-s", move |_, _, _| {
                                    chord_hits_cb.fetch_add(1, Ordering::SeqCst);
                                    true
                                })]),
                            ),
                        ),
                        cx,
                    );
                    view.focus(window, cx);
                })
                .unwrap();
                draw_frame(win.into(), cx);

                let ctrl_k = PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke {
                        modifiers: Modifiers {
                            control: true,
                            ..Default::default()
                        },
                        key: "k".into(),
                        key_char: None,
                    },
                    is_held: false,
                    prefer_character_input: false,
                });
                let ctrl_s = PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke {
                        modifiers: Modifiers {
                            control: true,
                            ..Default::default()
                        },
                        key: "s".into(),
                        key_char: None,
                    },
                    is_held: false,
                    prefer_character_input: false,
                });
                let bad_x = PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke {
                        modifiers: Modifiers::default(),
                        key: "x".into(),
                        key_char: Some("x".into()),
                    },
                    is_held: false,
                    prefer_character_input: false,
                });

                cx.update_window(win.into(), |_, window, cx| {
                    let _ = window.dispatch_event(ctrl_k.clone(), cx);
                })
                .unwrap();
                win.update(cx, |view, _, _| {
                    assert_eq!(view.pending_chord().len(), 1);
                    assert_eq!(chord_hits.load(Ordering::SeqCst), 0);
                })
                .unwrap();

                cx.update_window(win.into(), |_, window, cx| {
                    let _ = window.dispatch_event(ctrl_s, cx);
                })
                .unwrap();
                win.update(cx, |view, _, _| {
                    assert!(view.pending_chord().is_empty());
                    assert_eq!(chord_hits.load(Ordering::SeqCst), 1);
                })
                .unwrap();

                // Prefix followed by unbound key cancels chord without inserting text.
                cx.update_window(win.into(), |_, window, cx| {
                    let _ = window.dispatch_event(ctrl_k, cx);
                    let _ = window.dispatch_event(bad_x, cx);
                })
                .unwrap();
                win.update(cx, |view, _, _| {
                    assert!(view.pending_chord().is_empty());
                    assert_eq!(view.state().doc().to_string(), "hello");
                })
                .unwrap();
            }

            // -----------------------------------------------------------------
            // REG-012 & REG-013: General pointer hooks (`on_editor_mouse_down`)
            // + GPUI widget gutter markers (`GutterMarker::widget`).
            // -----------------------------------------------------------------
            {
                struct BreakpointDotWidget;
                impl Widget for BreakpointDotWidget {
                    fn eq_key(&self) -> u64 {
                        1
                    }
                    fn to_element(
                        &self,
                        _state: &EditorState,
                        _view: &Entity<EditorView>,
                        _window: &mut Window,
                        _cx: &mut App,
                    ) -> AnyElement {
                        div()
                            .w(px(8.0))
                            .h(px(8.0))
                            .rounded(px(4.0))
                            .bg(rgb(0xf38ba8))
                            .into_any_element()
                    }
                }

                struct BreakpointGutter;
                impl Gutter for BreakpointGutter {
                    fn width(&self, _state: &EditorState, _theme: &EditorTheme) -> Pixels {
                        px(18.0)
                    }
                    fn marker(
                        &self,
                        _state: &EditorState,
                        line_info: LineInfo,
                        _is_active: bool,
                        _theme: &EditorTheme,
                    ) -> Option<GutterMarker> {
                        (line_info.index == 0)
                            .then(|| GutterMarker::widget(Arc::new(BreakpointDotWidget)))
                    }
                }

                let intercepted_pos = Arc::new(AtomicUsize::new(usize::MAX));
                let intercepted_cb = Arc::clone(&intercepted_pos);

                win.update(cx, |view, _w, cx| {
                    view.set_state(
                        EditorState::create_with_selection(
                            "click_target_word",
                            EditorSelection::cursor(0),
                            (
                                basic_setup(),
                                gutter(BreakpointGutter),
                                on_editor_mouse_down(move |ev, _, _, _| {
                                    if let Some(pos) = ev.pos {
                                        intercepted_cb.store(pos, Ordering::SeqCst);
                                        return true;
                                    }
                                    false
                                }),
                            ),
                        ),
                        cx,
                    );
                })
                .unwrap();
                draw_frame(win.into(), cx);

                let click_pt = win
                    .update(cx, |view, _, _| {
                        let snap = view.layout_snapshot().expect("snapshot with widget gutter");
                        assert!(snap.gutter_hits.iter().any(|h| h.gutter_index == 1));
                        point(snap.content_origin.x + px(40.0), snap.content_origin.y + px(8.0))
                    })
                    .unwrap();

                cx.update_window(win.into(), |_, window, cx| {
                    let _ = window.dispatch_event(
                        PlatformInput::MouseDown(MouseDownEvent {
                            button: MouseButton::Left,
                            position: click_pt,
                            modifiers: Modifiers::default(),
                            click_count: 1,
                            first_mouse: false,
                        }),
                        cx,
                    );
                })
                .unwrap();

                win.update(cx, |view, _, _| {
                    let pos = intercepted_pos.load(Ordering::SeqCst);
                    assert!(
                        pos > 0 && pos <= "click_target_word".len(),
                        "on_editor_mouse_down must receive hit-tested doc pos, got {pos}"
                    );
                    assert_eq!(
                        view.state().selection().main().head,
                        0,
                        "consumed mouse_down must prevent default caret movement"
                    );
                })
                .unwrap();
            }

            // -----------------------------------------------------------------
            // REG-014: Async pushed hover tooltips (`set_hover_tooltip_spec`) &
            // `Mod--` keybinding work cleanly in real GPUI frames.
            // -----------------------------------------------------------------
            {
                let zoom_out_hits = Arc::new(AtomicUsize::new(0));
                let zoom_out_cb = Arc::clone(&zoom_out_hits);

                win.update(cx, |view, window, cx| {
                    view.set_state(
                        EditorState::create(
                            "hover_symbol_here",
                            (
                                basic_setup(),
                                keymap([KeyBinding::new("Mod--", move |_, _, _| {
                                    zoom_out_cb.fetch_add(1, Ordering::SeqCst);
                                    true
                                })]),
                            ),
                        ),
                        cx,
                    );
                    view.focus(window, cx);
                })
                .unwrap();
                draw_frame(win.into(), cx);

                // Hover over text via MouseMoveEvent and push an async LSP-style hover tooltip!
                let hover_pt = win
                    .update(cx, |view, _, _| {
                        let snap = view.layout_snapshot().expect("snapshot ready");
                        point(
                            snap.content_origin.x + px(30.0),
                            snap.content_origin.y + px(8.0),
                        )
                    })
                    .unwrap();

                cx.update_window(win.into(), |_, window, cx| {
                    let _ = window.dispatch_event(
                        PlatformInput::MouseMove(MouseMoveEvent {
                            position: hover_pt,
                            pressed_button: None,
                            modifiers: Modifiers::default(),
                        }),
                        cx,
                    );
                })
                .unwrap();

                let hovered_offset = win
                    .update(cx, |view, _, cx| {
                        let pos = view.hover_pos().expect("hover_pos populated on mouse move");
                        let _ = view.dispatch(
                            set_hover_tooltip_spec(TooltipSpec::below(pos, |_, _, _, _| {
                                div()
                                    .w(px(140.0))
                                    .h(px(28.0))
                                    .bg(rgb(0x1e1e2e))
                                    .child("LSP hover doc")
                                    .into_any_element()
                            })),
                            cx,
                        );
                        pos
                    })
                    .unwrap();
                draw_frame(win.into(), cx);

                win.update(cx, |view, _, cx| {
                    let snap = view.layout_snapshot().expect("snapshot with pushed hover");
                    assert!(
                        snap.interactive_regions.iter().any(|r| {
                            r.doc_range == (hovered_offset..hovered_offset)
                                && r.bounds.size.width >= px(130.0)
                        }),
                        "pushed hover tooltip must lay out into interactive_regions"
                    );
                    // Editing the document automatically clears stale pushed hover tooltips.
                    let _ = view.dispatch(TransactionSpec::new().insert(0, "x"), cx);
                    assert!(view.pushed_hover_tooltip().is_none());
                })
                .unwrap();

                // Verify `Mod--` dispatches cleanly!
                let mod_minus = PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke {
                        modifiers: Modifiers {
                            platform: cfg!(target_os = "macos"),
                            control: !cfg!(target_os = "macos"),
                            ..Default::default()
                        },
                        key: "-".into(),
                        key_char: Some("-".into()),
                    },
                    is_held: false,
                    prefer_character_input: false,
                });
                cx.update_window(win.into(), |_, window, cx| {
                    let _ = window.dispatch_event(mod_minus, cx);
                })
                .unwrap();
                assert_eq!(zoom_out_hits.load(Ordering::SeqCst), 1);
            }

            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
