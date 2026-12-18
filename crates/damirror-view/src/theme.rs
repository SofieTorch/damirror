//! Layered editor themes (`EditorTheme`, `ThemeOverride`, `ThemeFacet`) and view configuration facets.
//!
//! Multiple extensions can contribute partial [`ThemeOverride`]s at different
//! [`Precedence`](damirror_state::Precedence) levels; [`ThemeFacet`] merges them
//! field-by-field so e.g. one compartment can swap dark/light colors while another
//! overrides only `font_family` and `font_size`.

use damirror_state::{Extension, Facet, facet_of};
use gpui::{Hsla, Pixels, SharedString, px, rgb, rgba};

/// Resolved visual styling values for an [`EditorView`](crate::view::EditorView).
#[derive(Clone, Debug, PartialEq)]
pub struct EditorTheme {
    pub background: Hsla,
    pub foreground: Hsla,
    pub selection: Hsla,
    pub caret: Hsla,
    /// Color used by the opt-in `highlight_active_line()` extension.
    pub active_line: Hsla,
    pub marked_text_underline: Hsla,
    pub gutter_background: Hsla,
    pub gutter_foreground: Hsla,
    pub gutter_active_foreground: Hsla,
    pub gutter_border: Hsla,
    pub font_family: SharedString,
    pub font_size: Pixels,
    pub line_height: Pixels,
    pub padding_x: Pixels,
    pub padding_y: Pixels,
    pub caret_width: Pixels,
}

impl Default for EditorTheme {
    fn default() -> Self {
        Self::light()
    }
}

impl EditorTheme {
    /// Clean dark theme (Catppuccin Mocha–inspired).
    pub fn dark() -> Self {
        Self {
            background: rgb(0x1e1e2e).into(),
            foreground: rgb(0xcdd6f4).into(),
            selection: rgba(0x89b4fa44).into(),
            caret: rgb(0xf5e0dc).into(),
            active_line: rgba(0x31324466).into(),
            marked_text_underline: rgb(0xf9e2af).into(),
            gutter_background: rgb(0x181825).into(),
            gutter_foreground: rgb(0x6c7086).into(),
            gutter_active_foreground: rgb(0xcdd6f4).into(),
            gutter_border: rgb(0x313244).into(),
            font_family: SharedString::from("Menlo"),
            font_size: px(15.0),
            line_height: px(23.0),
            padding_x: px(16.0),
            padding_y: px(12.0),
            caret_width: px(2.0),
        }
    }

    /// Clean minimal light theme (default bare CodeMirror-style base).
    pub fn light() -> Self {
        Self {
            background: rgb(0xfafafa).into(),
            foreground: rgb(0x24292f).into(),
            selection: rgba(0x0969da33).into(),
            caret: rgb(0x0969da).into(),
            active_line: rgba(0x0000000b).into(),
            marked_text_underline: rgb(0xd29922).into(),
            gutter_background: rgb(0xf3f4f6).into(),
            gutter_foreground: rgb(0x8c959f).into(),
            gutter_active_foreground: rgb(0x24292f).into(),
            gutter_border: rgb(0xd0d7de).into(),
            font_family: SharedString::from("Menlo"),
            font_size: px(15.0),
            line_height: px(23.0),
            padding_x: px(16.0),
            padding_y: px(12.0),
            caret_width: px(2.0),
        }
    }

