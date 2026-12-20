//! Showcase: Obsidian-like Typst Studio + Interactive Flashcards
//!
//! Built **100% through `damirror`'s public plugin API** (zero core editor hacks):
//! - **Live Preview (`ViewPlugin`):** Hides `= `, `== `, `*`, `` ` ``, `^`, `++` when cursor
//!   is outside their span (`Decoration::Replace { widget: None }`), revealing raw Typst
//!   source immediately when the cursor enters.
//! - **Mixed Inline Font Sizes (`LaidOutLine::Rich`):** `^small^` (`11px`) and `++big++`
//!   (`24px`) inside `17px` prose on stock GPUI `0.3.0`.
//! - **Interactive Inline GPUI Widgets:** `- [ ]` / `- [x]` render as clickable checkboxes
//!   that toggle the underlying plain-text file (undoable with `Mod+Z`!).
//! - **Interactive Block GPUI Widgets (Flashcards):** `#flashcard(q: "...", a: "...")`
//!   blocks render as flippable interactive cards when unfocused (`Decoration::Replace { block: true }`)
//!   with "Show/Hide Answer" (`StateEffect` + `StateField`) and "Edit Source" buttons.
//! - **Code Syntax Highlighting:** Fenced ```` ```rust ```` blocks highlighted in Menlo.
//! - **Docked Panel (`PanelFacet`):** Live flashcard & task counter bar at the bottom of the editor.
//! - **Floating Slash-Command Tooltip (`TooltipFacet`):** Type `/` on a blank line to open
//!   an anchored popup inserting a Flashcard, Task, or Rust Code Block!
//!
//! Native window chrome, card layouts, and palettes live separately in `examples/ui/mod.rs`.

#[path = "ui/mod.rs"]
mod ui;

use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

use damirror::{
    Compartment, CompletionKind, CompletionOption, CompletionResult, Decoration, Editor,
    EditorEvent, EditorState, EditorView, Extension, LineStyle, MarkStyle, Panel, PanelPosition,
    Precedence, RangeEntry, RangeSet, StateField, StateFieldExt, Text, ThemeFacet, ThemeOverride,
    Transaction, TransactionSpec, UserEvent, ViewPlugin, Viewport, Widget, autocomplete_ext,
    basic_setup, completion_source_fn, panel, search_ext, theme_override, view_plugin,
};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, IntoElement, ParentElement, Pixels,
    Render, Styled, Window, div, px,
};

// ---------------------------------------------------------------------------
// 1. Flashcard & Document Analysis StateField (pure state + StateEffect)
// ---------------------------------------------------------------------------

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

pub(crate) struct ToggleFlashcardFlip(pub(crate) u64);
pub(crate) struct FlipAllFlashcards;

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

const MAX_STUDY_SCAN_LINES: usize = 2_000;
const MAX_STUDIO_LINE_BYTES: usize = 8_192;
const FENCE_LOOKBACK_LINES: usize = 500;

