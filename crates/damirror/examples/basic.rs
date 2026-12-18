//! Runnable GPUI `0.3.0` window showcasing `damirror`'s Phase 3 plugin architecture:
//! - `default_keymap()`, `history()` (`Mod-z` / `Mod-Shift-z` Undo/Redo with typing coalescing),
//!   and `highlight_active_line()` (`ViewPlugin`)
//! - Three independent runtime `Compartment`s:
//!   1. Dark/Light color palette (`ThemeOverride::colors_from`)
//!   2. Proportional / monospace typography (`ThemeOverride::new().font_family(...)`)
//!   3. Line Numbers gutter (`line_numbers()` via `GutterFacet`)
//! - External `typst_demo_plugin()` (`StateField` -> `DecorationsFacet`) + custom `Mod-b`
//!   bold shortcut (`KeymapFacet`)

use damirror::{
    ChangeSpec, Compartment, Decoration, DecorationsFacet, Editor, EditorEvent, EditorSelection,
    EditorState, EditorTheme, EditorView, Extension, HistoryField, IntoExtension, KeyBinding,
    LineStyle, MarkStyle, Precedence, RangeEntry, RangeSet, SelectionRange, StateField,
    StateFieldExt, ThemeOverride, Transaction, TransactionSpec, UserEvent, default_keymap,
    highlight_active_line, history, keymap, line_numbers, line_wrapping, theme_override,
};
use gpui::{
    App, AppContext, Bounds, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Render, Styled, Window, WindowBounds, WindowOptions, div, px, rgb,
    rgba, size,
};

// ---------------------------------------------------------------------------
// Example external plugin #1: Typst/Markdown live styling (`StateField` -> `DecorationsFacet`)
// ---------------------------------------------------------------------------

struct TypstDemoHighlight;

impl StateField for TypstDemoHighlight {
    type Value = RangeSet<Decoration>;

    fn create(&self, state: &EditorState) -> RangeSet<Decoration> {
        compute_decorations(state.doc())
    }

    fn update(&self, value: RangeSet<Decoration>, tr: &Transaction) -> RangeSet<Decoration> {
        if tr.doc_changed() {
            compute_decorations(tr.new_doc())
        } else {
            value
        }
    }
}

fn compute_decorations(doc: &damirror::Text) -> RangeSet<Decoration> {
    let mut entries = Vec::new();

    for line_idx in 0..doc.len_lines() {
        let info = doc.line_info(line_idx);
        let text = doc.line_text(line_idx);

        if text.starts_with("= ") {
            entries.push(RangeEntry::point(
                info.from,
                0,
                Decoration::Line(LineStyle {
                    font_size: Some(px(26.0)),
                    line_height: Some(px(36.0)),
                    font_weight: Some(FontWeight::BOLD),
                    color: Some(rgb(0x89b4fa).into()),
                    padding_top: px(10.0),
                    padding_bottom: px(4.0),
                    ..Default::default()
                }),
            ));
        } else if text.starts_with("== ") {
            entries.push(RangeEntry::point(
                info.from,
                0,
                Decoration::Line(LineStyle {
                    font_size: Some(px(20.0)),
                    line_height: Some(px(29.0)),
                    font_weight: Some(FontWeight::SEMIBOLD),
                    color: Some(rgb(0xa6e3a1).into()),
                    padding_top: px(8.0),
                    padding_bottom: px(2.0),
                    ..Default::default()
                }),
            ));
        } else if text.starts_with("> ") {
            entries.push(RangeEntry::point(
                info.from,
                0,
                Decoration::Line(LineStyle {
                    color: Some(rgb(0xa6adc8).into()),
                    border_left: Some((px(3.0), rgb(0xcba6f7).into())),
                    padding_top: px(2.0),
                    padding_bottom: px(2.0),
                    ..Default::default()
                }),
            ));
        }

        // Inline `code` spans (Menlo monospace inside proportional text) & *bold* spans
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'`'
                && let Some(rel_end) = text[i + 1..].find('`')
            {
                let start = info.from + i;
                let end = info.from + i + 1 + rel_end + 1;
                entries.push(RangeEntry::new(
                    start,
                    end,
                    Decoration::Mark(
                        MarkStyle::color(rgb(0xf9e2af).into())
                            .with_background(rgba(0x45475a88).into())
                            .with_font_family("Menlo"),
                    ),
                ));
                i += 1 + rel_end + 1;
                continue;
            }
            if bytes[i] == b'*'
                && let Some(rel_end) = text[i + 1..].find('*')
                && rel_end > 0
            {
                let start = info.from + i;
                let end = info.from + i + 1 + rel_end + 1;
                entries.push(RangeEntry::new(
                    start,
                    end,
                    Decoration::Mark(MarkStyle::default().with_weight(FontWeight::BOLD)),
                ));
                i += 1 + rel_end + 1;
                continue;
            }
            i += 1;
        }
    }

    RangeSet::of(entries)
}

