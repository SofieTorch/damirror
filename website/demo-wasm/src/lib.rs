//! Live GPUI 0.3 WebAssembly demo for the `damirror` documentation homepage.
//!
//! Runs the full Obsidian-like Typst + Flashcards Studio showcase inside the browser
//! on WebGPU (with automatic WebGL2 fallback via `gpui_platform`).

use std::borrow::Cow;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

use damirror::{
    Compartment, CompletionKind, CompletionOption, CompletionResult, Decoration, Editor,
    EditorEvent, EditorState, EditorTheme, EditorView, Extension, LineStyle, MarkStyle, Panel,
    PanelPosition, Precedence, RangeEntry, RangeSet, StateField, StateFieldExt, Text, ThemeFacet,
    ThemeOverride, Transaction, TransactionSpec, UserEvent, ViewPlugin, Viewport, Widget,
    autocomplete_ext, basic_setup, completion_source_fn, panel, search_ext, theme_override,
    view_plugin,
};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, Render, Styled, Window, WindowOptions, div, px, rgb, rgba,
};
use wasm_bindgen::prelude::*;

const PROSE_FONT: &str = "Lato";
const MONO_FONT: &str = "JetBrains Mono";

#[derive(Clone, Debug)]
struct ParsedFlashcard {
    id: u64,
    doc_range: Range<usize>,
    start_line: usize,
    end_line: usize,
    question: String,
    answer: String,
}

#[derive(Clone, Debug, Default)]
struct StudyDocState {
    flashcards: Vec<ParsedFlashcard>,
    flipped: HashSet<u64>,
    tasks_total: usize,
    tasks_done: usize,
}

struct ToggleFlashcardFlip(u64);
struct FlipAllFlashcards;

struct StudyDocField;

impl StateField for StudyDocField {
    type Value = StudyDocState;

    fn create(&self, state: &EditorState) -> StudyDocState {
        let (flashcards, tasks_total, tasks_done) = scan_study_elements(state.doc());
        StudyDocState {
            flashcards,
            flipped: HashSet::new(),
            tasks_total,
            tasks_done,
        }
    }

    fn update(&self, mut value: StudyDocState, tr: &Transaction) -> StudyDocState {
        if tr.doc_changed() {
            let (flashcards, tasks_total, tasks_done) = scan_study_elements(tr.new_doc());
            value.flashcards = flashcards;
            value.tasks_total = tasks_total;
            value.tasks_done = tasks_done;
        }
        for ToggleFlashcardFlip(id) in tr.effects_of::<ToggleFlashcardFlip>() {
            if !value.flipped.remove(id) {
                value.flipped.insert(*id);
            }
        }
        if tr.effects_of::<FlipAllFlashcards>().next().is_some() {
            if value.flipped.len() == value.flashcards.len() {
                value.flipped.clear();
            } else {
                for fc in &value.flashcards {
                    value.flipped.insert(fc.id);
                }
            }
        }
        value
    }
}

fn hash_str(s: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut hasher);
    hasher.finish()
}

fn scan_study_elements(doc: &Text) -> (Vec<ParsedFlashcard>, usize, usize) {
    let mut flashcards = Vec::new();
    let mut tasks_total = 0usize;
    let mut tasks_done = 0usize;

    let line_count = doc.len_lines();
    let mut i = 0;
    while i < line_count {
        let info = doc.line_info(i);
        let text = doc.line_text(i);
        let trimmed = text.trim();

        if trimmed.starts_with("- [ ] ") {
            tasks_total += 1;
        } else if trimmed.starts_with("- [x] ") || trimmed.starts_with("- [X] ") {
            tasks_total += 1;
            tasks_done += 1;
        }

        if trimmed.starts_with("#flashcard(") {
            let start_line = i;
            let start_byte = info.from;
            let mut end_line = i;
            let mut end_byte = info.to;
            let mut block_text = String::from(text.as_ref());

            if !trimmed.ends_with(')') {
                let mut j = i + 1;
                while j < line_count {
                    let j_info = doc.line_info(j);
                    let j_text = doc.line_text(j);
                    block_text.push('\n');
                    block_text.push_str(&j_text);
                    end_line = j;
                    end_byte = j_info.to;
                    if j_text.trim().ends_with(')') {
                        break;
                    }
                    j += 1;
                }
            }

            let question = extract_named_string(&block_text, "q:")
                .unwrap_or_else(|| "Untitled question".to_owned());
            let answer = extract_named_string(&block_text, "a:")
                .unwrap_or_else(|| "Add `a: \"...\"` to set an answer.".to_owned());
            let id = hash_str(&format!("{start_line}:{question}"));

            flashcards.push(ParsedFlashcard {
                id,
                doc_range: start_byte..end_byte,
                start_line,
                end_line,
                question,
                answer,
            });
            i = end_line + 1;
            continue;
        }
        i += 1;
    }

    (flashcards, tasks_total, tasks_done)
}