fn scan_study_elements(doc: &Text) -> (Vec<ParsedFlashcard>, usize, usize) {
    let mut flashcards = Vec::new();
    let mut tasks_total = 0usize;
    let mut tasks_done = 0usize;

    let line_count = doc.len_lines().min(MAX_STUDY_SCAN_LINES);
    let mut i = 0;
    while i < line_count {
        let info = doc.line_info(i);
        let capped_to = if info.to - info.from <= MAX_STUDIO_LINE_BYTES {
            info.to
        } else {
            doc.floor_char_boundary(info.from + MAX_STUDIO_LINE_BYTES)
        };
        let text = doc.slice_str(info.from..capped_to);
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

// ---------------------------------------------------------------------------
// 2. Interactive GPUI Widgets (`Widget` -> `AnyElement`)
// ---------------------------------------------------------------------------

/// Interactive inline checkbox widget replacing `- [ ]` / `- [x]` in tasks.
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

        ui::checkbox_widget_view(checked, self.is_dark, move |_, _window, cx| {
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
    }
}

/// Interactive block Flashcard widget replacing `#flashcard(...)` when unfocused.
struct FlashcardBlockWidget {
    card: ParsedFlashcard,
    flipped: bool,
    is_dark: bool,
}

impl Widget for FlashcardBlockWidget {
    fn eq_key(&self) -> u64 {
        self.card.id ^ ((self.flipped as u64) << 63) ^ ((self.is_dark as u64) << 62)
    }

    fn estimated_height(&self) -> Option<Pixels> {
        Some(if self.flipped { px(146.0) } else { px(96.0) })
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
        let editor_for_flip = view.clone();
        let editor_for_edit = view.clone();

        ui::flashcard_widget_view(
            self.card.question.clone(),
            self.card.answer.clone(),
            self.flipped,
            self.is_dark,
            move |_, _window, cx| {
                cx.stop_propagation();
                editor_for_flip.update(cx, |v, cx| {
                    let _ = v.dispatch(
                        TransactionSpec::new().effect(ToggleFlashcardFlip(card_id)),
                        cx,
                    );
                });
            },
            move |_, window, cx| {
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
            },
        )
    }
}

// ---------------------------------------------------------------------------
// 3. Obsidian-Like Typst Live-Preview + Code Highlighting ViewPlugin
// ---------------------------------------------------------------------------

struct TypstLivePreviewPlugin;

impl ViewPlugin for TypstLivePreviewPlugin {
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
        let cursor = state.selection().main();
        let cursor_line = doc.line_of_byte(cursor.head);
        let theme = state.facet::<ThemeFacet>();
        let is_dark = theme.background.l < 0.5;
        let colors = ui::DocumentColors::for_mode(is_dark);
        let study = state.try_field::<StudyDocField>();

        let mut entries: Vec<RangeEntry<Decoration>> = Vec::new();

        // 1. Replace unfocused `#flashcard(...)` blocks overlapping the visible viewport.
        let mut replaced_lines = HashSet::new();
        if let Some(study) = study {
            for fc in &study.flashcards {
                if fc.end_line < start_line || fc.start_line >= end_line {
                    continue;
                }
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
                                font_family: Some("Menlo".into()),
                                font_size: Some(px(14.0)),
                                line_height: Some(px(22.0)),
                                background_color: Some(colors.flashcard_source_bg),
                                border_left: Some((px(3.0), colors.flashcard_source_border)),
                                ..Default::default()
                            }),
                        ));
                    }
                }
            }
        }

        // 2. Per-line Typst live-preview + fenced Rust code highlighting (viewport-sliced!)
        let mut in_rust_code = false;
        let lookback_start = start_line.saturating_sub(FENCE_LOOKBACK_LINES);
        for l in lookback_start..start_line {
            let li = doc.line_info(l);
            let end = doc.floor_char_boundary(li.from.saturating_add(64).min(li.to));
            let s = doc.slice_str(li.from..end);
            let trimmed = s.trim();
            if trimmed.starts_with("```") {
                in_rust_code = !in_rust_code && trimmed.contains("rust");
            }
        }

        for line_idx in start_line..end_line {
            if replaced_lines.contains(&line_idx) {
                continue;
            }
            let info = doc.line_info(line_idx);
            let capped_to = if info.to - info.from <= MAX_STUDIO_LINE_BYTES {
                info.to
            } else {
                doc.floor_char_boundary(info.from + MAX_STUDIO_LINE_BYTES)
            };
            let text = doc.slice_str(info.from..capped_to);
            let trimmed = text.trim();

            if trimmed.starts_with("```") {
                entries.push(RangeEntry::point(
                    info.from,
                    5,
                    Decoration::Line(LineStyle {
                        font_family: Some("Menlo".into()),
                        font_size: Some(px(13.0)),
                        line_height: Some(px(21.0)),
                        color: Some(colors.code_fence_fg),
                        background_color: Some(colors.code_block_bg),
                        ..Default::default()
                    }),
                ));
                in_rust_code = !in_rust_code && trimmed.contains("rust");
                continue;
            }

            if in_rust_code {
                entries.push(RangeEntry::point(
                    info.from,
                    5,
                    Decoration::Line(LineStyle {
                        font_family: Some("Menlo".into()),
                        font_size: Some(px(14.0)),
                        line_height: Some(px(22.0)),
                        background_color: Some(colors.code_block_bg),
                        ..Default::default()
                    }),
                ));
                highlight_rust_line(info.from, &text, colors, &mut entries);
                continue;
            }

            let cursor_on_line = cursor_line == line_idx;

            // Typst headings: hide `= ` / `== ` when cursor is on another line.
            if text.starts_with("= ") {
                entries.push(RangeEntry::point(
                    info.from,
                    0,
                    Decoration::Line(LineStyle {
                        font_size: Some(px(27.0)),
                        line_height: Some(px(37.0)),
                        font_weight: Some(FontWeight::BOLD),
                        color: Some(colors.h1),
                        padding_top: px(10.0),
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
                entries.push(RangeEntry::point(
                    info.from,
                    0,
                    Decoration::Line(LineStyle {
                        font_size: Some(px(20.0)),
                        line_height: Some(px(29.0)),
                        font_weight: Some(FontWeight::SEMIBOLD),
                        color: Some(colors.h2),
                        padding_top: px(8.0),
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
                entries.push(RangeEntry::point(
                    info.from,
                    0,
                    Decoration::Line(LineStyle {
                        color: Some(colors.quote_fg),
                        border_left: Some((px(3.0), colors.quote_border)),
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

            // Interactive inline checkbox widget for `- [ ] ` / `- [x] `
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
                        entries.push(RangeEntry::new(
                            strike_start,
                            info.to,
                            Decoration::Mark(MarkStyle::color(colors.done_fg).with_strikethrough(
                                gpui::StrikethroughStyle {
                                    thickness: px(1.0),
                                    color: Some(colors.done_fg),
                                },
                            )),
                        ));
                    }
                }
            }

            // Inline spans: `code`, *bold*, ^small^ (11px), ++big++ (24px -> LaidOutLine::Rich)
            add_inline_spans(info.from, &text, cursor.as_range(), colors, &mut entries);
        }

        Some(RangeSet::of(entries))
    }
}

fn add_inline_spans(
    line_from: usize,
    text: &str,
    cursor_range: Range<usize>,
    colors: ui::DocumentColors,
    entries: &mut Vec<RangeEntry<Decoration>>,
) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // ++big++ -> 24px mixed inline font size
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
                    MarkStyle::color(colors.big_fg)
                        .with_weight(FontWeight::BOLD)
                        .with_font_size(px(24.0)),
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

        // ^small^ -> 11px mixed inline font size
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
                Decoration::Mark(MarkStyle::color(colors.small_fg).with_font_size(px(11.0))),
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

        // `code`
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
                    MarkStyle::color(colors.code_fg)
                        .with_background(colors.code_bg)
                        .with_font_family("Menlo")
                        .with_font_size(px(14.0)),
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

        // *bold*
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
    colors: ui::DocumentColors,
    entries: &mut Vec<RangeEntry<Decoration>>,
) {
    if let Some(comment_idx) = text.find("//") {
        entries.push(RangeEntry::new(
            line_from + comment_idx,
            line_from + text.len(),
            Decoration::Mark(MarkStyle::color(colors.rust_comment).with_italic()),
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
                Decoration::Mark(MarkStyle::color(colors.rust_string)),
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
                    Decoration::Mark(
                        MarkStyle::color(colors.rust_keyword).with_weight(FontWeight::SEMIBOLD),
                    ),
                ));
            } else if word.chars().next().is_some_and(|c| c.is_uppercase()) {
                entries.push(RangeEntry::new(
                    line_from + start,
                    line_from + i,
                    Decoration::Mark(MarkStyle::color(colors.rust_type)),
                ));
            }
            continue;
        }
        i += code[i..].chars().next().map_or(1, char::len_utf8);
    }
}

// ---------------------------------------------------------------------------
// 4. Slash Commands & Typst Completions via Official `damirror-autocomplete`
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// 5. Docked Study Deck Panel (`PanelFacet`)
// ---------------------------------------------------------------------------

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

        ui::study_deck_panel_view(
            is_dark,
            study.flashcards.len(),
            study.flipped.len(),
            study.tasks_done,
            study.tasks_total,
            move |_, _window, cx| {
                cx.stop_propagation();
                ed.update(cx, |v, cx| {
                    let _ = v.dispatch(TransactionSpec::new().effect(FlipAllFlashcards), cx);
                });
            },
        )
    }
}

// ---------------------------------------------------------------------------
// 6. Demo Host Window
// ---------------------------------------------------------------------------

const STUDIO_DOC: &str = "\
= Typst + Flashcards Studio

An *Obsidian-like* live-preview editor running on `damirror` + stock `GPUI 0.3`!
Notice mixed inline font sizes on one line: normal 17px prose, ++HUGE 24px++ emphasis, \
and ^tiny 11px annotations^ — move your cursor into any span to reveal its raw syntax.

== Interactive Tasks (Inline GPUI Widgets)
- [x] Build headless CodeMirror 6 state/facet/compartment engine (`damirror-state`)
- [x] Build stock-GPUI `VisualRow` + `LaidOutLine::Rich` layout (`damirror-view`)
- [ ] Click this checkbox to toggle `[ ]` directly in the plain-text source!

== Generated Flashcards (Block GPUI Widgets)
Move your cursor onto a card (or click Edit Source) to edit its raw `#flashcard(...)` Typst syntax:

#flashcard(
  q: \"How does damirror support mixed inline font sizes and widgets on stock GPUI 0.3?\",
  a: \"LaidOutLine::Rich packs ShapedLine chunks and measured AnyElement widgets into variable-height VisualRows — zero GPUI forks needed!\"
)

#flashcard(
  q: \"Why does damirror use a flat Rope instead of a ProseMirror tree?\",
  a: \"Plain-text Typst/Markdown/code files stay 100% lossless on disk while plugins layer live preview and interactive GPUI cards via Decorations.\"
)

== Embedded Code Syntax Highlighting
```rust
pub fn make_editor(doc: &str) -> EditorState {
    // Everything is an external plugin!
    let state = EditorState::create(doc, basic_setup());
    return state;
}
```

> Try typing `/` on the blank line below to open the floating `TooltipFacet` slash menu!

";

pub(crate) struct TypstStudioApp {
    pub(crate) editor: Entity<EditorView>,
    live_preview_slot: Compartment,
    palette_slot: Compartment,
    live_preview_on: bool,
    is_dark: bool,
}

impl TypstStudioApp {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let live_preview_slot = Compartment::new();
        let palette_slot = Compartment::new();
        let is_dark = ui::is_system_dark(window);

        let state = EditorState::create(
            STUDIO_DOC,
            (
                basic_setup(),
                autocomplete_ext(),
                typst_completion_sources(),
                search_ext(),
                StateFieldExt::new(StudyDocField),
                panel(StudyDeckPanel),
                palette_slot.of(theme_override(ThemeOverride::colors_from(
                    &ui::native_editor_theme(is_dark),
                ))),
                theme_override(
                    ThemeOverride::new()
                        .font_family("Georgia")
                        .font_size(px(17.0))
                        .line_height(px(26.0))
                        .padding(px(24.0), px(16.0)),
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
            is_dark,
        }
    }

    fn set_live_preview(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.live_preview_on == enabled {
            return;
        }
        self.live_preview_on = enabled;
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

    #[allow(dead_code)]
    pub(crate) fn toggle_live_preview(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.set_live_preview(!self.live_preview_on, cx);
    }

    pub(crate) fn toggle_theme(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.is_dark = !self.is_dark;
        let base = ui::native_editor_theme(self.is_dark);
        let eff = self
            .palette_slot
            .reconfigure(theme_override(ThemeOverride::colors_from(&base)));
        self.editor.update(cx, |v, cx| {
            let _ = v.dispatch(TransactionSpec::new().raw_effect(eff), cx);
        });
        cx.notify();
    }
}

impl Render for TypstStudioApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = ui::NativePalette::for_mode(self.is_dark);

        let mode_switcher = ui::segmented_control(
            p,
            [
                ui::segment_item(
                    "mode-preview",
                    p,
                    "Live Preview",
                    self.live_preview_on,
                    cx.listener(|this, _, _, cx| this.set_live_preview(true, cx)),
                ),
                ui::segment_item(
                    "mode-source",
                    p,
                    "Source",
                    !self.live_preview_on,
                    cx.listener(|this, _, _, cx| this.set_live_preview(false, cx)),
                ),
            ],
        );

        let titlebar = ui::unified_titlebar(
            p,
            ui::window_title(p, "Typst Studio", Some("Live Preview & Flashcards")),
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(mode_switcher)
                .child(ui::toolbar_divider(p))
                .child(ui::toolbar_button(
                    "toggle-theme",
                    p,
                    if self.is_dark { "Light" } else { "Dark" },
                    cx.listener(|this, _, w, cx| this.toggle_theme(w, cx)),
                )),
        );

        ui::window_shell(p, titlebar, Editor::new(&self.editor).size_full(), None)
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        let options = ui::window_options("damirror — Typst Studio", 1020.0, 740.0, cx);
        cx.open_window(options, |window, cx| {
            cx.new(|cx| TypstStudioApp::new(window, cx))
        })
        .detach();
        cx.activate(true);
    });
}
