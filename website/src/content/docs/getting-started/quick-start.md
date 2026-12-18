---
title: Quick Start
description: Put a working damirror editor inside a GPUI window in under 50 lines of Rust.
---

Embedding `damirror` in a GPUI app comes down to three simple pieces:

1. **Create an `EditorState`** with your starting text and the extensions you want (like `basic_setup()` for typing, selection, undo/redo, and line numbers).
2. **Wrap it in an `EditorView` entity** once when your view is created. This entity owns scroll position, focus, and live state updates.
3. **Render `Editor::new(&self.editor)`** inside your `Render::render` method and style it with normal GPUI helpers like `.size_full()` or `.border_1()`.

## A Minimal GPUI App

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
            "Hello damirror!\nTry typing, Cmd/Ctrl+Z to undo, Cmd/Ctrl+F to search, or Alt+Click for multiple cursors.",
            (
                basic_setup(),
                search_ext(),
                theme(EditorTheme::dark()),
            ),
        );

        let editor = cx.new(|cx| EditorView::new(state, window, cx));
        editor.read(cx).focus(window, cx);

        // Optional: listen for edits so you can autosave or refresh a status bar
        cx.subscribe(&editor, |_this, _ed, event: &EditorEvent, _cx| {
            if let EditorEvent::Update(update) = event && update.doc_changed() {
                // Document text changed!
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

## Editing and Reading Text From Your App

Every change to an editor goes through a **transaction** — a small description of what should change (text edits, cursor moves, or custom signals). Dispatching a transaction automatically updates selections, undo history, syntax highlighting, and any other active plugin:

```rust
use damirror::{TransactionSpec, UserEvent};

// Insert a header at the top of the document
editor.update(cx, |view, cx| {
    let _ = view.dispatch(
        TransactionSpec::new()
            .insert(0, "// Generated header\n")
            .user_event(UserEvent::input_type())
            .scroll_into_view(true),
        cx,
    );
});

// Read the current document as a plain Rust String
let text = editor.read(cx).state().doc().to_string();
```

Next: [State, Facets & Compartments](../../concepts/state-and-extensions/) or [Tutorial 1: Custom Keybindings](../../tutorials/custom-keybindings/).