fn typst_demo_plugin() -> Extension {
    // Combines our syntax highlighter StateField + a custom `Mod-b` bold-wrap keybinding!
    (
        StateFieldExt::new(TypstDemoHighlight)
            .provide::<DecorationsFacet>(|decs| decs.clone()),
        keymap([KeyBinding::new("Mod-b", |view, _, cx| {
            let state = view.state();
            let mut changes = Vec::new();
            let mut new_ranges = Vec::new();
            let mut delta: isize = 0;
            for r in state.selection().ranges() {
                let from = r.from();
                let to = r.to();
                let inner = state.doc().slice_str(from..to).into_owned();
                let wrapped = format!("*{inner}*");
                changes.push(ChangeSpec::replace(from..to, wrapped));
                let new_start = (from as isize + delta + 1) as usize;
                let new_end = new_start + inner.len();
                new_ranges.push(SelectionRange::range(new_start, new_end));
                delta += 2;
            }
            let spec = TransactionSpec::new()
                .changes(changes)
                .selection(EditorSelection::create(
                    new_ranges,
                    state.selection().main_index(),
                ))
                .user_event(UserEvent::input_type())
                .scroll_into_view(true);
            let _ = view.dispatch(spec, cx);
            true
        })]),
    )
        .into_extension()
}

// ---------------------------------------------------------------------------
// Host GPUI Application Window
// ---------------------------------------------------------------------------

const INITIAL_DOC: &str = "\
= Welcome to damirror

An extensible, CodeMirror 6-inspired editor component built for `GPUI 0.3`.

== Phase 3 Plugin Architecture Live
- Press *Cmd/Ctrl+Z* and *Cmd/Ctrl+Shift+Z* for coalescing Undo/Redo (`history()` plugin).
- Select any word and press *Cmd/Ctrl+B* to wrap it in *bold* (custom `KeymapFacet` binding!).
- Toggle *Line Numbers*, *Font*, and *Dark/Light* independently in the top bar—each lives \
in its own `Compartment` and layers via `ThemeOverride` & `GutterFacet`.

> This quote line, the headings above, the active-line highlight (`ViewPlugin`), and \
inline `code` spans are ALL external plugins — `EditorView` itself has zero hardcoded \
keybindings, active-line code, or syntax rules!

== Try Scrolling + Enter
Keep pressing Enter at the bottom of the file: `HeightMap::apply_changes` preserves every \
measured heading & wrapped-paragraph height above you so scrolling tracks smoothly.
";

const FONTS: &[&str] = &["Times New Roman", "Arial", "Georgia", "Menlo"];

pub(crate) struct DemoApp {
    pub(crate) editor: Entity<EditorView>,
    palette_slot: Compartment,
    font_slot: Compartment,
    gutter_slot: Compartment,
    is_dark: bool,
    font_index: usize,
    show_line_numbers: bool,
    status_text: String,
}

impl DemoApp {
    fn palette_ext(is_dark: bool) -> Extension {
        let base = if is_dark {
            EditorTheme::dark()
        } else {
            EditorTheme::light()
        };
        theme_override(ThemeOverride::colors_from(&base))
    }

    fn font_ext(font_index: usize) -> Extension {
        let name = FONTS[font_index];
        let mut patch = ThemeOverride::new().font_family(name);
        if name == "Menlo" {
            patch = patch.font_size(px(15.0)).line_height(px(23.0));
        } else {
            patch = patch.font_size(px(17.0)).line_height(px(26.0));
        }
        theme_override(patch).with_precedence(Precedence::High)
    }

    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let palette_slot = Compartment::new();
        let font_slot = Compartment::new();
        let gutter_slot = Compartment::new();
        let is_dark = true;
        let font_index = 0;
        let show_line_numbers = true;

