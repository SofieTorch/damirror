//! Runnable GPUI `0.3.0` window showcasing `damirror`'s plugin architecture:
//! - `default_keymap()`, `history()` (`Mod-z` / `Mod-Shift-z` Undo/Redo with typing coalescing),
//!   and `highlight_active_line()` (`ViewPlugin`)
//! - Three independent runtime `Compartment`s:
//!   1. Dark/Light color palette (`ThemeOverride::colors_from`)
//!   2. Proportional / monospace typography (`ThemeOverride::new().font_family(...)`)
//!   3. Line Numbers gutter (`line_numbers()` via `GutterFacet`)
//! - External `typst_demo_plugin()` (`StateField` -> `DecorationsFacet`) + custom `Mod-b`
//!   bold shortcut (`KeymapFacet`)
//!
//! Native window chrome and button styling live separately in `examples/ui/mod.rs`.

#[path = "ui/mod.rs"]
mod ui;

use damirror::{
    ChangeSpec, Compartment, Decoration, Editor, EditorEvent, EditorSelection, EditorState,
    EditorView, Extension, HistoryField, IntoExtension, KeyBinding, LineStyle, MarkStyle,
    Precedence, RangeEntry, RangeSet, SelectionRange, ThemeOverride, TransactionSpec, UserEvent,
    ViewPlugin, Viewport, default_keymap, highlight_active_line, history, keymap, line_numbers,
    line_wrapping, theme_override, view_plugin,
};
use gpui::{
    App, AppContext, Context, Entity, FontWeight, IntoElement, ParentElement, Render, Styled,
    Window, div, px, rgb, rgba,
};

// ---------------------------------------------------------------------------
// Example external plugin: Typst/Markdown live styling (viewport-sliced `ViewPlugin`)
// ---------------------------------------------------------------------------

struct TypstDemoHighlightPlugin;

const MAX_DEMO_LINE_BYTES: usize = 8_192;

impl ViewPlugin for TypstDemoHighlightPlugin {
    fn decorations(
        &self,
        state: &EditorState,
        viewport: Viewport,
        _is_focused: bool,
    ) -> Option<RangeSet<Decoration>> {
        let doc = state.doc();
        let line_count = doc.len_lines();
        let (start_line, end_line) = if viewport.last_line_excl > viewport.first_line {
            (
                viewport.first_line.min(line_count),
                viewport.last_line_excl.min(line_count),
            )
        } else {
            (0, line_count.min(200))
        };
        if start_line >= end_line {
            return None;
        }
        Some(compute_decorations_in_lines(doc, start_line..end_line))
    }
}

