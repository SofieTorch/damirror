//! Pluggable gutter columns (`Gutter`, `GutterMarker`, `GutterFacet`) and the
//! built-in [`line_numbers`] gutter extension.

use std::sync::Arc;

use damirror_state::{EditorState, Extension, Facet, LineInfo, facet_of};
use gpui::{Context, FontWeight, Hsla, Pixels, SharedString, Window, px};

use crate::theme::EditorTheme;
use crate::view::EditorView;

/// Visual marker painted inside a [`Gutter`] column alongside a logical line.
#[derive(Clone, Debug)]
pub struct GutterMarker {
    pub text: SharedString,
    pub color: Option<Hsla>,
    pub font_weight: Option<FontWeight>,
}

/// A pluggable gutter column rendered to the left of text content (line numbers,
/// fold indicators, git diff markers, breakpoints).
pub trait Gutter: Send + Sync + 'static {
    /// Pixel width reserved for this gutter column.
    fn width(&self, state: &EditorState, theme: &EditorTheme) -> Pixels;

    /// Returns the marker to render aligned with the first visual row of `line_info`.
    fn marker(
        &self,
        state: &EditorState,
        line_info: LineInfo,
        is_active_line: bool,
        theme: &EditorTheme,
    ) -> Option<GutterMarker>;

    /// Right-aligns marker text within the column (`true` for line numbers).
    fn align_right(&self) -> bool {
        true
    }

    /// Optional click handler invoked when the user clicks inside this gutter
    /// column on `line_info` (e.g., fold/unfold toggle or breakpoint).
    /// Return `true` to consume the click without moving the text cursor.
    fn on_click(
        &self,
        _line_info: LineInfo,
        _view: &mut EditorView,
        _window: &mut Window,
        _cx: &mut Context<EditorView>,
    ) -> bool {
        false
    }
}

/// Facet collecting all active [`Gutter`] columns in precedence order.
pub struct GutterFacet;

impl Facet for GutterFacet {
    type Input = Arc<dyn Gutter>;
    type Output = Vec<Arc<dyn Gutter>>;

    fn combine(inputs: &[&Arc<dyn Gutter>]) -> Vec<Arc<dyn Gutter>> {
        inputs.iter().map(|g| Arc::clone(g)).collect()
    }
}

/// Registers a [`Gutter`] column as an [`Extension`].
pub fn gutter(g: impl Gutter) -> Extension {
    facet_of::<GutterFacet>(Arc::new(g))
}

// ---------------------------------------------------------------------------
// Built-in Gutter plugin: `line_numbers`
// ---------------------------------------------------------------------------

struct LineNumbersGutter;

impl Gutter for LineNumbersGutter {
    fn width(&self, state: &EditorState, theme: &EditorTheme) -> Pixels {
        let lines = state.doc().len_lines().max(1);
        let digits = (lines.ilog10() as usize + 1).max(2);
        let char_w = f32::from(theme.font_size) * 0.62;
        px((digits as f32) * char_w + 16.0)
    }

    fn marker(
        &self,
        _state: &EditorState,
        line_info: LineInfo,
        is_active_line: bool,
        theme: &EditorTheme,
    ) -> Option<GutterMarker> {
        Some(GutterMarker {
            text: SharedString::from((line_info.index + 1).to_string()),
            color: Some(if is_active_line {
                theme.gutter_active_foreground
            } else {
                theme.gutter_foreground
            }),
            font_weight: if is_active_line {
                Some(FontWeight::SEMIBOLD)
            } else {
                None
            },
        })
    }
}

/// Opt-in line-numbers gutter extension built strictly on [`GutterFacet`].
pub fn line_numbers() -> Extension {
    gutter(LineNumbersGutter)
}