    /// Applies every `Some(...)` field in `patch` onto `self`.
    pub fn apply_override(&mut self, patch: &ThemeOverride) {
        if let Some(v) = patch.background {
            self.background = v;
        }
        if let Some(v) = patch.foreground {
            self.foreground = v;
        }
        if let Some(v) = patch.selection {
            self.selection = v;
        }
        if let Some(v) = patch.caret {
            self.caret = v;
        }
        if let Some(v) = patch.active_line {
            self.active_line = v;
        }
        if let Some(v) = patch.marked_text_underline {
            self.marked_text_underline = v;
        }
        if let Some(v) = patch.gutter_background {
            self.gutter_background = v;
        }
        if let Some(v) = patch.gutter_foreground {
            self.gutter_foreground = v;
        }
        if let Some(v) = patch.gutter_active_foreground {
            self.gutter_active_foreground = v;
        }
        if let Some(v) = patch.gutter_border {
            self.gutter_border = v;
        }
        if let Some(v) = &patch.font_family {
            self.font_family = v.clone();
        }
        if let Some(v) = patch.font_size {
            self.font_size = v;
        }
        if let Some(v) = patch.line_height {
            self.line_height = v;
        }
        if let Some(v) = patch.padding_x {
            self.padding_x = v;
        }
        if let Some(v) = patch.padding_y {
            self.padding_y = v;
        }
        if let Some(v) = patch.caret_width {
            self.caret_width = v;
        }
    }
}

/// Partial theme override contributed to [`ThemeFacet`].
///
/// Only `Some(...)` fields are overridden, allowing independent extensions (e.g.
/// color palette vs. typography vs. spacing) to compose cleanly.
#[derive(Clone, Debug, Default)]
pub struct ThemeOverride {
    pub background: Option<Hsla>,
    pub foreground: Option<Hsla>,
    pub selection: Option<Hsla>,
    pub caret: Option<Hsla>,
    pub active_line: Option<Hsla>,
    pub marked_text_underline: Option<Hsla>,
    pub gutter_background: Option<Hsla>,
    pub gutter_foreground: Option<Hsla>,
    pub gutter_active_foreground: Option<Hsla>,
    pub gutter_border: Option<Hsla>,
    pub font_family: Option<SharedString>,
    pub font_size: Option<Pixels>,
    pub line_height: Option<Pixels>,
    pub padding_x: Option<Pixels>,
    pub padding_y: Option<Pixels>,
    pub caret_width: Option<Pixels>,
}

impl ThemeOverride {
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a color-only palette override from `theme` without clobbering typography or padding.
    pub fn colors_from(theme: &EditorTheme) -> Self {
        Self {
            background: Some(theme.background),
            foreground: Some(theme.foreground),
            selection: Some(theme.selection),
            caret: Some(theme.caret),
            active_line: Some(theme.active_line),
            marked_text_underline: Some(theme.marked_text_underline),
            gutter_background: Some(theme.gutter_background),
            gutter_foreground: Some(theme.gutter_foreground),
            gutter_active_foreground: Some(theme.gutter_active_foreground),
            gutter_border: Some(theme.gutter_border),
            ..Default::default()
        }
    }

    pub fn background(mut self, color: Hsla) -> Self {
        self.background = Some(color);
        self
    }

    pub fn foreground(mut self, color: Hsla) -> Self {
        self.foreground = Some(color);
        self
    }

    pub fn selection(mut self, color: Hsla) -> Self {
        self.selection = Some(color);
        self
    }

    pub fn caret(mut self, color: Hsla) -> Self {
        self.caret = Some(color);
        self
    }

    pub fn active_line(mut self, color: Hsla) -> Self {
        self.active_line = Some(color);
        self
    }

    pub fn font_family(mut self, family: impl Into<SharedString>) -> Self {
        self.font_family = Some(family.into());
        self
    }

    pub fn font_size(mut self, size: Pixels) -> Self {
        self.font_size = Some(size);
        self
    }

    pub fn line_height(mut self, height: Pixels) -> Self {
        self.line_height = Some(height);
        self
    }

    pub fn padding(mut self, x: Pixels, y: Pixels) -> Self {
        self.padding_x = Some(x);
        self.padding_y = Some(y);
        self
    }

    pub fn caret_width(mut self, width: Pixels) -> Self {
        self.caret_width = Some(width);
        self
    }
}