fn extract_named_string(src: &str, key: &str) -> Option<String> {
    let idx = src.find(key)?;
    let rest = &src[idx + key.len()..];
    let q_start = rest.find('"')?;
    let after_open = &rest[q_start + 1..];
    let q_end = after_open.find('"')?;
    Some(after_open[..q_end].to_owned())
}

struct CheckboxWidget {
    checked: bool,
    doc_range: Range<usize>,
    is_dark: bool,
}

impl Widget for CheckboxWidget {
    fn eq_key(&self) -> u64 {
        (self.doc_range.start as u64) << 2 | ((self.checked as u64) << 1) | (self.is_dark as u64)
    }

    fn to_element(
        &self,
        _state: &EditorState,
        view: &Entity<EditorView>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> AnyElement {
        let checked = self.checked;
        let range = self.doc_range.clone();
        let editor = view.clone();

        let (bg, border, fg, label) = if checked {
            if self.is_dark {
                (rgb(0xa6e3a1), rgb(0xa6e3a1), rgb(0x1e1e2e), "v")
            } else {
                (rgb(0x1a7f37), rgb(0x1a7f37), rgb(0xffffff), "v")
            }
        } else if self.is_dark {
            (rgb(0x313244), rgb(0x6c7086), rgb(0xcdd6f4), " ")
        } else {
            (rgb(0xffffff), rgb(0x8c959f), rgb(0x24292f), " ")
        };

        div()
            .flex()
            .items_center()
            .justify_center()
            .w(px(18.0))
            .h(px(18.0))
            .mr(px(6.0))
            .rounded(px(4.0))
            .bg(bg)
            .border_1()
            .border_color(border)
            .text_size(px(11.0))
            .font_weight(FontWeight::BOLD)
            .text_color(fg)
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, move |_, _window, cx| {
                cx.stop_propagation();
                let replacement = if checked { "- [ ]" } else { "- [x]" };
                let r = range.clone();
                editor.update(cx, |v, cx| {
                    let _ = v.dispatch(
                        TransactionSpec::new()
                            .replace(r, replacement)
                            .user_event(UserEvent::input_type()),
                        cx,
                    );
                });
            })
            .child(label)
            .into_any_element()
    }
}

struct FlashcardBlockWidget {
    card: ParsedFlashcard,
    flipped: bool,
    is_dark: bool,
}

impl Widget for FlashcardBlockWidget {
    fn eq_key(&self) -> u64 {
        self.card.id ^ ((self.flipped as u64) << 63)
    }

    fn estimated_height(&self) -> Option<Pixels> {
        Some(if self.flipped { px(138.0) } else { px(92.0) })
    }

