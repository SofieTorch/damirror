//! `damirror` — an extensible, CodeMirror 6–inspired editor component for GPUI.
//!
//! This facade crate re-exports [`state`] (`damirror-state`), [`view`] (`damirror-view`),
//! and feature-gated plugin crates such as [`commands`] (`damirror-commands`, enabled by
//! default), plus [`basic_setup`] so downstream GPUI apps only need a single dependency.

#[cfg(feature = "autocomplete")]
pub use damirror_autocomplete as autocomplete;
#[cfg(feature = "commands")]
pub use damirror_commands as commands;
#[cfg(feature = "language")]
pub use damirror_language as language;
#[cfg(feature = "lint")]
pub use damirror_lint as lint;
#[cfg(feature = "search")]
pub use damirror_search as search;
pub use damirror_state as state;
#[cfg(feature = "tree-sitter")]
pub use damirror_tree_sitter as tree_sitter;
pub use damirror_view as view;

pub use damirror_state::{
    AddToHistory, Affinity, Annotation, Assoc, AtomicRanges, ChangeDesc, ChangeDescTable,
    ChangeError, ChangeOp, ChangeSet, ChangeSpec, Compartment, DynamicFieldExt, EditorSelection,
    EditorState, Extension, Facet, FilterResult, IntoExtension, LineInfo, MapMode, Precedence,
    RangeEntry, RangeSet, RangeSetBuilder, ReadOnly, ReconfigureAll, SelectionRange, StateEffect,
    StateField, StateFieldExt, StateFieldKey, TabSize, Text, Transaction, TransactionExtender,
    TransactionFilter, TransactionSpec, UserEvent, facet_from_field, facet_from_field_many,
    facet_of, read_only, tab_size, transaction_extender, transaction_filter,
};
pub use damirror_view::{
    AttachedBlockWidget, BlockPlan, BlockReplacement, ClearHoverTooltip, ClickAddsSelectionFacet,
    ClickAddsSelectionFn, CommandFn, Decoration, DecorationsFacet, DropHandlerFn,
    DropHandlersFacet, Editor, EditorDropEvent, EditorEvent, EditorPointerEvent, EditorTheme,
    EditorView, Gutter, GutterFacet, GutterHit, GutterMarker, HitTestResult, HoverTooltipFacet,
    HoverTooltipSource, InlineDeco, InteractiveRegion, KeyBinding, KeyPattern, KeySequence,
    KeymapFacet, LaidOutLine, LinePiece, LineProjection, LineStyle, LineVisualRow, LineWrapping,
    MarkStyle, Panel, PanelFacet, PanelPosition, PlaceholderFacet, PointerEventKind,
    PointerHandlerFn, PointerHandlersFacet, RectangularSelectionFacet, RichSegment, RichVisualRow,
    ScrollPastEndFacet, SetHoverTooltip, ThemeFacet, ThemeOverride, TooltipBuilder, TooltipFacet,
    TooltipSpec, TripleClickBehavior, TripleClickBehaviorFacet, UpdateListenerFacet, ViewPlugin,
    ViewUpdate, Viewport, VisualRow, Widget, clear_hover_tooltip_spec, click_adds_selection,
    click_adds_selection_when, decorations, gutter, highlight_active_line,
    highlight_active_line_color, hover_tooltip, keymap, line_numbers, line_wrapping,
    on_editor_drop, on_editor_mouse_down, on_editor_mouse_move, on_editor_mouse_up, panel,
    placeholder, pointer_handler, rectangular_selection, scroll_past_end, set_hover_tooltip_spec,
    skip_atomic_ranges, skip_atomic_ranges_with, theme, theme_override, tooltip,
    triple_click_behavior, update_listener, view_plugin,
};

#[cfg(feature = "commands")]
pub use damirror_commands::{
    CommentTokensFacet, HistoryConfig, HistoryField, HistoryState, comment_tokens,
    copy_line_down_spec, copy_line_up_spec, cut_line_on_empty_selection, cut_line_spec,
    default_keymap, delete_backward_spec, delete_backward_with_decorations_spec,
    delete_forward_spec, delete_forward_with_decorations_spec, delete_line_backward_spec,
    delete_selections_spec, delete_word_backward_spec, history, history_keymap,
    history_with_config, indent_less_spec, indent_more_spec, insert_tab_spec, insert_text_spec,
    move_doc_boundary_spec, move_horizontal_spec, move_horizontal_with_decorations_spec,
    move_line_boundary_spec, move_line_down_spec, move_line_up_spec, redo, redo_spec,
    select_all_spec, selected_text, toggle_line_comment_spec, undo, undo_spec,
};