impl From<EditorTheme> for ThemeOverride {
    fn from(t: EditorTheme) -> Self {
        Self {
            background: Some(t.background),
            foreground: Some(t.foreground),
            selection: Some(t.selection),
            caret: Some(t.caret),
            active_line: Some(t.active_line),
            marked_text_underline: Some(t.marked_text_underline),
            gutter_background: Some(t.gutter_background),
            gutter_foreground: Some(t.gutter_foreground),
            gutter_active_foreground: Some(t.gutter_active_foreground),
            gutter_border: Some(t.gutter_border),
            font_family: Some(t.font_family),
            font_size: Some(t.font_size),
            line_height: Some(t.line_height),
            padding_x: Some(t.padding_x),
            padding_y: Some(t.padding_y),
            caret_width: Some(t.caret_width),
        }
    }
}

/// Facet merging all [`ThemeOverride`] contributions in precedence order onto
/// [`EditorTheme::default()`] (higher-precedence overrides win field-by-field).
pub struct ThemeFacet;

impl Facet for ThemeFacet {
    type Input = ThemeOverride;
    type Output = EditorTheme;

    fn combine(inputs: &[&ThemeOverride]) -> EditorTheme {
        let mut resolved = EditorTheme::default();
        // `inputs` is ordered highest-precedence first; apply lowest-to-highest so higher wins.
        for patch in inputs.iter().rev() {
            resolved.apply_override(patch);
        }
        resolved
    }
}

/// Extension setting a full [`EditorTheme`] (converted into a [`ThemeOverride`]).
pub fn theme(editor_theme: EditorTheme) -> Extension {
    facet_of::<ThemeFacet>(ThemeOverride::from(editor_theme))
}

/// Extension layering a partial [`ThemeOverride`] onto the active theme.
pub fn theme_override(patch: ThemeOverride) -> Extension {
    facet_of::<ThemeFacet>(patch)
}

/// Facet controlling whether long lines soft-wrap to the viewport width (default `true`).
pub struct LineWrapping;

impl Facet for LineWrapping {
    type Input = bool;
    type Output = bool;

    fn combine(inputs: &[&bool]) -> bool {
        inputs.first().copied().copied().unwrap_or(true)
    }
}

/// Extension enabling or disabling soft line wrapping.
pub fn line_wrapping(enabled: bool) -> Extension {
    facet_of::<LineWrapping>(enabled)
}

/// Facet providing muted placeholder text displayed when the document is empty
/// (mirroring CodeMirror 6's `placeholder`).
pub struct PlaceholderFacet;

impl Facet for PlaceholderFacet {
    type Input = SharedString;
    type Output = Option<SharedString>;

    fn combine(inputs: &[&SharedString]) -> Option<SharedString> {
        inputs.iter().find(|s| !s.is_empty()).map(|s| (*s).clone())
    }
}

/// Displays muted placeholder hint text whenever the document is empty.
pub fn placeholder(text: impl Into<SharedString>) -> Extension {
    facet_of::<PlaceholderFacet>(text.into())
}

/// Facet allowing the editor to scroll past the final line by nearly one viewport height
/// (mirroring CodeMirror 6's `scrollPastEnd`).
pub struct ScrollPastEndFacet;

impl Facet for ScrollPastEndFacet {
    type Input = bool;
    type Output = bool;

    fn combine(inputs: &[&bool]) -> bool {
        inputs.first().copied().copied().unwrap_or(false)
    }
}

/// Allows scrolling past the last line so the bottom of the document can sit near the top.
pub fn scroll_past_end() -> Extension {
    facet_of::<ScrollPastEndFacet>(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use damirror_state::{EditorState, Precedence};

    #[test]
    fn theme_overrides_compose_by_precedence() {
        let state = EditorState::create(
            "",
            (
                theme(EditorTheme::dark()),
                theme_override(
                    ThemeOverride::new()
                        .font_family("Times New Roman")
                        .font_size(px(18.0)),
                )
                .with_precedence(Precedence::High),
            ),
        );
        let resolved = state.facet::<ThemeFacet>();
        // Dark palette preserved, typography overridden!
        assert_eq!(resolved.background, EditorTheme::dark().background);
        assert_eq!(resolved.font_family, SharedString::from("Times New Roman"));
        assert_eq!(resolved.font_size, px(18.0));
    }
}
