use e2e_inspector::{E2eInspectorApp, window_options};
use gpui::{App, AppContext};

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        let options = window_options("damirror E2E Inspector", 1160.0, 780.0, cx);
        cx.open_window(options, |window, cx| {
            cx.new(|cx| E2eInspectorApp::new(window, cx))
        })
        .detach();
        cx.activate(true);
    });
}