    fn to_element(
        &self,
        _state: &EditorState,
        view: &Entity<EditorView>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> AnyElement {
        let card_id = self.card.id;
        let edit_pos = self.card.doc_range.start;
        let flipped = self.flipped;
        let editor_for_flip = view.clone();
        let editor_for_edit = view.clone();

        let (card_bg, card_border, q_color, a_bg, a_color, btn_bg, btn_fg) = if self.is_dark {
            (
                rgb(0x24273a),
                rgb(0x494d64),
                rgb(0xcad3f5),
                rgb(0x1e2030),
                rgb(0xa6da95),
                rgb(0x363a4f),
                rgb(0xcad3f5),
            )
        } else {
            (
                rgb(0xffffff),
                rgb(0xd0d7de),
                rgb(0x1f2328),
                rgb(0xf6f8fa),
                rgb(0x1a7f37),
                rgb(0xebf0f4),
                rgb(0x24292f),
            )
        };

        let mut card = div()
            .flex()
            .flex_col()
            .w_full()
            .my(px(6.0))
            .p(px(14.0))
            .gap(px(8.0))
            .rounded(px(10.0))
            .bg(card_bg)
            .border_1()
            .border_color(card_border)
            .font_family(PROSE_FONT)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(rgba(0xcba6f733))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(0xcba6f7))
                            .child("FLASHCARD"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .px(px(10.0))
                                    .py(px(3.0))
                                    .rounded(px(6.0))
                                    .bg(btn_bg)
                                    .text_size(px(12.0))
                                    .text_color(btn_fg)
                                    .cursor_pointer()
                                    .on_mouse_down(MouseButton::Left, move |_, _window, cx| {
                                        cx.stop_propagation();
                                        editor_for_flip.update(cx, |v, cx| {
                                            let _ = v.dispatch(
                                                TransactionSpec::new()
                                                    .effect(ToggleFlashcardFlip(card_id)),
                                                cx,
                                            );
                                        });
                                    })
                                    .child(if flipped { "Hide Answer" } else { "Flip Card" }),
                            )
                            .child(
                                div()
                                    .px(px(10.0))
                                    .py(px(3.0))
                                    .rounded(px(6.0))
                                    .border_1()
                                    .border_color(card_border)
                                    .text_size(px(12.0))
                                    .text_color(btn_fg)
                                    .cursor_pointer()
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        cx.stop_propagation();
                                        let fh = editor_for_edit.read(cx).focus_handle().clone();
                                        window.focus(&fh, cx);
                                        editor_for_edit.update(cx, |v, cx| {
                                            let _ = v.dispatch(
                                                TransactionSpec::new()
                                                    .cursor(edit_pos)
                                                    .scroll_into_view(true),
                                                cx,
                                            );
                                        });
                                    })
                                    .child("Edit Source"),
                            ),
                    ),
            )
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(q_color)
                    .child(self.card.question.clone()),
            );

        if flipped {
            card = card.child(
                div()
                    .p(px(10.0))
                    .rounded(px(6.0))
                    .bg(a_bg)
                    .border_l_2()
                    .border_color(rgb(0xa6e3a1))
                    .text_size(px(14.0))
                    .text_color(a_color)
                    .child(self.card.answer.clone()),
            );
        }

        card.into_any_element()
    }
}

struct TypstLivePreviewPlugin;