        let state = EditorState::create(
            INITIAL_DOC,
            (
                default_keymap(),
                history(),
                highlight_active_line(),
                line_wrapping(true),
                palette_slot.of(Self::palette_ext(is_dark)),
                font_slot.of(Self::font_ext(font_index)),
                gutter_slot.of(line_numbers()),
                typst_demo_plugin(),
            ),
        );

        let status_text = format_status(&state);
        let editor = cx.new(|cx| EditorView::new(state, window, cx));
        let focus_handle = editor.read(cx).focus_handle().clone();
        window.focus(&focus_handle, cx);

        cx.subscribe(&editor, |this, _editor, event: &EditorEvent, cx| {
            if let EditorEvent::Update(update) = event {
                this.status_text = format_status(&update.state);
                cx.notify();
            }
        })
        .detach();

        Self {
            editor,
            palette_slot,
            font_slot,
            gutter_slot,
            is_dark,
            font_index,
            show_line_numbers,
            status_text,
        }
    }

    pub(crate) fn toggle_theme(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.is_dark = !self.is_dark;
        let eff = self.palette_slot.reconfigure(Self::palette_ext(self.is_dark));
        self.editor.update(cx, |view, cx| {
            let _ = view.dispatch(TransactionSpec::new().raw_effect(eff), cx);
        });
        cx.notify();
    }

    pub(crate) fn cycle_font(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.font_index = (self.font_index + 1) % FONTS.len();
        let eff = self.font_slot.reconfigure(Self::font_ext(self.font_index));
        self.editor.update(cx, |view, cx| {
            let _ = view.dispatch(TransactionSpec::new().raw_effect(eff), cx);
        });
        cx.notify();
    }

    pub(crate) fn toggle_line_numbers(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.show_line_numbers = !self.show_line_numbers;
        let ext = if self.show_line_numbers {
            line_numbers()
        } else {
            Extension::empty()
        };
        let eff = self.gutter_slot.reconfigure(ext);
        self.editor.update(cx, |view, cx| {
            let _ = view.dispatch(TransactionSpec::new().raw_effect(eff), cx);
        });
        cx.notify();
    }
}

fn format_status(state: &EditorState) -> String {
    let head = state.selection().main().head;
    let line = state.doc().line_info_at(head);
    let col = state.doc().slice_str(line.from..head).chars().count() + 1;
    let hist = state.try_field::<HistoryField>();
    let (undos, redos) = hist
        .map(|h| (h.undo_depth(), h.redo_depth()))
        .unwrap_or((0, 0));
    format!(
        "Ln {}, Col {}  |  {} lines  |  Undo: {} / Redo: {}",
        line.index + 1,
        col,
        state.doc().len_lines(),
        undos,
        redos,
    )
}

impl Render for DemoApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (bar_bg, bar_fg, border) = if self.is_dark {
            (rgb(0x181825), rgb(0xbac2de), rgb(0x313244))
        } else {
            (rgb(0xf0f0f3), rgb(0x24292f), rgb(0xd0d7de))
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(bar_bg)
            .text_color(bar_fg)
            // Top bar
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(border)
                    .child("damirror — Phase 3 Plugin Architecture Demo")
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(border)
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.toggle_line_numbers(window, cx)
                                        }),
                                    )
                                    .child(if self.show_line_numbers {
                                        "Gutter: On"
                                    } else {
                                        "Gutter: Off"
                                    }),
                            )
                            .child(
                                div()
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(border)
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.cycle_font(window, cx)
                                        }),
                                    )
                                    .child(format!("Font: {}", FONTS[self.font_index])),
                            )
                            .child(
                                div()
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(border)
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.toggle_theme(window, cx)
                                        }),
                                    )
                                    .child(if self.is_dark {
                                        "Light"
                                    } else {
                                        "Dark"
                                    }),
                            ),
                    ),
            )
            // Main editor area
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(Editor::new(&self.editor).size_full()),
            )
            // Status bar
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .py_1()
                    .text_sm()
                    .border_t_1()
                    .border_color(border)
                    .child(self.status_text.clone())
                    .child("UTF-8  |  Mod+Z Undo  |  Mod+B Bold"),
            )
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(960.0), px(640.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| DemoApp::new(window, cx)),
        )
        .detach();
        cx.activate(true);
    });
}
