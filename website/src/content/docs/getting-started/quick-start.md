---
title: Quick Start
description: Embed a fully functional damirror editor inside a stock GPUI 0.3 window in under 40 lines of Rust.
---

`damirror` separates long-lived editor state from declarative GPUI rendering:

1. Create an immutable `EditorState` with your initial text and extensions (such as `basic_setup()`).
2. Construct a long-lived `Entity<EditorView>` once inside your parent view (just like CodeMirror's `new EditorView({ state })`).
3. Render `Editor::new(&self.editor)` inside `Render::render` with any standard GPUI `Styled` modifiers (`.size_full()`, `.rounded_md()`, `.border_1()`, etc.).

## Minimal GPUI Application

```rust
use damirror::{
    Editor, EditorEvent, EditorState, EditorTheme, EditorView,
    basic_setup, search_ext, theme,
};
use gpui::{
    App, AppContext, Bounds, Context, Entity, IntoElement, ParentElement,
    Render, Styled, Window, WindowBounds, WindowOptions, div, px, size,
};

struct MyEditorApp {
    editor: Entity<EditorView>,
}

impl MyEditorApp {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = EditorState::create(
            "Hello damirror!\nTry typing, Cmd/Ctrl+Z undo, Cmd/Ctrl+F find, or Alt+Click multi-cursor.",
            (
                basic_setup(),
                search_ext(),
                theme(EditorTheme::dark()),
            ),
        );

        let editor = cx.new(|cx| EditorView::new(state, window, cx));
        editor.read(cx).focus(window, cx);

        // Optional: react to document/selection updates via GPUI EventEmitter
        cx.subscribe(&editor, |_this, _ed, event: &EditorEvent, _cx| {
            if let EditorEvent::Update(update) = event && update.doc_changed() {
                // e.g., schedule autosave or update a status bar
            }
        })
        .detach();

        Self { editor }
    }
}

impl Render for MyEditorApp {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(Editor::new(&self.editor).size_full())
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(900.0), px(600.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| MyEditorApp::new(window, cx)),
        )
        .detach();
        cx.activate(true);
    });
}
```

## Dispatching Transactions Programmatically

Read immutable state or dispatch edits/effects from anywhere you hold `Entity<EditorView>`:

```rust
use damirror::{TransactionSpec, UserEvent};

editor.update(cx, |view, cx| {
    let _ = view.dispatch(
        TransactionSpec::new()
            .insert(0, "// Generated header\n")
            .user_event(UserEvent::input_type())
            .scroll_into_view(true),
        cx,
    );
});

let text = editor.read(cx).state().doc().to_string();
```

Next, read [State, Facets & Compartments](../../concepts/state-and-extensions/) or jump straight into [Plugin Tutorial 1: Custom Keybindings](../../tutorials/custom-keybindings/).