impl ViewPlugin for TypstLivePreviewPlugin {
    fn decorations(
        &self,
        state: &EditorState,
        _viewport: Viewport,
        _is_focused: bool,
    ) -> Option<RangeSet<Decoration>> {
        let doc = state.doc();
        let cursor = state.selection().main();
        let cursor_line = doc.line_of_byte(cursor.head);
        let is_dark = state.facet::<ThemeFacet>().background.l < 0.5;
        let study = state.try_field::<StudyDocField>();

        let mut entries: Vec<RangeEntry<Decoration>> = Vec::new();
        let mut replaced_lines = HashSet::new();

        if let Some(study) = study {
            for fc in &study.flashcards {
                let cursor_inside = cursor_line >= fc.start_line && cursor_line <= fc.end_line;
                if !cursor_inside {
                    for l in fc.start_line..=fc.end_line {
                        replaced_lines.insert(l);
                    }
                    let widget = Arc::new(FlashcardBlockWidget {
                        card: fc.clone(),
                        flipped: study.flipped.contains(&fc.id),
                        is_dark,
                    });
                    entries.push(RangeEntry::new(
                        fc.doc_range.start,
                        fc.doc_range.end,
                        Decoration::replace_block(Some(widget)),
                    ));
                } else {
                    for l in fc.start_line..=fc.end_line {
                        let li = doc.line_info(l);
                        entries.push(RangeEntry::point(
                            li.from,
                            10,
                            Decoration::Line(LineStyle {
                                font_family: Some(MONO_FONT.into()),
                                font_size: Some(px(13.5)),
                                line_height: Some(px(21.0)),
                                background_color: Some(rgba(0xcba6f718).into()),
                                border_left: Some((px(3.0), rgb(0xcba6f7).into())),
                                ..Default::default()
                            }),
                        ));
                    }
                }
            }
        }

        let mut in_rust_code = false;
        let line_count = doc.len_lines();

        for line_idx in 0..line_count {
            if replaced_lines.contains(&line_idx) {
                continue;
            }
            let info = doc.line_info(line_idx);
            let text = doc.line_text(line_idx);
            let trimmed = text.trim();

            if trimmed.starts_with("```") {
                let (fence_fg, code_bg) = if is_dark {
                    (rgb(0x6c7086).into(), rgba(0x11111b88).into())
                } else {
                    (rgb(0x6e7781).into(), rgba(0xeff1f5ff).into())
                };
                entries.push(RangeEntry::point(
                    info.from,
                    5,
                    Decoration::Line(LineStyle {
                        font_family: Some(MONO_FONT.into()),
                        font_size: Some(px(13.0)),
                        line_height: Some(px(20.0)),
                        color: Some(fence_fg),
                        background_color: Some(code_bg),
                        ..Default::default()
                    }),
                ));
                in_rust_code = !in_rust_code && trimmed.contains("rust");
                continue;
            }

            if in_rust_code {
                let code_bg = if is_dark {
                    rgba(0x11111b66).into()
                } else {
                    rgba(0xf6f8faff).into()
                };
                entries.push(RangeEntry::point(
                    info.from,
                    5,
                    Decoration::Line(LineStyle {
                        font_family: Some(MONO_FONT.into()),
                        font_size: Some(px(13.5)),
                        line_height: Some(px(21.0)),
                        background_color: Some(code_bg),
                        ..Default::default()
                    }),
                ));
                highlight_rust_line(info.from, &text, is_dark, &mut entries);
                continue;
            }

            let cursor_on_line = cursor_line == line_idx;

            if text.starts_with("= ") {
                let h1_color = if is_dark {
                    rgb(0x89b4fa).into()
                } else {
                    rgb(0x0969da).into()
                };
                entries.push(RangeEntry::point(
                    info.from,
                    0,
                    Decoration::Line(LineStyle {
                        font_size: Some(px(26.0)),
                        line_height: Some(px(36.0)),
                        font_weight: Some(FontWeight::BOLD),
                        color: Some(h1_color),
                        padding_top: px(8.0),
                        padding_bottom: px(4.0),
                        ..Default::default()
                    }),
                ));
                if !cursor_on_line {
                    entries.push(RangeEntry::new(
                        info.from,
                        info.from + 2,
                        Decoration::replace(None),
                    ));
                }
            } else if text.starts_with("== ") {
                let h2_color = if is_dark {
                    rgb(0xa6e3a1).into()
                } else {
                    rgb(0x1a7f37).into()
                };
                entries.push(RangeEntry::point(
                    info.from,
                    0,
                    Decoration::Line(LineStyle {
                        font_size: Some(px(19.0)),
                        line_height: Some(px(28.0)),
                        font_weight: Some(FontWeight::BOLD),
                        color: Some(h2_color),
                        padding_top: px(6.0),
                        padding_bottom: px(2.0),
                        ..Default::default()
                    }),
                ));
                if !cursor_on_line {
                    entries.push(RangeEntry::new(
                        info.from,
                        info.from + 3,
                        Decoration::replace(None),
                    ));
                }
            } else if text.starts_with("> ") {
                let quote_fg = if is_dark {
                    rgb(0xa6adc8).into()
                } else {
                    rgb(0x57606a).into()
                };
                entries.push(RangeEntry::point(
                    info.from,
                    0,
                    Decoration::Line(LineStyle {
                        color: Some(quote_fg),
                        border_left: Some((px(3.0), rgb(0xcba6f7).into())),
                        padding_top: px(2.0),
                        padding_bottom: px(2.0),
                        ..Default::default()
                    }),
                ));
                if !cursor_on_line {
                    entries.push(RangeEntry::new(
                        info.from,
                        info.from + 2,
                        Decoration::replace(None),
                    ));
                }
            }

            if let Some(box_idx) = text.find("- [ ]").or_else(|| text.find("- [x]")) {
                let checked = &text[box_idx..box_idx + 5] == "- [x]";
                let abs_start = info.from + box_idx;
                let abs_end = abs_start + 5;
                let cursor_inside_box = cursor.from() > abs_start && cursor.to() < abs_end;
                if !cursor_inside_box {
                    let cb = Arc::new(CheckboxWidget {
                        checked,
                        doc_range: abs_start..abs_end,
                        is_dark,
                    });
                    entries.push(RangeEntry::new(
                        abs_start,
                        abs_end,
                        Decoration::replace(Some(cb)),
                    ));
                    let strike_start = if text[box_idx + 5..].starts_with(' ') {
                        abs_end + 1
                    } else {
                        abs_end
                    };
                    if checked && strike_start < info.to {
                        let done_color = if is_dark {
                            rgb(0x6c7086).into()
                        } else {
                            rgb(0x8c959f).into()
                        };
                        entries.push(RangeEntry::new(
                            strike_start,
                            info.to,
                            Decoration::Mark(MarkStyle::color(done_color).with_strikethrough(
                                gpui::StrikethroughStyle {
                                    thickness: px(1.0),
                                    color: Some(done_color),
                                },
                            )),
                        ));
                    }
                }
            }

            add_inline_spans(info.from, &text, cursor.as_range(), is_dark, &mut entries);
        }

        Some(RangeSet::of(entries))
    }
}

