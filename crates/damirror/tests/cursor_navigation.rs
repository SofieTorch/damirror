//! End-to-end headless GPUI tests verifying real GPUI text shaping, soft-wrapping,
//! padded headings/quotes, vertical `goal_x` navigation, visual line boundaries,
//! and visual vs logical triple/quadruple-click selection.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use damirror::{
    Affinity, Decoration, DecorationsFacet, EditorSelection, EditorState, EditorTheme, EditorView,
    LineStyle, MarkStyle, Panel, PanelPosition, RangeEntry, RangeSet, SelectionRange, TooltipSpec,
    TransactionSpec, Widget, panel, theme, tooltip,
    view::cursor::{
        move_to_visual_line_boundary_spec, move_vertically_spec, visual_line_range_at,
    },
};
use gpui::{
    AnyElement, App, AppContext, Bounds, Entity, FontWeight, IntoElement, ParentElement, Styled,
    Window, WindowBounds, WindowOptions, div, px, rgb, rgba, size,
};

const TEST_DOC: &str = "\
= Welcome to damirror

An extensible, CodeMirror 6-inspired editor component built for `GPUI 0.3`.

== Features Working Right Now
Try typing, selecting with mouse drag, double-clicking words, triple-clicking lines, \
or pressing arrow keys across soft-wrapped paragraphs and emojis like 👨‍👩‍👧‍👦 and café!

> This quote line and the headings above are styled purely by an external `StateField` \
plugin emitting `Decoration::Line` and `Decoration::Mark` — zero core editor changes!
";

fn test_decorations(doc: &damirror::Text) -> RangeSet<Decoration> {
    let mut entries = Vec::new();
    for i in 0..doc.len_lines() {
        let info = doc.line_info(i);
        let text = doc.line_text(i);
        if text.starts_with("= ") {
            entries.push(RangeEntry::point(
                info.from,
                0,
                Decoration::Line(LineStyle {
                    font_size: Some(px(26.0)),
                    line_height: Some(px(36.0)),
                    font_weight: Some(FontWeight::BOLD),
                    padding_top: px(10.0),
                    padding_bottom: px(4.0),
                    ..Default::default()
                }),
            ));
        } else if text.starts_with("== ") {
            entries.push(RangeEntry::point(
                info.from,
                0,
                Decoration::Line(LineStyle {
                    font_size: Some(px(20.0)),
                    line_height: Some(px(29.0)),
                    padding_top: px(8.0),
                    padding_bottom: px(2.0),
                    ..Default::default()
                }),
            ));
        } else if text.starts_with("> ") {
            entries.push(RangeEntry::point(
                info.from,
                0,
                Decoration::Line(LineStyle {
                    border_left: Some((px(3.0), rgb(0xcba6f7).into())),
                    padding_top: px(2.0),
                    padding_bottom: px(2.0),
                    ..Default::default()
                }),
            ));
        }
        let bytes = text.as_bytes();
        let mut idx = 0;
        while idx < bytes.len() {
            if bytes[idx] == b'`'
                && let Some(rel_end) = text[idx + 1..].find('`')
            {
                entries.push(RangeEntry::new(
                    info.from + idx,
                    info.from + idx + 1 + rel_end + 1,
                    Decoration::Mark(
                        MarkStyle::color(rgb(0xf9e2af).into())
                            .with_background(rgba(0x45475a88).into()),
                    ),
                ));
                idx += 1 + rel_end + 1;
                continue;
            }
            idx += 1;
        }
    }
    RangeSet::of(entries)
}

