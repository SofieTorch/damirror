//! GPUI view, layout, cursor geometry, display projection, decorations/widgets,
//! overlays (panels & tooltips), keymaps, view plugins, gutters, and platform input
//! layer for `damirror` — mirroring `@codemirror/view`.

pub mod cursor;
pub mod decoration;
pub mod display_map;
pub mod element;
pub mod events;
pub mod gutter;
pub mod height_map;
pub mod input;
pub mod keymap;
pub mod layout;
pub mod overlay;
pub mod plugin;
pub mod theme;
pub mod view;

pub use cursor::{
    TripleClickBehavior, TripleClickBehaviorFacet, line_range_at, next_word_boundary,
    prev_word_boundary, triple_click_behavior, word_range_at,
};
pub use damirror_state as state;
pub use decoration::{Decoration, DecorationsFacet, LineStyle, MarkStyle, Widget, decorations};
pub use display_map::{
    AttachedBlockWidget, BlockPlan, BlockReplacement, InlineDeco, LinePiece, LineProjection,
    skip_atomic_ranges, skip_atomic_ranges_with,
};
pub use element::EditorElement;
pub use events::{
    DropHandlerFn, DropHandlersFacet, EditorDropEvent, EditorPointerEvent, PointerEventKind,
    PointerHandlerFn, PointerHandlersFacet, on_editor_drop, on_editor_mouse_down,
    on_editor_mouse_move, on_editor_mouse_up, pointer_handler,
};
pub use gutter::{Gutter, GutterFacet, GutterMarker, gutter, line_numbers};
pub use keymap::{CommandFn, KeyBinding, KeyPattern, KeySequence, KeymapFacet, keymap};
pub use layout::{
    CaretGeometry, GutterHit, HeightMap, HitTestResult, InteractiveRegion, LaidOutLine,
    LayoutSnapshot, LineVisualRow, PreparedInlineWidget, RichSegment, RichVisualRow, VisibleLine,
    VisualRow,
};
pub use overlay::{
    ClearHoverTooltip, HoverTooltipFacet, HoverTooltipSource, Panel, PanelFacet, PanelPosition,
    SetHoverTooltip, TooltipBuilder, TooltipFacet, TooltipSpec, clear_hover_tooltip_spec,
    hover_tooltip, panel, set_hover_tooltip_spec, tooltip,
};
pub use plugin::{
    ViewPlugin, Viewport, highlight_active_line, highlight_active_line_color, view_plugin,
};
pub use theme::{
    EditorTheme, LineWrapping, PlaceholderFacet, ScrollPastEndFacet, ThemeFacet, ThemeOverride,
    line_wrapping, placeholder, scroll_past_end, theme, theme_override,
};
pub use view::{
    ClickAddsSelectionFacet, ClickAddsSelectionFn, Editor, EditorEvent, EditorView,
    RectangularSelectionFacet, UpdateListenerFacet, ViewUpdate, click_adds_selection,
    click_adds_selection_when, rectangular_selection, update_listener,
};