fn compute_decorations_in_lines(
    doc: &damirror::Text,
    lines: std::ops::Range<usize>,
) -> RangeSet<Decoration> {
    let mut entries = Vec::new();

    for line_idx in lines {
        let info = doc.line_info(line_idx);
        let capped_to = if info.to - info.from <= MAX_DEMO_LINE_BYTES {
            info.to
        } else {
            doc.floor_char_boundary(info.from + MAX_DEMO_LINE_BYTES)
        };
        let text = doc.slice_str(info.from..capped_to);

        if text.starts_with("= ") {
            entries.push(RangeEntry::point(
                info.from,
                0,
                Decoration::Line(LineStyle {
                    font_size: Some(px(26.0)),
                    line_height: Some(px(36.0)),
                    font_weight: Some(FontWeight::BOLD),
                    color: Some(rgb(0x0a84ff).into()),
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
                    color: Some(rgb(0x2da44e).into()),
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
                    color: Some(rgb(0x8e8e98).into()),
                    border_left: Some((px(3.0), rgb(0x9b6dff).into())),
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
                        MarkStyle::color(rgb(0xd97706).into())
                            .with_background(rgba(0x8e8e9822).into())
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
    // Combines our viewport-sliced syntax highlighter ViewPlugin + a custom `Mod-b` bold-wrap keybinding.
    (
        view_plugin(|_, _| TypstDemoHighlightPlugin),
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

== Plugin Architecture Live
- Press *Cmd/Ctrl+Z* and *Cmd/Ctrl+Shift+Z* for coalescing Undo/Redo (`history()` plugin).
- Select any word and press *Cmd/Ctrl+B* to wrap it in *bold* (custom `KeymapFacet` binding!).
- Toggle *Line Numbers*, *Font*, and *Dark/Light* independently in the titlebar — each lives \
in its own `Compartment` and layers via `ThemeOverride` & `GutterFacet`.

> This quote line, the headings above, the active-line highlight (`ViewPlugin`), and \
inline `code` spans are ALL external plugins — `EditorView` itself has zero hardcoded \
keybindings, active-line code, or syntax rules!

== Try Scrolling + Enter
Keep pressing Enter at the bottom of the file: `HeightMap::apply_changes` preserves every \
measured heading & wrapped-paragraph height above you so scrolling tracks smoothly.
";

const FONTS: &[&str] = &["Georgia", ".SystemUIFont", "Times New Roman", "Menlo"];

fn font_display_name(family: &str) -> &str {
    match family {
        ".SystemUIFont" => "System UI",
        other => other,
    }
}

pub(crate) struct DemoApp {
    pub(crate) editor: Entity<EditorView>,
    palette_slot: Compartment,
    font_slot: Compartment,
    gutter_slot: Compartment,
    is_dark: bool,
    font_index: usize,
    show_line_numbers: bool,
    status_items: Vec<String>,
}

impl DemoApp {
    fn palette_ext(is_dark: bool) -> Extension {
        let base = ui::native_editor_theme(is_dark);
        theme_override(ThemeOverride::colors_from(&base))
    }

    fn font_ext(font_index: usize) -> Extension {
        let name = FONTS[font_index];
        let mut patch = ThemeOverride::new().font_family(name);
        if name == "Menlo" {
            patch = patch.font_size(px(14.5)).line_height(px(23.0));
        } else {
            patch = patch.font_size(px(16.5)).line_height(px(26.0));
        }
        theme_override(patch).with_precedence(Precedence::High)
    }

    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let palette_slot = Compartment::new();
        let font_slot = Compartment::new();
        let gutter_slot = Compartment::new();
        let is_dark = ui::is_system_dark(window);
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

        let status_items = format_status_items(&state);
        let editor = cx.new(|cx| EditorView::new(state, window, cx));
        let focus_handle = editor.read(cx).focus_handle().clone();
        window.focus(&focus_handle, cx);

        cx.subscribe(&editor, |this, _editor, event: &EditorEvent, cx| {
            if let EditorEvent::Update(update) = event {
                this.status_items = format_status_items(&update.state);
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
            status_items,
        }
    }

    pub(crate) fn toggle_theme(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.is_dark = !self.is_dark;
        let eff = self
            .palette_slot
            .reconfigure(Self::palette_ext(self.is_dark));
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

fn format_status_items(state: &EditorState) -> Vec<String> {
    let head = state.selection().main().head;
    let line = state.doc().line_info_at(head);
    let col = state.doc().slice_str(line.from..head).chars().count() + 1;
    let (undos, redos) = state
        .try_field::<HistoryField>()
        .map(|h| (h.undo_depth(), h.redo_depth()))
        .unwrap_or((0, 0));
    vec![
        format!("Ln {}, Col {}", line.index + 1, col),
        format!("{} lines", state.doc().len_lines()),
        format!("History {undos}/{redos}"),
    ]
}

impl Render for DemoApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = ui::NativePalette::for_mode(self.is_dark);

        let titlebar = ui::unified_titlebar(
            p,
            ui::window_title(p, "damirror", Some("Compartments & Plugins")),
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(ui::toolbar_toggle(
                    "toggle-gutter",
                    p,
                    "Line Numbers",
                    self.show_line_numbers,
                    cx.listener(|this, _, w, cx| this.toggle_line_numbers(w, cx)),
                ))
                .child(ui::toolbar_button(
                    "cycle-font",
                    p,
                    format!("Font: {}", font_display_name(FONTS[self.font_index])),
                    cx.listener(|this, _, w, cx| this.cycle_font(w, cx)),
                ))
                .child(ui::toolbar_divider(p))
                .child(ui::toolbar_button(
                    "toggle-theme",
                    p,
                    if self.is_dark { "Light" } else { "Dark" },
                    cx.listener(|this, _, w, cx| this.toggle_theme(w, cx)),
                )),
        );

        let status = ui::status_bar(
            p,
            self.status_items.clone(),
            [
                "UTF-8",
                ui::shortcut("⌘Z Undo", "Ctrl+Z Undo"),
                ui::shortcut("⌘B Bold", "Ctrl+B Bold"),
            ],
        );

        ui::window_shell(
            p,
            titlebar,
            Editor::new(&self.editor).size_full(),
            Some(status),
        )
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        let options = ui::window_options("damirror — Basic Demo", 960.0, 640.0, cx);
        cx.open_window(options, |window, cx| cx.new(|cx| DemoApp::new(window, cx)))
            .detach();
        cx.activate(true);
    });
}