fn add_inline_spans(
    line_from: usize,
    text: &str,
    cursor_range: Range<usize>,
    is_dark: bool,
    entries: &mut Vec<RangeEntry<Decoration>>,
) {
    let (big_fg, small_fg, code_fg, code_bg) = if is_dark {
        (
            rgb(0xf38ba8).into(),
            rgb(0x94e2d5).into(),
            rgb(0xf9e2af).into(),
            rgba(0x45475a88).into(),
        )
    } else {
        (
            rgb(0xcf222e).into(),
            rgb(0x0a7f74).into(),
            rgb(0x953800).into(),
            rgba(0xafb8c133).into(),
        )
    };
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if text[i..].starts_with("++")
            && let Some(rel_end) = text[i + 2..].find("++")
            && rel_end > 0
        {
            let full_start = line_from + i;
            let content_start = full_start + 2;
            let content_end = content_start + rel_end;
            let full_end = content_end + 2;
            let focused = cursor_range.start <= full_end && cursor_range.end >= full_start;
            entries.push(RangeEntry::new(
                content_start,
                content_end,
                Decoration::Mark(
                    MarkStyle::color(big_fg)
                        .with_weight(FontWeight::BOLD)
                        .with_font_size(px(23.0)),
                ),
            ));
            if !focused {
                entries.push(RangeEntry::new(
                    full_start,
                    content_start,
                    Decoration::replace(None),
                ));
                entries.push(RangeEntry::new(
                    content_end,
                    full_end,
                    Decoration::replace(None),
                ));
            }
            i = i + 2 + rel_end + 2;
            continue;
        }

        if bytes[i] == b'^'
            && let Some(rel_end) = text[i + 1..].find('^')
            && rel_end > 0
        {
            let full_start = line_from + i;
            let content_start = full_start + 1;
            let content_end = content_start + rel_end;
            let full_end = content_end + 1;
            let focused = cursor_range.start <= full_end && cursor_range.end >= full_start;
            entries.push(RangeEntry::new(
                content_start,
                content_end,
                Decoration::Mark(MarkStyle::color(small_fg).with_font_size(px(11.0))),
            ));
            if !focused {
                entries.push(RangeEntry::new(
                    full_start,
                    content_start,
                    Decoration::replace(None),
                ));
                entries.push(RangeEntry::new(
                    content_end,
                    full_end,
                    Decoration::replace(None),
                ));
            }
            i = i + 1 + rel_end + 1;
            continue;
        }

        if bytes[i] == b'`'
            && let Some(rel_end) = text[i + 1..].find('`')
            && rel_end > 0
        {
            let full_start = line_from + i;
            let content_start = full_start + 1;
            let content_end = content_start + rel_end;
            let full_end = content_end + 1;
            let focused = cursor_range.start <= full_end && cursor_range.end >= full_start;
            entries.push(RangeEntry::new(
                content_start,
                content_end,
                Decoration::Mark(
                    MarkStyle::color(code_fg)
                        .with_background(code_bg)
                        .with_font_family(MONO_FONT)
                        .with_font_size(px(13.5)),
                ),
            ));
            if !focused {
                entries.push(RangeEntry::new(
                    full_start,
                    content_start,
                    Decoration::replace(None),
                ));
                entries.push(RangeEntry::new(
                    content_end,
                    full_end,
                    Decoration::replace(None),
                ));
            }
            i = i + 1 + rel_end + 1;
            continue;
        }

        if bytes[i] == b'*'
            && let Some(rel_end) = text[i + 1..].find('*')
            && rel_end > 0
        {
            let full_start = line_from + i;
            let content_start = full_start + 1;
            let content_end = content_start + rel_end;
            let full_end = content_end + 1;
            let focused = cursor_range.start <= full_end && cursor_range.end >= full_start;
            entries.push(RangeEntry::new(
                content_start,
                content_end,
                Decoration::Mark(MarkStyle::default().with_weight(FontWeight::BOLD)),
            ));
            if !focused {
                entries.push(RangeEntry::new(
                    full_start,
                    content_start,
                    Decoration::replace(None),
                ));
                entries.push(RangeEntry::new(
                    content_end,
                    full_end,
                    Decoration::replace(None),
                ));
            }
            i = i + 1 + rel_end + 1;
            continue;
        }

        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
}

