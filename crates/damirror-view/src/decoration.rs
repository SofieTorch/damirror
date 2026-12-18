//! View-layer decorations (`Mark`, `Line`, `Widget`, `Replace`) and [`DecorationsFacet`].

use std::sync::Arc;

use damirror_state::{EditorState, Extension, Facet, RangeSet, facet_of};
use gpui::{
    AnyElement, App, Entity, FontStyle, FontWeight, Hsla, Pixels, SharedString,
    StrikethroughStyle, UnderlineStyle, Window, px,
};

use crate::view::EditorView;

/// Inline style override applied to a text span via [`Decoration::Mark`].
#[derive(Clone, Debug, Default)]
pub struct MarkStyle {
    pub color: Option<Hsla>,
    pub background_color: Option<Hsla>,
    pub font_weight: Option<FontWeight>,
    pub font_style: Option<FontStyle>,
    pub font_family: Option<SharedString>,
    /// Reserved for mixed inline font sizes (`LaidOutLine::Rich` in Phase 4).
    pub font_size: Option<Pixels>,
    pub underline: Option<UnderlineStyle>,
    pub strikethrough: Option<StrikethroughStyle>,
}

impl MarkStyle {
    pub fn color(color: Hsla) -> Self {
        Self {
            color: Some(color),
            ..Default::default()
        }
    }

    pub fn with_color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    pub fn with_background(mut self, color: Hsla) -> Self {
        self.background_color = Some(color);
        self
    }

    pub fn with_weight(mut self, weight: FontWeight) -> Self {
        self.font_weight = Some(weight);
        self
    }

    pub fn with_italic(mut self) -> Self {
        self.font_style = Some(FontStyle::Italic);
        self
    }

    pub fn with_font_family(mut self, family: impl Into<SharedString>) -> Self {
        self.font_family = Some(family.into());
        self
    }

    pub fn with_font_size(mut self, size: Pixels) -> Self {
        self.font_size = Some(size);
        self
    }

    pub fn with_underline(mut self, underline: UnderlineStyle) -> Self {
        self.underline = Some(underline);
        self
    }

    pub fn with_strikethrough(mut self, strikethrough: StrikethroughStyle) -> Self {
        self.strikethrough = Some(strikethrough);
        self
    }
}

/// Whole-line / block styling applied via [`Decoration::Line`] at the start of a line.
#[derive(Clone, Debug)]
pub struct LineStyle {
    pub font_size: Option<Pixels>,
    pub line_height: Option<Pixels>,
    pub font_weight: Option<FontWeight>,
    pub font_style: Option<FontStyle>,
    pub font_family: Option<SharedString>,
    pub color: Option<Hsla>,
    pub background_color: Option<Hsla>,
    pub padding_top: Pixels,
    pub padding_bottom: Pixels,
    pub border_left: Option<(Pixels, Hsla)>,
}

impl Default for LineStyle {
    fn default() -> Self {
        Self {
            font_size: None,
            line_height: None,
            font_weight: None,
            font_style: None,
            font_family: None,
            color: None,
            background_color: None,
            padding_top: px(0.0),
            padding_bottom: px(0.0),
            border_left: None,
        }
    }
}

impl LineStyle {
    /// Merges `other` on top of `self` (non-`None` fields in `other` override `self`).
    pub fn merge(&mut self, other: &LineStyle) {
        if other.font_size.is_some() {
            self.font_size = other.font_size;
        }
        if other.line_height.is_some() {
            self.line_height = other.line_height;
        }
        if other.font_weight.is_some() {
            self.font_weight = other.font_weight;
        }
        if other.font_style.is_some() {
            self.font_style = other.font_style;
        }
        if other.font_family.is_some() {
            self.font_family = other.font_family.clone();
        }
        if other.color.is_some() {
            self.color = other.color;
        }
        if other.background_color.is_some() {
            self.background_color = other.background_color;
        }
        if other.padding_top > px(0.0) {
            self.padding_top = other.padding_top;
        }
        if other.padding_bottom > px(0.0) {
            self.padding_bottom = other.padding_bottom;
        }
        if other.border_left.is_some() {
            self.border_left = other.border_left;
        }
    }
}

/// Interactive GPUI widget produced by a plugin for [`Decoration::Widget`] or [`Decoration::Replace`].
pub trait Widget: Send + Sync + 'static {
    /// Equality key so `EditorView` can recognize unchanged widgets across frames.
    fn eq_key(&self) -> u64;

    /// Optional estimated height hint for block widgets before first measurement.
    fn estimated_height(&self) -> Option<Pixels> {
        None
    }

    /// Builds a GPUI [`AnyElement`] (may wrap a stateful `Entity<MyWidgetView>`).
    fn to_element(
        &self,
        state: &EditorState,
        view: &Entity<EditorView>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement;
}

/// Visual decoration emitted by plugins into [`DecorationsFacet`].
#[derive(Clone)]
pub enum Decoration {
    /// Inline style override applied across a character range.
    Mark(MarkStyle),
    /// Per-line styling (e.g., heading font size, padding, background, blockquote border).
    Line(LineStyle),
    /// Inserts an interactive GPUI element at a position without consuming text.
    Widget {
        widget: Arc<dyn Widget>,
        side: i32,
        block: bool,
    },
    /// Hides a range of text, optionally displaying a widget in its place.
    Replace {
        widget: Option<Arc<dyn Widget>>,
        inclusive: bool,
        block: bool,
    },
}

impl Decoration {
    /// Creates an inline replacement decoration (hides text when `widget` is `None`,
    /// or displays an inline GPUI `Widget` in its place).
    pub fn replace(widget: Option<Arc<dyn Widget>>) -> Self {
        Self::Replace {
            widget,
            inclusive: false,
            block: false,
        }
    }

    /// Creates a block replacement decoration replacing one or more whole lines
    /// with an interactive GPUI block widget (or folding them when `None`).
    pub fn replace_block(widget: Option<Arc<dyn Widget>>) -> Self {
        Self::Replace {
            widget,
            inclusive: true,
            block: true,
        }
    }

    /// Creates an inline GPUI widget decoration at a point without consuming text.
    pub fn widget(widget: Arc<dyn Widget>, side: i32) -> Self {
        Self::Widget {
            widget,
            side,
            block: false,
        }
    }

    /// Creates a full-width GPUI block widget (`side < 0` above line, `side >= 0` below line).
    pub fn block_widget(widget: Arc<dyn Widget>, side: i32) -> Self {
        Self::Widget {
            widget,
            side,
            block: true,
        }
    }
}

/// Facet collecting [`RangeSet<Decoration>`] layers from all plugins and state fields.
pub struct DecorationsFacet;

impl Facet for DecorationsFacet {
    type Input = RangeSet<Decoration>;
    type Output = Vec<RangeSet<Decoration>>;

    fn combine(inputs: &[&RangeSet<Decoration>]) -> Vec<RangeSet<Decoration>> {
        inputs.iter().map(|s| (*s).clone()).collect()
    }
}

/// Contributes a static [`RangeSet<Decoration>`] extension.
pub fn decorations(set: RangeSet<Decoration>) -> Extension {
    facet_of::<DecorationsFacet>(set)
}
