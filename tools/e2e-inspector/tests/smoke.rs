//! Headless GPUI smoke test for `tools/e2e-inspector`.
//!
//! Boots `E2eInspectorApp` in `gpui_platform::headless()`, renders real frames,
//! and steps through every registered scenario to verify all assertions pass.

use e2e_inspector::{E2eInspectorApp, run_next_step};
use gpui::{AnyWindowHandle, App, AppContext, Bounds, WindowBounds, WindowOptions, px, size};

fn draw_frame(win: AnyWindowHandle, cx: &mut gpui::AsyncApp) {
    cx.update_window(win, |_, window, cx| {
        window.refresh();
        let _ = window.draw(cx);
    })
    .expect("headless window draw pass succeeded");
}

fn main() {
    gpui_platform::headless().run(|cx: &mut App| {
        let bounds = Bounds::new(gpui::point(px(0.0), px(0.0)), size(px(1140.0), px(760.0)));
        let task = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| E2eInspectorApp::new(window, cx)),
        );

        cx.spawn(async move |cx| {
            let win = task.await.expect("e2e-inspector window opened");
            draw_frame(win.into(), cx);

            let entity = win.entity(cx).expect("e2e-inspector entity handle");
            let scenario_count = win.update(cx, |app, _, _| app.scenario_count()).unwrap();
            assert!(scenario_count > 0, "expected at least one E2E scenario");

            for idx in 0..scenario_count {
                win.update(cx, |app, window, cx| {
                    app.load_scenario(idx, window, cx);
                })
                .unwrap();
                draw_frame(win.into(), cx);
                draw_frame(win.into(), cx);

                loop {
                    let ran = cx
                        .update_window(win.into(), |_, window, cx| {
                            run_next_step(&entity, window, cx)
                        })
                        .unwrap();
                    draw_frame(win.into(), cx);
                    draw_frame(win.into(), cx);
                    if !ran {
                        break;
                    }
                }

                let passed = win
                    .update(cx, |app, _, _| app.scenario_passed(idx))
                    .unwrap();
                assert!(
                    passed,
                    "e2e-inspector scenario index {idx} must pass all assertions"
                );
            }

            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