fn highlight_rust_line(
    line_from: usize,
    text: &str,
    is_dark: bool,
    entries: &mut Vec<RangeEntry<Decoration>>,
) {
    let (comment_fg, str_fg, kw_fg, ty_fg) = if is_dark {
        (
            rgb(0x6c7086).into(),
            rgb(0xa6e3a1).into(),
            rgb(0xcba6f7).into(),
            rgb(0xf9e2af).into(),
        )
    } else {
        (
            rgb(0x6e7781).into(),
            rgb(0x0a3069).into(),
            rgb(0xcf222e).into(),
            rgb(0x953800).into(),
        )
    };
    if let Some(comment_idx) = text.find("//") {
        entries.push(RangeEntry::new(
            line_from + comment_idx,
            line_from + text.len(),
            Decoration::Mark(MarkStyle::color(comment_fg)),
        ));
    }
    let code_end = text.find("//").unwrap_or(text.len());
    let code = &text[..code_end];
    let bytes = code.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"'
            && let Some(rel) = code[i + 1..].find('"')
        {
            entries.push(RangeEntry::new(
                line_from + i,
                line_from + i + rel + 2,
                Decoration::Mark(MarkStyle::color(str_fg)),
            ));
            i += rel + 2;
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &code[start..i];
            if matches!(
                word,
                "fn" | "pub"
                    | "struct"
                    | "impl"
                    | "let"
                    | "mut"
                    | "if"
                    | "else"
                    | "return"
                    | "use"
                    | "for"
                    | "in"
                    | "match"
            ) {
                entries.push(RangeEntry::new(
                    line_from + start,
                    line_from + i,
                    Decoration::Mark(MarkStyle::color(kw_fg).with_weight(FontWeight::BOLD)),
                ));
            } else if word.chars().next().is_some_and(|c| c.is_uppercase()) {
                entries.push(RangeEntry::new(
                    line_from + start,
                    line_from + i,
                    Decoration::Mark(MarkStyle::color(ty_fg)),
                ));
            }
            continue;
        }
        i += code[i..].chars().next().map_or(1, char::len_utf8);
    }
}

