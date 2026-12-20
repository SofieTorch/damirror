//! Standard editing commands, default keymaps, and coalescing Undo/Redo history
//! for `damirror` — mirroring `@codemirror/commands` and built strictly on top of
//! public `damirror-state` and `damirror-view` APIs.

pub mod editing;
pub mod history;
pub mod keymap;

pub use editing::{
    CommentTokensFacet, comment_tokens, copy_line_down_spec, copy_line_up_spec, cut_line_spec,
    delete_backward_spec, delete_backward_with_decorations_spec, delete_forward_spec,
    delete_forward_with_decorations_spec, delete_line_backward_spec, delete_selections_spec,
    delete_word_backward_spec, indent_less_spec, indent_more_spec, insert_tab_spec,
    insert_text_spec, move_doc_boundary_spec, move_horizontal_spec,
    move_horizontal_with_decorations_spec, move_line_boundary_spec, move_line_down_spec,
    move_line_up_spec, select_all_spec, selected_text, toggle_line_comment_spec,
};
pub use history::{
    HistoryConfig, HistoryField, HistoryState, history, history_keymap, history_with_config, redo,
    redo_spec, undo, undo_spec,
};
pub use keymap::{cut_line_on_empty_selection, default_keymap};
