//! Standard editing, cursor navigation, and clipboard keymap (`default_keymap`),
//! registered at [`Precedence::Low`] so user and plugin bindings override it cleanly.

use damirror_state::{EditorSelection, Extension, Precedence, TransactionSpec, UserEvent};
use damirror_view::{KeyBinding, keymap};
use gpui::ClipboardItem;

use crate::editing;

/// Keymap extension that lets `Mod-x` cut the entire current line(s) when nothing is selected.
///
/// When any selection is non-empty, the binding returns `false` so [`default_keymap`]'s
/// standard selection cut runs instead. Registered at [`Precedence::Default`] (above
/// `default_keymap`'s [`Precedence::Low`]).
pub fn cut_line_on_empty_selection() -> Extension {
    keymap([KeyBinding::new("Mod-x", |view, _, cx| {
        let state = view.state();
        if !state.selection().ranges().iter().all(|r| r.is_empty()) {
            return false;
        }
        if let Some((text, spec)) = editing::cut_line_spec(state)
            && let Ok(tr) = view.dispatch(spec, cx)
            && tr.doc_changed()
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        true
    })])
}

/// Standard editing, cursor navigation, and clipboard keybindings—built strictly
/// on public `damirror-view` & `damirror-state` APIs.
pub fn default_keymap() -> Extension {
    let mut bindings = vec![
        // Clipboard & Select All
        KeyBinding::new("Mod-a", |view, _, cx| {
            let spec = editing::select_all_spec(view.state());
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Mod-c", |view, _, cx| {
            let text = editing::selected_text(view.state());
            if !text.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            true
        }),
        KeyBinding::new("Mod-x", |view, _, cx| {
            let text = editing::selected_text(view.state());
            if !text.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                if let Some(spec) = editing::delete_selections_spec(
                    view.state(),
                    UserEvent::new_static("delete.cut"),
                ) {
                    let _ = view.dispatch(spec, cx);
                }
            }
            true
        }),
        KeyBinding::new("Mod-v", |view, _, cx| {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                let spec = editing::insert_text_spec(view.state(), &text, UserEvent::input_paste());
                let _ = view.dispatch(spec, cx);
            }
            true
        }),
        // Basic editing keys
        KeyBinding::new("Backspace", |view, _, cx| {
            let decos = view.plugin_decorations(true);
            let spec = editing::delete_backward_with_decorations_spec(view.state(), &decos);
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Shift-Backspace", |view, _, cx| {
            let decos = view.plugin_decorations(true);
            let spec = editing::delete_backward_with_decorations_spec(view.state(), &decos);
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Delete", |view, _, cx| {
            let decos = view.plugin_decorations(true);
            let spec = editing::delete_forward_with_decorations_spec(view.state(), &decos);
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Enter", |view, _, cx| {
            let spec = editing::insert_text_spec(view.state(), "\n", UserEvent::input_type());
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Shift-Enter", |view, _, cx| {
            let spec = editing::insert_text_spec(view.state(), "\n", UserEvent::input_type());
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Tab", |view, _, cx| {
            let spec = editing::insert_tab_spec(view.state());
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Shift-Tab", |view, _, cx| {
            if let Some(spec) = editing::indent_less_spec(view.state()) {
                let _ = view.dispatch(spec, cx);
            }
            true
        }),
        // Block indentation, line moving/duplication & line commenting
        KeyBinding::new("Mod-]", |view, _, cx| {
            let spec = editing::indent_more_spec(view.state());
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Mod-[", |view, _, cx| {
            if let Some(spec) = editing::indent_less_spec(view.state()) {
                let _ = view.dispatch(spec, cx);
            }
            true
        }),
        KeyBinding::new("Mod-/", |view, _, cx| {
            let spec = editing::toggle_line_comment_spec(view.state());
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Alt-Up", |view, _, cx| {
            if let Some(spec) = editing::move_line_up_spec(view.state()) {
                let _ = view.dispatch(spec, cx);
            }
            true
        }),
        KeyBinding::new("Alt-Down", |view, _, cx| {
            if let Some(spec) = editing::move_line_down_spec(view.state()) {
                let _ = view.dispatch(spec, cx);
            }
            true
        }),
        KeyBinding::new("Shift-Alt-Up", |view, _, cx| {
            let spec = editing::copy_line_up_spec(view.state());
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Shift-Alt-Down", |view, _, cx| {
            let spec = editing::copy_line_down_spec(view.state());
            let _ = view.dispatch(spec, cx);
            true
        }),
        // Character horizontal motion
        KeyBinding::new("Left", |view, _, cx| {
            let decos = view.plugin_decorations(true);
            let spec = editing::move_horizontal_with_decorations_spec(
                view.state(),
                &decos,
                true,
                false,
                false,
            );
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Shift-Left", |view, _, cx| {
            let decos = view.plugin_decorations(true);
            let spec = editing::move_horizontal_with_decorations_spec(
                view.state(),
                &decos,
                true,
                false,
                true,
            );
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Right", |view, _, cx| {
            let decos = view.plugin_decorations(true);
            let spec = editing::move_horizontal_with_decorations_spec(
                view.state(),
                &decos,
                false,
                false,
                false,
            );
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Shift-Right", |view, _, cx| {
            let decos = view.plugin_decorations(true);
            let spec = editing::move_horizontal_with_decorations_spec(
                view.state(),
                &decos,
                false,
                false,
                true,
            );
            let _ = view.dispatch(spec, cx);
            true
        }),
        // Visual vertical motion (via public EditorView API)
        KeyBinding::new("Up", |view, window, cx| {
            let spec = view.move_vertically(false, 1, false, window);
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Shift-Up", |view, window, cx| {
            let spec = view.move_vertically(false, 1, true, window);
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Down", |view, window, cx| {
            let spec = view.move_vertically(true, 1, false, window);
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Shift-Down", |view, window, cx| {
            let spec = view.move_vertically(true, 1, true, window);
            let _ = view.dispatch(spec, cx);
            true
        }),
        // Page Up / Page Down
        KeyBinding::new("PageUp", |view, window, cx| {
            let steps = view.page_row_steps();
            let spec = view.move_vertically(false, steps, false, window);
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Shift-PageUp", |view, window, cx| {
            let steps = view.page_row_steps();
            let spec = view.move_vertically(false, steps, true, window);
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("PageDown", |view, window, cx| {
            let steps = view.page_row_steps();
            let spec = view.move_vertically(true, steps, false, window);
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Shift-PageDown", |view, window, cx| {
            let steps = view.page_row_steps();
            let spec = view.move_vertically(true, steps, true, window);
            let _ = view.dispatch(spec, cx);
            true
        }),
        // Home / End (visual line boundaries) & Mod-Home / Mod-End (document boundaries)
        KeyBinding::new("Home", |view, window, cx| {
            let spec = view.move_to_visual_line_boundary(false, false, window);
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Shift-Home", |view, window, cx| {
            let spec = view.move_to_visual_line_boundary(false, true, window);
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("End", |view, window, cx| {
            let spec = view.move_to_visual_line_boundary(true, false, window);
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Shift-End", |view, window, cx| {
            let spec = view.move_to_visual_line_boundary(true, true, window);
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Mod-Home", |view, _, cx| {
            let spec = editing::move_doc_boundary_spec(view.state(), false, false);
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Mod-Shift-Home", |view, _, cx| {
            let spec = editing::move_doc_boundary_spec(view.state(), false, true);
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Mod-End", |view, _, cx| {
            let spec = editing::move_doc_boundary_spec(view.state(), true, false);
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Escape", |view, _, cx| {
            let sel = view.state().selection();
            if sel.ranges().len() > 1 {
                let main = sel.main();
                let _ = view.dispatch(
                    TransactionSpec::new()
                        .selection(EditorSelection::create([main], 0))
                        .user_event(UserEvent::select()),
                    cx,
                );
                true
            } else {
                false
            }
        }),
        KeyBinding::new("Mod-Shift-End", |view, _, cx| {
            let spec = editing::move_doc_boundary_spec(view.state(), true, true);
            let _ = view.dispatch(spec, cx);
            true
        }),
    ];

    if cfg!(target_os = "macos") || cfg!(target_arch = "wasm32") {
        bindings.extend([
            KeyBinding::new("Alt-Backspace", |view, _, cx| {
                let spec = editing::delete_word_backward_spec(view.state());
                let _ = view.dispatch(spec, cx);
                true
            }),
            KeyBinding::new("Cmd-Backspace", |view, _, cx| {
                let spec = editing::delete_line_backward_spec(view.state());
                let _ = view.dispatch(spec, cx);
                true
            }),
            KeyBinding::new("Alt-Left", |view, _, cx| {
                let decos = view.plugin_decorations(true);
                let spec = editing::move_horizontal_with_decorations_spec(
                    view.state(),
                    &decos,
                    true,
                    true,
                    false,
                );
                let _ = view.dispatch(spec, cx);
                true
            }),
            KeyBinding::new("Alt-Shift-Left", |view, _, cx| {
                let decos = view.plugin_decorations(true);
                let spec = editing::move_horizontal_with_decorations_spec(
                    view.state(),
                    &decos,
                    true,
                    true,
                    true,
                );
                let _ = view.dispatch(spec, cx);
                true
            }),
            KeyBinding::new("Alt-Right", |view, _, cx| {
                let decos = view.plugin_decorations(true);
                let spec = editing::move_horizontal_with_decorations_spec(
                    view.state(),
                    &decos,
                    false,
                    true,
                    false,
                );
                let _ = view.dispatch(spec, cx);
                true
            }),
            KeyBinding::new("Alt-Shift-Right", |view, _, cx| {
                let decos = view.plugin_decorations(true);
                let spec = editing::move_horizontal_with_decorations_spec(
                    view.state(),
                    &decos,
                    false,
                    true,
                    true,
                );
                let _ = view.dispatch(spec, cx);
                true
            }),
            KeyBinding::new("Cmd-Left", |view, window, cx| {
                let spec = view.move_to_visual_line_boundary(false, false, window);
                let _ = view.dispatch(spec, cx);
                true
            }),
            KeyBinding::new("Cmd-Shift-Left", |view, window, cx| {
                let spec = view.move_to_visual_line_boundary(false, true, window);
                let _ = view.dispatch(spec, cx);
                true
            }),
            KeyBinding::new("Cmd-Right", |view, window, cx| {
                let spec = view.move_to_visual_line_boundary(true, false, window);
                let _ = view.dispatch(spec, cx);
                true
            }),
            KeyBinding::new("Cmd-Shift-Right", |view, window, cx| {
                let spec = view.move_to_visual_line_boundary(true, true, window);
                let _ = view.dispatch(spec, cx);
                true
            }),
            KeyBinding::new("Cmd-Up", |view, _, cx| {
                let spec = editing::move_doc_boundary_spec(view.state(), false, false);
                let _ = view.dispatch(spec, cx);
                true
            }),
            KeyBinding::new("Cmd-Shift-Up", |view, _, cx| {
                let spec = editing::move_doc_boundary_spec(view.state(), false, true);
                let _ = view.dispatch(spec, cx);
                true
            }),
            KeyBinding::new("Cmd-Down", |view, _, cx| {
                let spec = editing::move_doc_boundary_spec(view.state(), true, false);
                let _ = view.dispatch(spec, cx);
                true
            }),
            KeyBinding::new("Cmd-Shift-Down", |view, _, cx| {
                let spec = editing::move_doc_boundary_spec(view.state(), true, true);
                let _ = view.dispatch(spec, cx);
                true
            }),
        ]);
    }
    if !cfg!(target_os = "macos") || cfg!(target_arch = "wasm32") {
        bindings.extend([
            KeyBinding::new("Ctrl-Backspace", |view, _, cx| {
                let spec = editing::delete_word_backward_spec(view.state());
                let _ = view.dispatch(spec, cx);
                true
            }),
            KeyBinding::new("Ctrl-Left", |view, _, cx| {
                let decos = view.plugin_decorations(true);
                let spec = editing::move_horizontal_with_decorations_spec(
                    view.state(),
                    &decos,
                    true,
                    true,
                    false,
                );
                let _ = view.dispatch(spec, cx);
                true
            }),
            KeyBinding::new("Ctrl-Shift-Left", |view, _, cx| {
                let decos = view.plugin_decorations(true);
                let spec = editing::move_horizontal_with_decorations_spec(
                    view.state(),
                    &decos,
                    true,
                    true,
                    true,
                );
                let _ = view.dispatch(spec, cx);
                true
            }),
            KeyBinding::new("Ctrl-Right", |view, _, cx| {
                let decos = view.plugin_decorations(true);
                let spec = editing::move_horizontal_with_decorations_spec(
                    view.state(),
                    &decos,
                    false,
                    true,
                    false,
                );
                let _ = view.dispatch(spec, cx);
                true
            }),
            KeyBinding::new("Ctrl-Shift-Right", |view, _, cx| {
                let decos = view.plugin_decorations(true);
                let spec = editing::move_horizontal_with_decorations_spec(
                    view.state(),
                    &decos,
                    false,
                    true,
                    true,
                );
                let _ = view.dispatch(spec, cx);
                true
            }),
        ]);
    }

    keymap(bindings).with_precedence(Precedence::Low)
}