fn typst_completion_sources() -> Extension {
    completion_source_fn(|ctx| {
        let range = ctx.match_before(|c| c == '/' || c == '#' || c.is_ascii_alphanumeric())?;
        let typed = ctx.doc.slice_str(range.clone());

        if let Some(query) = typed.strip_prefix('/') {
            let q = query.to_lowercase();
            let all = vec![
                CompletionOption::new("Insert Flashcard")
                    .with_detail("#flashcard(q, a)")
                    .with_kind(CompletionKind::Command)
                    .with_apply(
                        "#flashcard(\n  q: \"Your question here?\",\n  a: \"Your answer here.\"\n)\n",
                    )
                    .with_boost(10),
                CompletionOption::new("Insert Task Checkbox")
                    .with_detail("- [ ] task")
                    .with_kind(CompletionKind::Command)
                    .with_apply("- [ ] New task")
                    .with_boost(5),
                CompletionOption::new("Insert Rust Code Block")
                    .with_detail("```rust ... ```")
                    .with_kind(CompletionKind::Snippet)
                    .with_apply("```rust\nfn main() {\n    println!(\"hello damirror\");\n}\n```"),
            ];
            let options: Vec<_> = all
                .into_iter()
                .filter(|o| q.is_empty() || o.label.to_lowercase().contains(&q))
                .collect();
            return (!options.is_empty()).then_some(CompletionResult {
                from: range.start,
                to: range.end,
                options,
            });
        }

        if let Some(query) = typed.strip_prefix('#') {
            if query.is_empty() && !ctx.explicit {
                return None;
            }
            let q = query.to_lowercase();
            let all = vec![
                CompletionOption::new("#flashcard")
                    .with_detail("Interactive card")
                    .with_kind(CompletionKind::Snippet)
                    .with_apply("#flashcard(\n  q: \"\",\n  a: \"\"\n)")
                    .with_cursor_offset(18),
                CompletionOption::new("#heading")
                    .with_detail("Typst heading")
                    .with_kind(CompletionKind::Keyword)
                    .with_apply("#heading[]")
                    .with_cursor_offset(9),
                CompletionOption::new("#strong")
                    .with_detail("Bold span")
                    .with_kind(CompletionKind::Function)
                    .with_apply("#strong[]")
                    .with_cursor_offset(8),
            ];
            let options: Vec<_> = all
                .into_iter()
                .filter(|o| q.is_empty() || o.label.to_lowercase().contains(&q))
                .collect();
            return (!options.is_empty()).then_some(CompletionResult {
                from: range.start,
                to: range.end,
                options,
            });
        }

        None
    })
}

struct StudyDeckPanel;

impl Panel for StudyDeckPanel {
    fn position(&self) -> PanelPosition {
        PanelPosition::Bottom
    }

    fn to_element(
        &self,
        state: &EditorState,
        view: &Entity<EditorView>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> AnyElement {
        let is_dark = state.facet::<ThemeFacet>().background.l < 0.5;
        let study = state
            .try_field::<StudyDocField>()
            .cloned()
            .unwrap_or_default();
        let ed = view.clone();

        let (bg, fg, border, btn_bg) = if is_dark {
            (rgb(0x181825), rgb(0xbac2de), rgb(0x313244), rgb(0x313244))
        } else {
            (rgb(0xf0f0f3), rgb(0x24292f), rgb(0xd0d7de), rgb(0xe2e8f0))
        };

        div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(14.0))
            .py(px(6.0))
            .bg(bg)
            .border_t_1()
            .border_color(border)
            .font_family(PROSE_FONT)
            .text_size(px(12.0))
            .text_color(fg)
            .child(format!(
                "Study Deck: {} cards ({} flipped) | Tasks: {}/{} | Type `/` for menu · Cmd/Ctrl+F find · Cmd/Ctrl+D multi-cursor",
                study.flashcards.len(),
                study.flipped.len(),
                study.tasks_done,
                study.tasks_total,
            ))
            .child(
                div()
                    .px(px(10.0))
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .bg(btn_bg)
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |_, _window, cx| {
                        cx.stop_propagation();
                        ed.update(cx, |v, cx| {
                            let _ = v.dispatch(
                                TransactionSpec::new().effect(FlipAllFlashcards),
                                cx,
                            );
                        });
                    })
                    .child("Flip All"),
            )
            .into_any_element()
    }
}

const DEMO_DOC: &str = "\
= Live damirror Demo (Rust + GPUI WebGPU)

Click anywhere and type! This real *Rust + GPUI 0.3* editor is running directly in your browser.
Mixed inline sizes on one baseline: 16px prose, ++HUGE 23px++ emphasis, and ^tiny 11px notes^ — move your cursor inside any span to reveal raw syntax.

== Interactive Inline Widgets
- [x] Pure Rust CodeMirror 6 state engine (`damirror-state`)
- [x] Stock GPUI `VisualRow` + `LaidOutLine::Rich` layout (`damirror-view`)
- [ ] Click this checkbox to toggle plain-text `[ ]` (undoable with Cmd/Ctrl+Z!)

== Interactive Block Flashcards
#flashcard(
  q: \"How is this entire editor running live in the browser?\",
  a: \"damirror compiles cleanly to wasm32 on stock GPUI 0.3 (WebGPU with WebGL2 fallback) — zero DOM, zero JS editor code!\"
)