fn main() {
    gpui_platform::headless().run(|cx: &mut App| {
        let bounds = Bounds::new(gpui::point(px(0.0), px(0.0)), size(px(520.0), px(640.0)));
        let doc = damirror::Text::from(TEST_DOC);
        let decs = test_decorations(&doc);
        let state = EditorState::create(
            doc,
            (theme(EditorTheme::dark()), damirror::decorations(decs)),
        );

        let window_task = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| EditorView::new(state, window, cx)),
        );

        cx.spawn(async move |cx| {
            let panel_hits = Arc::new(AtomicUsize::new(0));
            let widget_hits = Arc::new(AtomicUsize::new(0));
            let tip_hits = Arc::new(AtomicUsize::new(0));
            let panel_hits_in = Arc::clone(&panel_hits);
            let widget_hits_in = Arc::clone(&widget_hits);
            let tip_hits_in = Arc::clone(&tip_hits);

            let window_handle = window_task.await.expect("headless window opened");
            window_handle
                .update(cx, |editor_view, window, cx| {
                    // Force a real prepaint/paint pass so LayoutSnapshot is populated with
                    // GPUI's real text shaping & soft-wrapping at 520px width!
                    window.refresh();

                    let doc = editor_view.state().doc().clone();

                    // Build a realistic wrapped snapshot by directly testing cursor engine
                    // against a narrow wrap width (480px) where paragraphs & quote wrap into
                    // multiple visual rows!
                    let snapshot = damirror::view::layout::LayoutSnapshot::build(
                        0,
                        bounds,
                        gpui::point(px(16.0), px(12.0)),
                        px(488.0),
                        px(640.0),
                        px(0.0),
                        Some(px(488.0)),
                        {
                            let state = editor_view.state();
                            let theme = state.facet::<damirror::ThemeFacet>();
                            let decs = state.facet::<DecorationsFacet>();
                            let mut cur_y = px(0.0);
                            let mut vls = Vec::new();
                            for i in 0..doc.len_lines() {
                                let info = doc.line_info(i);
                                let text = doc.line_text(i);
                                let (ls, marks) =
                                    damirror::view::layout::collect_line_decorations(&decs, info);
                                let laid = damirror::view::layout::shape_uniform_line(
                                    &text,
                                    &theme,
                                    &ls,
                                    &marks,
                                    None,
                                    Some(px(488.0)),
                                    window,
                                );
                                let h = laid.height();
                                vls.push(damirror::view::VisibleLine {
                                    line_info: info,
                                    origin: gpui::point(px(16.0), px(12.0) + cur_y),
                                    style: ls,
                                    laid_out: laid,
                                    visual_row_range: 0..0,
                                });
                                cur_y += h;
                            }
                            vls
                        },
                    );

                    // Sanity check: the quote line (line 7) really wrapped into >= 2 visual rows!
                    let quote_vl = snapshot.visible_line(7).expect("quote line visible");
                    assert!(
                        quote_vl.laid_out.visual_row_count() >= 2,
                        "expected quote line to wrap into >=2 visual rows, got {}",
                        quote_vl.laid_out.visual_row_count()
                    );

                    // -------------------------------------------------------
                    // Test 1: Quote ("headings") + Up Arrow moves cleanly out!
                    // -------------------------------------------------------
                    let headings_pos = TEST_DOC.find("headings").unwrap() + 3;
                    let _ = editor_view.dispatch(TransactionSpec::new().cursor(headings_pos), cx);

                    let spec_up1 = move_vertically_spec(
                        editor_view.state(),
                        Some(&snapshot),
                        false,
                        1,
                        false,
                        window,
                    );
                    let _ = editor_view.dispatch(spec_up1, cx);
                    let after_up1 = editor_view.state().selection().main();
                    // Line 7 row 0 -> moves up to blank Line 6 (NOT trapped in quote!)
                    assert_eq!(doc.line_of_byte(after_up1.head), 6);
                    let saved_goal_x = after_up1.goal_x.expect("goal_x preserved on blank line");
                    assert!(saved_goal_x > 50.0, "expected non-zero goal_x, got {saved_goal_x}");

                    // Press Up again -> lands on last wrapped sub-row of Line 5.
                    // If that final sub-row is shorter than `saved_goal_x`, caret clamps cleanly
                    // to its end (`row.width`) while still preserving `goal_x`!
                    let spec_up2 = move_vertically_spec(
                        editor_view.state(),
                        Some(&snapshot),
                        false,
                        1,
                        false,
                        window,
                    );
                    let _ = editor_view.dispatch(spec_up2, cx);
                    let after_up2 = editor_view.state().selection().main();
                    assert_eq!(doc.line_of_byte(after_up2.head), 5);
                    assert_eq!(after_up2.goal_x, Some(saved_goal_x));
                    let vr2_idx = snapshot
                        .visual_row_for_cursor(after_up2.head, after_up2.affinity, &doc)
                        .unwrap();
                    let vr2_width = f32::from(snapshot.visual_rows[vr2_idx].width);
                    let expected_x2 = saved_goal_x.min(vr2_width);
                    let landed_x2 = f32::from(
                        snapshot
                            .content_x_for_cursor(after_up2.head, after_up2.affinity, &doc)
                            .unwrap(),
                    );
                    assert!(
                        (landed_x2 - expected_x2).abs() < 20.0,
                        "expected caret X ~{expected_x2} on last sub-row (width={vr2_width}), got {landed_x2}"
                    );

                    // Press Up a 3rd time -> moves up to the full-width wrapped sub-row above
                    // inside Line 5 and snaps right back to `saved_goal_x`!
                    let spec_up3 = move_vertically_spec(
                        editor_view.state(),
                        Some(&snapshot),
                        false,
                        1,
                        false,
                        window,
                    );
                    let _ = editor_view.dispatch(spec_up3, cx);
                    let after_up3 = editor_view.state().selection().main();
                    assert_eq!(doc.line_of_byte(after_up3.head), 5);
                    assert_eq!(after_up3.goal_x, Some(saved_goal_x));
                    let vr3_idx = snapshot
                        .visual_row_for_cursor(after_up3.head, after_up3.affinity, &doc)
                        .unwrap();
                    assert_eq!(vr3_idx + 1, vr2_idx, "must step up exactly 1 visual row");
                    let landed_x3 = f32::from(
                        snapshot
                            .content_x_for_cursor(after_up3.head, after_up3.affinity, &doc)
                            .unwrap(),
                    );
                    assert!(
                        (landed_x3 - saved_goal_x).abs() < 20.0,
                        "expected caret X to restore to ~{saved_goal_x}, got {landed_x3}"
                    );

                    // -------------------------------------------------------
                    // Test 2: Title ("Welcome") + Down Arrow -> blank Line 1 -> Line 2 at same X!
                    // -------------------------------------------------------
                    let welcome_pos = TEST_DOC.find("Welcome").unwrap() + 4;
                    let _ = editor_view.dispatch(TransactionSpec::new().cursor(welcome_pos), cx);
                    let title_x = snapshot
                        .content_x_for_cursor(welcome_pos, Affinity::Downstream, &doc)
                        .unwrap();
                    assert!(f32::from(title_x) > 40.0);

                    // Down #1 -> Line 1 (blank line, NOT offset 0 of Line 0!)
                    let spec_dn1 = move_vertically_spec(
                        editor_view.state(),
                        Some(&snapshot),
                        true,
                        1,
                        false,
                        window,
                    );
                    let _ = editor_view.dispatch(spec_dn1, cx);
                    let after_dn1 = editor_view.state().selection().main();
                    assert_eq!(doc.line_of_byte(after_dn1.head), 1);
                    assert_eq!(after_dn1.goal_x, Some(f32::from(title_x)));

                    // Down #2 -> Line 2 right below "Welcome" at preserved `title_x`!
                    let spec_dn2 = move_vertically_spec(
                        editor_view.state(),
                        Some(&snapshot),
                        true,
                        1,
                        false,
                        window,
                    );
                    let _ = editor_view.dispatch(spec_dn2, cx);
                    let after_dn2 = editor_view.state().selection().main();
                    assert_eq!(doc.line_of_byte(after_dn2.head), 2);
                    let line2_x = snapshot
                        .content_x_for_cursor(after_dn2.head, after_dn2.affinity, &doc)
                        .unwrap();
                    assert!(
                        (f32::from(line2_x) - f32::from(title_x)).abs() < 20.0,
                        "expected Line 2 X ~{}, got {}",
                        f32::from(title_x),
                        f32::from(line2_x)
                    );

                    // -------------------------------------------------------
                    // Test 3: Visual line selection (triple-click) selects ONLY
                    // the clicked visual row, NOT the entire wrapped paragraph!
                    // -------------------------------------------------------
                    let vis_range = visual_line_range_at(
                        editor_view.state(),
                        Some(&snapshot),
                        headings_pos,
                        Affinity::Downstream,
                        window,
                    );
                    let logical_quote = doc.line_info(7);
                    assert_eq!(vis_range.start, logical_quote.from);
                    assert!(
                        vis_range.end < logical_quote.to,
                        "visual row range {vis_range:?} should be strictly shorter than full logical line {}..{}",
                        logical_quote.from,
                        logical_quote.to
                    );

                    // -------------------------------------------------------
                    // Test 4: Visual line end (`Cmd+Right`/`End`) on sub-row 0
                    // lands at soft-wrap boundary with Affinity::Upstream!
                    // -------------------------------------------------------
                    let _ = editor_view.dispatch(TransactionSpec::new().cursor(headings_pos), cx);
                    let spec_end = move_to_visual_line_boundary_spec(
                        editor_view.state(),
                        Some(&snapshot),
                        true,
                        false,
                        window,
                    );
                    let _ = editor_view.dispatch(spec_end, cx);
                    let at_vis_end = editor_view.state().selection().main();
                    assert_eq!(at_vis_end.head, vis_range.end);
                    assert_eq!(at_vis_end.affinity, Affinity::Upstream);

                    // Caret must still resolve visually to sub-row 0, NOT sub-row 1!
                    let vr_idx = snapshot
                        .visual_row_for_cursor(at_vis_end.head, at_vis_end.affinity, &doc)
                        .unwrap();
                    assert_eq!(snapshot.visual_rows[vr_idx].sub_row, 0);

                    // -------------------------------------------------------
                    // Test 5: Multi-cursor preserves independent goal_x!
                    // -------------------------------------------------------
                    let line2_pos = doc.line_info(2).from + 3; // near left of line 2
                    let line5_pos = doc.line_info(5).from + 25; // further right of line 5
                    let _ = editor_view.dispatch(
                        TransactionSpec::new().selection(EditorSelection::create(
                            [SelectionRange::cursor(line2_pos), SelectionRange::cursor(line5_pos)],
                            0,
                        )),
                        cx,
                    );
                    let spec_mc = move_vertically_spec(
                        editor_view.state(),
                        Some(&snapshot),
                        true,
                        1,
                        false,
                        window,
                    );
                    let _ = editor_view.dispatch(spec_mc, cx);
                    let rs = editor_view.state().selection().ranges();
                    assert_eq!(rs.len(), 2);
                    assert!(rs[0].goal_x.unwrap() < rs[1].goal_x.unwrap());

                    // -------------------------------------------------------
                    // Test 6: Clicking inside H1 padding_top / padding_bottom
                    // hits the exact X column (never snaps to offset 0)!
                    // -------------------------------------------------------
                    let title_vl = snapshot.visible_line(0).unwrap();
                    let pad_bottom_y = title_vl.origin.y + title_vl.laid_out.height() - px(1.0);
                    let hit = snapshot.hit_test_point(
                        gpui::point(title_vl.origin.x + title_x, pad_bottom_y),
                        &doc,
                    );
                    assert!(
                        hit.doc_offset > 0 && hit.doc_offset <= doc.line_info(0).to,
                        "click in H1 padding_bottom should land near Welcome, got {}",
                        hit.doc_offset
                    );

                    // -------------------------------------------------------
                    // Test 7: Triple-clicking Line 5 visual row 0 (`Try typing...`)
                    // must NOT paint a phantom newline selection box on Line 4 (`== Features...`)!
                    // -------------------------------------------------------
                    let line5_info = doc.line_info(5);
                    let line5_vis0 = visual_line_range_at(
                        editor_view.state(),
                        Some(&snapshot),
                        line5_info.from + 4,
                        Affinity::Downstream,
                        window,
                    );
                    assert_eq!(line5_vis0.start, line5_info.from);
                    assert!(line5_vis0.end < line5_info.to);
                    let rects = snapshot.selection_rects_for_range(line5_vis0);
                    let line5_vl = snapshot.visible_line(5).unwrap();
                    assert_eq!(
                        rects.len(),
                        1,
                        "triple-click on Line 5 visual row 0 should produce exactly 1 rect, got {rects:?}"
                    );
                    assert_eq!(
                        rects[0].origin.y,
                        line5_vl.origin.y + line5_vl.style.padding_top,
                        "selection rect must lie on Line 5 row 0, not Line 4!"
                    );

                    // -------------------------------------------------------
                    // Test 8: Multi-font CoreText geometry stress test across
                    // Times New Roman, Arial, Georgia, and Menlo at narrow & wide widths!
                    // Verifies:
                    //   (a) grapheme round-trip: offset_for_x(x_for_offset(pos)) == pos
                    //   (b) pixel-sweep monotonicity & grapheme boundary safety
                    //   (c) full-document Down/Up sweep visits every visual row in strict order
                    //   (d) per-row selection_rects produces zero phantom rects on adjacent rows
                    // -------------------------------------------------------
                    const STRESS_DOC: &str = "\
= Proportional Heading Title

iiiiiiiiiiiiiiiiiiii iiiiiiiiiiiiiiiiiiii narrow characters
WWWWWWWWWWWWWWWWWWWW WWWWWWWWWWWWWWWWWWWW wide characters
Mixed `monospace_code_span` inside proportional serif text with `another_token`!

> A padded blockquote spanning multiple soft-wrapped visual rows with emojis 👨‍👩‍👧‍👦 and café and 日本語テキスト!

Short.
";
                    let stress_doc = damirror::Text::from(STRESS_DOC);
                    let stress_decs = test_decorations(&stress_doc);

                    for font_name in ["Times New Roman", "Arial", "Georgia", "Menlo"] {
                        for wrap_w in [320.0f32, 640.0f32] {
                            let mut t = EditorTheme::dark();
                            t.font_family = font_name.into();
                            if font_name != "Menlo" {
                                t.font_size = px(17.0);
                                t.line_height = px(26.0);
                            }

                            let stress_state = EditorState::create(
                                stress_doc.clone(),
                                (theme(t.clone()), damirror::decorations(stress_decs.clone())),
                            );
                            let mut cur_y = px(0.0);
                            let mut vls = Vec::new();
                            let dec_list = stress_state.facet::<DecorationsFacet>();
                            for i in 0..stress_doc.len_lines() {
                                let info = stress_doc.line_info(i);
                                let text = stress_doc.line_text(i);
                                let (ls, marks) = damirror::view::layout::collect_line_decorations(
                                    &dec_list,
                                    info,
                                );
                                let laid = damirror::view::layout::shape_uniform_line(
                                    &text,
                                    &t,
                                    &ls,
                                    &marks,
                                    None,
                                    Some(px(wrap_w)),
                                    window,
                                );
                                let h = laid.height();
                                vls.push(damirror::view::VisibleLine {
                                    line_info: info,
                                    origin: gpui::point(px(16.0), px(12.0) + cur_y),
                                    style: ls,
                                    laid_out: laid,
                                    visual_row_range: 0..0,
                                });
                                cur_y += h;
                            }

                            let snap = damirror::view::layout::LayoutSnapshot::build(
                                0,
                                Bounds::new(
                                    gpui::point(px(0.0), px(0.0)),
                                    size(px(wrap_w + 32.0), px(900.0)),
                                ),
                                gpui::point(px(16.0), px(12.0)),
                                px(wrap_w),
                                px(900.0),
                                px(0.0),
                                Some(px(wrap_w)),
                                vls,
                            );

                            let total_rows = snap.visual_rows.len();
                            assert!(total_rows >= 8, "expected >=8 visual rows for {font_name}");

                            // (a) & (b) & (d): Check every visual row's round-trip, monotonicity,
                            // and zero-leak selection rects.
                            for (vr_idx, vr) in snap.visual_rows.iter().enumerate() {
                                let vl = &snap.visible_lines[vr.visible_line_index];
                                let line_from = vl.line_info.from;

                                // Grapheme round-trip for every grapheme inside this visual row.
                                let mut pos = vr.doc_range.start;
                                while pos < vr.doc_range.end {
                                    let x = vl
                                        .laid_out
                                        .x_for_local_offset_in_row(vr.sub_row, pos - line_from);
                                    let (back, _) =
                                        snap.offset_for_x_in_visual_row(vr_idx, x, &stress_doc);
                                    let back_x = vl
                                        .laid_out
                                        .x_for_local_offset_in_row(vr.sub_row, back - line_from);
                                    assert!(
                                        back == pos || (f32::from(back_x) - f32::from(x)).abs() < 1.0,
                                        "round-trip mismatch ({font_name}@{wrap_w}px, row {vr_idx}): pos={pos} -> x={x:?} -> back={back} (back_x={back_x:?})"
                                    );
                                    pos = stress_doc.next_grapheme(pos);
                                }

                                // Pixel-sweep monotonicity & grapheme boundary check.
                                let mut prev_off = vr.doc_range.start;
                                let max_x = f32::from(vr.width) as i32 + 20;
                                for step_x in (0..=max_x).step_by(3) {
                                    let (off, _) = snap.offset_for_x_in_visual_row(
                                        vr_idx,
                                        px(step_x as f32),
                                        &stress_doc,
                                    );
                                    assert!(
                                        off >= prev_off && off <= vr.doc_range.end,
                                        "non-monotonic hit ({font_name}@{wrap_w}px row {vr_idx}): {prev_off} -> {off} at x={step_x}"
                                    );
                                    assert!(
                                        stress_doc.is_char_boundary(off),
                                        "offset {off} not UTF-8 char boundary"
                                    );
                                    prev_off = off;
                                }

                                // Selection-rect zero-leak check for this visual row.
                                let row_rects = snap.selection_rects_for_range(vr.doc_range.clone());
                                if vr.doc_range.is_empty() {
                                    assert!(row_rects.is_empty());
                                } else {
                                    assert_eq!(
                                        row_rects.len(),
                                        1,
                                        "row {vr_idx} ({font_name}@{wrap_w}px) leaked selection rects: {row_rects:?}"
                                    );
                                    assert_eq!(row_rects[0].origin.y, vr.y_top);
                                }
                            }

                            // (c) Full-document Down sweep then Up sweep from 3 columns.
                            for start_x in [15.0f32, 130.0f32, 260.0f32] {
                                let (start_off, start_aff) =
                                    snap.offset_for_x_in_visual_row(0, px(start_x), &stress_doc);
                                let mut st = stress_state
                                    .update(TransactionSpec::new().selection(
                                        EditorSelection::create(
                                            [SelectionRange::cursor_with_affinity(
                                                start_off, start_aff,
                                            )],
                                            0,
                                        ),
                                    ))
                                    .unwrap()
                                    .into_state();

                                for expected_row in 1..total_rows {
                                    let sp = move_vertically_spec(
                                        &st,
                                        Some(&snap),
                                        true,
                                        1,
                                        false,
                                        window,
                                    );
                                    st = st.update(sp).unwrap().into_state();
                                    let m = st.selection().main();
                                    let landed_row = snap
                                        .visual_row_for_cursor(m.head, m.affinity, &stress_doc)
                                        .unwrap();
                                    assert_eq!(
                                        landed_row, expected_row,
                                        "Down sweep ({font_name}@{wrap_w}px start_x={start_x}) stuck/skipped: expected row {expected_row}, got {landed_row}"
                                    );
                                }

                                for expected_row in (0..total_rows - 1).rev() {
                                    let sp = move_vertically_spec(
                                        &st,
                                        Some(&snap),
                                        false,
                                        1,
                                        false,
                                        window,
                                    );
                                    st = st.update(sp).unwrap().into_state();
                                    let m = st.selection().main();
                                    let landed_row = snap
                                        .visual_row_for_cursor(m.head, m.affinity, &stress_doc)
                                        .unwrap();
                                    assert_eq!(
                                        landed_row, expected_row,
                                        "Up sweep ({font_name}@{wrap_w}px start_x={start_x}) stuck/skipped: expected row {expected_row}, got {landed_row}"
                                    );
                                }
                            }
                        }
                    }

                    // -------------------------------------------------------
                    // Test 9: Scroll-on-Enter regression test!
                    // Pressing Enter repeatedly at the bottom of a tall document with
                    // headings + wrapped paragraphs must scroll smoothly downward and
                    // NEVER reset scroll_y to 0!
                    // -------------------------------------------------------
                    let mut long_doc = String::from(TEST_DOC);
                    for i in 0..25 {
                        long_doc.push_str(&format!("Trailing line {i}\n"));
                    }
                    let ld = damirror::Text::from(long_doc);
                    let ld_decs = test_decorations(&ld);
                    let end_pos = ld.len_bytes();
                    let ld_state = EditorState::create_with_selection(
                        ld,
                        EditorSelection::cursor(end_pos),
                        (theme(EditorTheme::dark()), damirror::decorations(ld_decs)),
                    );
                    editor_view.set_state(ld_state, cx);
                    // Simulate measured heights for top headings/wrapped paragraphs
                    // and pressing Enter 10 times at EOF.
                    let mut prev_scroll = px(0.0);
                    for step in 0..10 {
                        let eof = editor_view.state().doc().len_bytes();
                        let _ = editor_view.dispatch(
                            TransactionSpec::new()
                                .insert(eof, "\n")
                                .cursor(eof + 1)
                                .scroll_into_view(true),
                            cx,
                        );
                        editor_view.scroll_by(px(0.0), cx);
                        // Trigger cursor-visible check against a 400px viewport.
                        let cur_scroll = editor_view.scroll_y_for_viewport(px(400.0));
                        assert!(
                            cur_scroll >= prev_scroll && cur_scroll > px(0.0),
                            "Enter step {step} reset or shrunk scroll: prev={prev_scroll:?}, cur={cur_scroll:?}"
                        );
                        prev_scroll = cur_scroll;
                    }

                    // -------------------------------------------------------
                    // Test 10: Phase 4 `LaidOutLine::Uniform` with `LineProjection`
                    // hiding `= ` and `*` markers (fast path + accurate mapping).
                    // -------------------------------------------------------
                    {
                        let lp_doc = damirror::Text::from("= Hello *bold* world");
                        let lp_decs = vec![RangeSet::of([
                            RangeEntry::new(0, 2, Decoration::replace(None)), // hide "= "
                            RangeEntry::new(8, 9, Decoration::replace(None)), // hide opening "*"
                            RangeEntry::new(13, 14, Decoration::replace(None)), // hide closing "*"
                            RangeEntry::new(
                                9,
                                13,
                                Decoration::Mark(MarkStyle::default().with_weight(FontWeight::BOLD)),
                            ),
                        ])];
                        let info = lp_doc.line_info(0);
                        let line_text = lp_doc.line_text(0);
                        let t = EditorTheme::dark();
                        let (ls, marks) =
                            damirror::view::layout::collect_line_decorations(&lp_decs, info);
                        let inline_decos =
                            damirror::view::display_map::collect_inline_decorations(&lp_decs, info);
                        let proj =
                            damirror::view::display_map::LineProjection::build(&line_text, inline_decos);
                        let (laid, widgets) = damirror::view::layout::shape_line_auto(
                            &line_text,
                            proj,
                            &t,
                            &ls,
                            &marks,
                            None,
                            Some(px(500.0)),
                            None,
                            window,
                            None,
                        );
                        assert!(widgets.is_empty());
                        assert!(
                            matches!(laid, damirror::view::layout::LaidOutLine::Uniform { .. }),
                            "hidden markers without mixed sizes/widgets should stay on Uniform fast path"
                        );
                        // 'H' is at doc byte 2, which must sit at X == 0.0 (because "= " is hidden).
                        assert_eq!(laid.x_for_local_offset_in_row(0, 2), px(0.0));
                        // 'b' (doc 9) and 'o' (doc 10) must strictly advance in X.
                        let x_b = laid.x_for_local_offset_in_row(0, 9);
                        let x_o = laid.x_for_local_offset_in_row(0, 10);
                        assert!(x_o > x_b && x_b > px(0.0));
                        // Hit-testing x_b maps back to doc offset 9 (never inside hidden '*' at 8).
                        let (hit_b, _) = laid.local_offset_for_x_in_row(0, x_b, &lp_doc, 0);
                        assert_eq!(hit_b, 9);
                    }

                    // -------------------------------------------------------
                    // Test 11: Phase 4 `LaidOutLine::Rich` mixed inline font sizes
                    // (11px, 17px, 24px) + hidden markers + soft-wrapping + Up/Down sweep!
                    // -------------------------------------------------------
                    {
                        let rich_src = "\
Top line before rich paragraph
Normal 17px prose with ++HUGE 24px++ emphasis and ^tiny 11px^ note wrapping cleanly across rows!
Bottom line after rich paragraph";
                        let rich_doc = damirror::Text::from(rich_src);
                        let l1 = rich_doc.line_info(1);
                        let l1_text = rich_doc.line_text(1);
                        let plus_open = l1.from + l1_text.find("++").unwrap();
                        let plus_close = plus_open + 2 + "HUGE 24px".len();
                        let hat_open = l1.from + l1_text.find('^').unwrap();
                        let hat_close = hat_open + 1 + "tiny 11px".len();

                        let rich_decs = RangeSet::of([
                            RangeEntry::new(plus_open, plus_open + 2, Decoration::replace(None)),
                            RangeEntry::new(
                                plus_open + 2,
                                plus_close,
                                Decoration::Mark(
                                    MarkStyle::default()
                                        .with_weight(FontWeight::BOLD)
                                        .with_font_size(px(24.0)),
                                ),
                            ),
                            RangeEntry::new(plus_close, plus_close + 2, Decoration::replace(None)),
                            RangeEntry::new(hat_open, hat_open + 1, Decoration::replace(None)),
                            RangeEntry::new(
                                hat_open + 1,
                                hat_close,
                                Decoration::Mark(MarkStyle::default().with_font_size(px(11.0))),
                            ),
                            RangeEntry::new(hat_close, hat_close + 1, Decoration::replace(None)),
                        ]);

                        let mut t = EditorTheme::dark();
                        t.font_family = "Georgia".into();
                        t.font_size = px(17.0);
                        t.line_height = px(26.0);

                        let rich_state = EditorState::create(
                            rich_doc.clone(),
                            (theme(t.clone()), damirror::decorations(rich_decs)),
                        );
                        let dec_list = rich_state.facet::<DecorationsFacet>();
                        let wrap_w = px(320.0);

                        let mut cur_y = px(0.0);
                        let mut vls = Vec::new();
                        for i in 0..rich_doc.len_lines() {
                            let info = rich_doc.line_info(i);
                            let text = rich_doc.line_text(i);
                            let (ls, marks) =
                                damirror::view::layout::collect_line_decorations(&dec_list, info);
                            let inline_decos =
                                damirror::view::display_map::collect_inline_decorations(
                                    &dec_list, info,
                                );
                            let proj = damirror::view::display_map::LineProjection::build(
                                &text,
                                inline_decos,
                            );
                            let (laid, _) = damirror::view::layout::shape_line_auto(
                                &text,
                                proj,
                                &t,
                                &ls,
                                &marks,
                                None,
                                Some(wrap_w),
                                None,
                                window,
                                None,
                            );
                            if i == 1 {
                                assert!(
                                    matches!(laid, damirror::view::layout::LaidOutLine::Rich { .. }),
                                    "line with 24px/11px marks must take LaidOutLine::Rich"
                                );
                                assert!(
                                    laid.visual_row_count() >= 2,
                                    "rich line should wrap into >=2 rows at 320px"
                                );
                                // Row containing 24px run must expand taller than 26px base line height!
                                let max_row_h = laid
                                    .rows()
                                    .iter()
                                    .map(|r| f32::from(r.height))
                                    .fold(0.0f32, f32::max);
                                assert!(
                                    max_row_h > 26.0,
                                    "expected 24px rich row height > 26px, got {max_row_h}"
                                );
                            }
                            let h = laid.height();
                            vls.push(damirror::view::VisibleLine {
                                line_info: info,
                                origin: gpui::point(px(16.0), px(12.0) + cur_y),
                                style: ls,
                                laid_out: laid,
                                visual_row_range: 0..0,
                            });
                            cur_y += h;
                        }

                        let snap = damirror::view::layout::LayoutSnapshot::build(
                            0,
                            Bounds::new(gpui::point(px(0.0), px(0.0)), size(px(360.0), px(500.0))),
                            gpui::point(px(16.0), px(12.0)),
                            wrap_w,
                            px(500.0),
                            px(0.0),
                            Some(wrap_w),
                            vls,
                        );

                        // Full Down sweep then Up sweep through every visual row (including every RichVisualRow)!
                        let total_rows = snap.visual_rows.len();
                        assert!(total_rows >= 4);
                        let mut st = rich_state
                            .update(TransactionSpec::new().cursor(5))
                            .unwrap()
                            .into_state();
                        for expected_row in 1..total_rows {
                            let sp =
                                move_vertically_spec(&st, Some(&snap), true, 1, false, window);
                            st = st.update(sp).unwrap().into_state();
                            let m = st.selection().main();
                            let landed = snap
                                .visual_row_for_cursor(m.head, m.affinity, &rich_doc)
                                .unwrap();
                            assert_eq!(
                                landed, expected_row,
                                "Rich Down sweep expected row {expected_row}, got {landed}"
                            );
                        }
                        for expected_row in (0..total_rows - 1).rev() {
                            let sp =
                                move_vertically_spec(&st, Some(&snap), false, 1, false, window);
                            st = st.update(sp).unwrap().into_state();
                            let m = st.selection().main();
                            let landed = snap
                                .visual_row_for_cursor(m.head, m.affinity, &rich_doc)
                                .unwrap();
                            assert_eq!(
                                landed, expected_row,
                                "Rich Up sweep expected row {expected_row}, got {landed}"
                            );
                        }
                    }

                    // -------------------------------------------------------
                    // Test 12: Phase 4 `BlockPlan` + `HeightMap` multi-line block
                    // replacement accounting (start_line takes widget height,
                    // continuation lines take 0.0, lines below keep exact Y).
                    // -------------------------------------------------------
                    {
                        let blk_doc = damirror::Text::from(
                            "Line 0\n#flashcard(\n  q: \"Q?\",\n  a: \"A.\"\n)\nLine 5",
                        );
                        let rep_from = blk_doc.line_info(1).from;
                        let rep_to = blk_doc.line_info(4).to;
                        let blk_decs = vec![RangeSet::of([RangeEntry::new(
                            rep_from,
                            rep_to,
                            Decoration::replace_block(None),
                        )])];
                        let plan = damirror::view::display_map::BlockPlan::build(&blk_doc, &blk_decs);
                        let mut hm = damirror::view::layout::HeightMap::new(
                            blk_doc.len_lines(),
                            px(24.0),
                        );
                        let rep = plan.replacement_at_line(1).unwrap();
                        assert_eq!(rep.start_line, 1);
                        assert_eq!(rep.end_line, 4);
                        hm.set_height(rep.start_line, px(136.0));
                        for l in (rep.start_line + 1)..=rep.end_line {
                            hm.set_height(l, px(0.0));
                        }
                        assert_eq!(hm.y_of_line(1), px(24.0));
                        assert_eq!(hm.y_of_line(5), px(24.0 + 136.0));
                        assert_eq!(hm.total_height(), px(24.0 + 136.0 + 24.0));
                    }

                    // -------------------------------------------------------
                    // Test 13: Full GPUI frame render with Panel + Tooltip +
                    // Inline Widget + Block Widget (regression test for GPUI
                    // entity re-entrancy inside `EditorView::render`!).
                    // -------------------------------------------------------
                    struct DummyPanel(Arc<AtomicUsize>);
                    impl Panel for DummyPanel {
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
                            // Deliberately verify BOTH `&EditorState` AND `view.read(cx)`
                            // succeed with zero GPUI entity-lease panic!
                            assert_eq!(state.doc().len_bytes(), view.read(cx).state().doc().len_bytes());
                            self.0.fetch_add(1, Ordering::SeqCst);
                            div().h(px(24.0)).child("Panel OK").into_any_element()
                        }
                    }

                    struct DummyWidget(Arc<AtomicUsize>);
                    impl Widget for DummyWidget {
                        fn eq_key(&self) -> u64 {
                            1
                        }
                        fn to_element(
                            &self,
                            state: &EditorState,
                            view: &Entity<EditorView>,
                            _window: &mut Window,
                            cx: &mut App,
                        ) -> AnyElement {
                            assert_eq!(state.doc().len_bytes(), view.read(cx).state().doc().len_bytes());
                            self.0.fetch_add(1, Ordering::SeqCst);
                            div().w(px(18.0)).h(px(18.0)).child("W").into_any_element()
                        }
                    }

                    let full_doc = damirror::Text::from("Hello [x] world\nBlock line\nAfter block");
                    let inline_w = Arc::new(DummyWidget(Arc::clone(&widget_hits_in)));
                    let block_w = Arc::new(DummyWidget(Arc::clone(&widget_hits_in)));
                    let b_info = full_doc.line_info(1);
                    let full_decs = RangeSet::of([
                        RangeEntry::new(6, 9, Decoration::replace(Some(inline_w))),
                        RangeEntry::new(b_info.from, b_info.to, Decoration::replace_block(Some(block_w))),
                    ]);

                    let full_state = EditorState::create(
                        full_doc,
                        (
                            damirror::basic_setup(),
                            panel(DummyPanel(Arc::clone(&panel_hits_in))),
                            damirror::decorations(full_decs),
                            tooltip(TooltipSpec::below(0, move |state, view, _w, cx| {
                                assert_eq!(
                                    state.doc().len_bytes(),
                                    view.read(cx).state().doc().len_bytes()
                                );
                                tip_hits_in.fetch_add(1, Ordering::SeqCst);
                                div().w(px(120.0)).h(px(30.0)).child("Tip").into_any_element()
                            })),
                        ),
                    );
                    editor_view.set_state(full_state, cx);
                })
                .expect("window update succeeded");
            // Execute a deterministic full GPUI frame (`render -> PanelSlot::render -> prepaint -> paint`)!
            cx.update_window(window_handle.into(), |_, window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            })
            .expect("headless draw succeeded");
            let p_count = panel_hits.load(Ordering::SeqCst);
            let w_count = widget_hits.load(Ordering::SeqCst);
            let t_count = tip_hits.load(Ordering::SeqCst);
            // Verify the full GPUI frame really rendered Panel, inline+block Widgets, and Tooltip!
            assert!(p_count >= 1, "expected Panel::to_element to run, got {p_count}");
            assert!(w_count >= 2, "expected inline + block Widget::to_element to run, got {w_count}");
            assert!(t_count >= 1, "expected TooltipSpec::build to run, got {t_count}");
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