#[cfg(feature = "autocomplete")]
pub use damirror_autocomplete::{
    ActiveCompletion, CloseCompletion, CompletionContext, CompletionField, CompletionKind,
    CompletionOption, CompletionResult, CompletionSource, CompletionSourceFacet, CompletionState,
    MoveCompletionSelection, SetCompletionSelection, SetCompletions, StartCompletion,
    accept_completion_spec, autocomplete as autocomplete_ext, autocomplete_keymap,
    completion_source, completion_source_fn, set_completions_spec,
};

#[cfg(feature = "search")]
pub use damirror_search::{
    CloseSearch, MAX_SEARCH_MATCHES, OpenSearch, SearchField, SearchQuery, SearchState,
    SetSearchQuery, ToggleCaseSensitive, ToggleWholeWord, find_all_matches, find_next_spec,
    find_previous_spec, highlight_selection_matches, open_search_spec, replace_all_spec,
    replace_next_spec, search as search_ext, search_keymap, select_next_occurrence_spec,
};

#[cfg(feature = "language")]
pub use damirror_language::{
    BracketMatch, ClearSyntax, DefaultFoldService, DefaultIndentService, FoldAll, FoldAtLine,
    FoldField, FoldRange, FoldService, FoldServiceFacet, FoldSpan, FoldState, HighlightStyle,
    HighlightStyleFacet, HighlightTag, IndentContext, IndentService, IndentServiceFacet, NodeId,
    ParseOutput, RustTokenizer, SetSyntax, SyntaxField, SyntaxNode, SyntaxProvider,
    SyntaxProviderFacet, SyntaxTree, SyntaxTreeBuilder, SyntaxTreeField, ToggleFoldAtLine, Token,
    TypstTokenizer, UnfoldAll, UnfoldAtLine, async_language, auto_indent, bracket_matching,
    close_brackets, code_folding, default_fold_service, find_matching_bracket, fold_all, fold_code,
    fold_field, fold_gutter, fold_keymap, fold_service, foldable_range, get_indentation,
    highlight_style, indent_line_spec, indent_service, indent_service_fn, language as language_ext,
    language_fn, rust_language, set_syntax_spec, syntax_tree, typst_language, unfold_all,
    unfold_code,
};

#[cfg(feature = "lint")]
pub use damirror_lint::{
    ClearDiagnostics, CloseLintPanel, DEFAULT_ASYNC_LINT_DELAY, Diagnostic, DiagnosticAction,
    DiagnosticActionFn, DiagnosticCounts, ForceLint, LintField, LintSource, LintSourceFacet,
    LintState, OpenLintPanel, SetDiagnostics, Severity, ToggleLintPanel, async_linter,
    async_linter_fn, close_lint_panel, lint as lint_ext, lint_decorations, lint_field, lint_gutter,
    lint_keymap, lint_tooltip, linter, linter_fn, next_diagnostic, next_diagnostic_spec,
    open_lint_panel, previous_diagnostic, previous_diagnostic_spec, set_diagnostics_spec,
    toggle_lint_panel,
};

#[cfg(feature = "tree-sitter")]
pub use damirror_tree_sitter::{
    TreeSitterConfig, TreeSitterFoldService, TreeSitterIndentService, TreeSitterProvider,
    TreeSitterSession, tree_sitter_language,
};

/// Batteries-included starter preset mirroring CodeMirror 6's `basicSetup`:
/// - [`default_keymap`] (`damirror-commands`: standard navigation, editing, clipboard)
/// - [`cut_line_on_empty_selection`] (`damirror-commands`: `Mod-x` cuts the current line when nothing is selected)
/// - [`history()`] (`damirror-commands`: coalescing Undo/Redo + `Mod-z` / `Mod-Shift-z`)
/// - [`click_adds_selection()`] (`damirror-view`: `Alt+Click` multi-cursor)
/// - [`rectangular_selection()`] (`damirror-view`: `Alt+Drag` column box selection)
/// - [`line_numbers`] (`damirror-view`: auto-sized gutter column)
/// - [`highlight_active_line`] (`damirror-view`: active-line background `ViewPlugin`)
/// - [`line_wrapping`]`(true)` (`damirror-view`)
#[cfg(feature = "commands")]
pub fn basic_setup() -> Extension {
    (
        default_keymap(),
        cut_line_on_empty_selection(),
        history(),
        line_numbers(),
        highlight_active_line(),
        click_adds_selection(),
        rectangular_selection(),
        line_wrapping(true),
    )
        .into_extension()
}

#[cfg(all(
    doctest,
    feature = "commands",
    feature = "language",
    feature = "lint",
    feature = "search"
))]
#[doc = include_str!("../../../README.md")]
mod readme_doctests {}