== Embedded Code Syntax Highlighting
```rust
pub fn make_editor(doc: &str) -> EditorState {
    // Everything is an external plugin!
    EditorState::create(doc, (basic_setup(), search_ext(), autocomplete_ext()))
}
```

> Try typing `/` below for autocomplete, `Cmd/Ctrl+F` for Find & Replace, or `Cmd/Ctrl+D` for multi-cursor!

";

struct WebDemoApp {
    editor: Entity<EditorView>,
    live_preview_slot: Compartment,
    palette_slot: Compartment,
    live_preview_on: bool,
    is_dark: bool,
}

impl WebDemoApp {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let live_preview_slot = Compartment::new();
        let palette_slot = Compartment::new();

        let state = EditorState::create(
            DEMO_DOC,
            (
                basic_setup(),
                autocomplete_ext(),
                typst_completion_sources(),
                search_ext(),
                StateFieldExt::new(StudyDocField),
                panel(StudyDeckPanel),
                palette_slot.of(theme_override(ThemeOverride::colors_from(
                    &EditorTheme::dark(),
                ))),
                theme_override(
                    ThemeOverride::new()
                        .font_family(PROSE_FONT)
                        .font_size(px(16.0))
                        .line_height(px(25.0)),
                )
                .with_precedence(Precedence::High),
                live_preview_slot.of(view_plugin(|_, _| TypstLivePreviewPlugin)),
            ),
        );

        let editor = cx.new(|cx| EditorView::new(state, window, cx));
        let fh = editor.read(cx).focus_handle().clone();
        window.focus(&fh, cx);

        cx.subscribe(&editor, |_, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::Update(_)) {
                cx.notify();
            }
        })
        .detach();

        Self {
            editor,
            live_preview_slot,
            palette_slot,
            live_preview_on: true,
            is_dark: true,
        }
    }

    fn toggle_live_preview(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.live_preview_on = !self.live_preview_on;
        let ext = if self.live_preview_on {
            view_plugin(|_, _| TypstLivePreviewPlugin)
        } else {
            Extension::empty()
        };
        let eff = self.live_preview_slot.reconfigure(ext);
        self.editor.update(cx, |v, cx| {
            let _ = v.dispatch(TransactionSpec::new().raw_effect(eff), cx);
        });
        cx.notify();
    }

    fn toggle_theme(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.is_dark = !self.is_dark;
        let base = if self.is_dark {
            EditorTheme::dark()
        } else {
            EditorTheme::light()
        };
        let eff = self
            .palette_slot
            .reconfigure(theme_override(ThemeOverride::colors_from(&base)));
        self.editor.update(cx, |v, cx| {
            let _ = v.dispatch(TransactionSpec::new().raw_effect(eff), cx);
        });
        cx.notify();
    }
}

impl Render for WebDemoApp {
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
            .font_family(PROSE_FONT)
            .text_color(bar_fg)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(border)
                    .text_size(px(13.0))
                    .child("damirror · Live GPUI WASM Playground")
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
                                        cx.listener(|this, _, w, cx| {
                                            this.toggle_live_preview(w, cx)
                                        }),
                                    )
                                    .child(if self.live_preview_on {
                                        "Mode: Live Preview"
                                    } else {
                                        "Mode: Raw Source"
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
                                        cx.listener(|this, _, w, cx| this.toggle_theme(w, cx)),
                                    )
                                    .child(if self.is_dark { "Light" } else { "Dark" }),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(Editor::new(&self.editor).size_full()),
            )
    }
}

#[wasm_bindgen(start)]
pub fn start() {
    gpui_platform::application().run(|cx: &mut App| {
        let _ = cx.text_system().add_fonts(vec![
            Cow::Borrowed(include_bytes!("../fonts/Lato-Regular.ttf").as_slice()),
            Cow::Borrowed(include_bytes!("../fonts/Lato-Bold.ttf").as_slice()),
            Cow::Borrowed(include_bytes!("../fonts/JetBrainsMono-Regular.ttf").as_slice()),
            Cow::Borrowed(include_bytes!("../fonts/JetBrainsMono-Bold.ttf").as_slice()),
        ]);

        cx.open_window(WindowOptions::default(), |window, cx| {
            cx.new(|cx| WebDemoApp::new(window, cx))
        })
        .detach();
        cx.activate(true);
    });
}
