//! Official Find & Replace and multi-cursor `Select Next Occurrence` (`Mod-d`)
//! plugin for `damirror` — mirroring `@codemirror/search`.
//!
//! Built **100% on public `damirror-state`, `damirror-view`, and `damirror-commands` APIs**:
//! - [`SearchField`]: tracks query, replace text, case/whole-word options, and all matches.
//! - [`ViewPlugin::decorations`]: highlights visible matches and the
//!   active match via `Decoration::Mark`.
//! - [`ViewPlugin::panel`]: docks an interactive Find &
//!   Replace bar whose text boxes dogfood single-line [`EditorView`] instances (with full
//!   native IME, copy/paste, and selection!).
//! - [`search_keymap()`]: `Mod-f` (open search), `Mod-g` / `Mod-Shift-g` (next/prev match),
//!   `Mod-d` (select next occurrence), and `Escape` (close search bar).

use std::ops::Range;

use damirror_commands::{default_keymap, history};
use damirror_state::{
    ChangeSpec, EditorSelection, EditorState, Extension, FilterResult, IntoExtension, Precedence,
    RangeEntry, RangeSet, SelectionRange, StateField, StateFieldExt, Text, Transaction,
    TransactionSpec, UserEvent, transaction_filter,
};
use damirror_view::{
    Decoration, Editor, EditorTheme, EditorView, KeyBinding, MarkStyle, PanelPosition, ThemeFacet,
    ThemeOverride, ViewPlugin, ViewUpdate, Viewport, cursor, keymap, line_wrapping, placeholder,
    theme_override, view_plugin,
};
use gpui::{
    AnyElement, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Render, Styled, Window, div, px, rgb, rgba,
};

// ---------------------------------------------------------------------------
// Search Query, Match Engine & `SearchField`
// ---------------------------------------------------------------------------

/// Configuration of an active search query.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchQuery {
    pub query: String,
    pub replace: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
}

impl SearchQuery {
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            ..Default::default()
        }
    }

    pub fn with_replace(mut self, replace: impl Into<String>) -> Self {
        self.replace = replace.into();
        self
    }

    pub fn case_sensitive(mut self, yes: bool) -> Self {
        self.case_sensitive = yes;
        self
    }

    pub fn whole_word(mut self, yes: bool) -> Self {
        self.whole_word = yes;
        self
    }
}

/// Persistent search state stored inside [`EditorState`] by [`SearchField`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchState {
    pub open: bool,
    pub query: SearchQuery,
    pub matches: Vec<Range<usize>>,
    pub active_match: Option<usize>,
}

/// Opens the Find & Replace panel (optionally seeding the query text).
pub struct OpenSearch(pub Option<String>);

/// Closes the Find & Replace panel.
pub struct CloseSearch;

/// Updates the active [`SearchQuery`].
pub struct SetSearchQuery(pub SearchQuery);

/// Toggles case-sensitive matching.
pub struct ToggleCaseSensitive;

/// Toggles whole-word matching.
pub struct ToggleWholeWord;

/// [`StateField`] storing search query, open/closed status, and current match ranges.
pub struct SearchField;

impl StateField for SearchField {
    type Value = SearchState;

    fn create(&self, _state: &EditorState) -> SearchState {
        SearchState::default()
    }

    fn update(&self, mut value: SearchState, tr: &Transaction) -> SearchState {
        let mut dirty = tr.doc_changed();

        if let Some(OpenSearch(seed)) = tr.effects_of::<OpenSearch>().next() {
            value.open = true;
            if let Some(q) = seed
                && !q.is_empty()
            {
                value.query.query = q.clone();
                dirty = true;
            } else if value.matches.is_empty() && !value.query.query.is_empty() {
                dirty = true;
            }
        }

        if tr.effects_of::<CloseSearch>().next().is_some() {
            value.open = false;
            value.matches.clear();
            value.active_match = None;
            return value;
        }

        if let Some(SetSearchQuery(q)) = tr.effects_of::<SetSearchQuery>().next()
            && value.query != *q
        {
            value.query = q.clone();
            dirty = true;
        }

        if tr.effects_of::<ToggleCaseSensitive>().next().is_some() {
            value.query.case_sensitive = !value.query.case_sensitive;
            dirty = true;
        }

        if tr.effects_of::<ToggleWholeWord>().next().is_some() {
            value.query.whole_word = !value.query.whole_word;
            dirty = true;
        }

        if value.open && dirty {
            value.matches = find_all_matches(tr.new_doc(), &value.query);
        }

        if value.open && !value.matches.is_empty() {
            let main = tr.new_selection().main();
            let sel_range = main.as_range();
            let exact_idx = value
                .matches
                .binary_search_by_key(&sel_range.start, |m| m.start)
                .ok()
                .filter(|&i| value.matches[i] == sel_range);
            value.active_match = exact_idx.or_else(|| {
                let next = value.matches.partition_point(|m| m.start < main.head);
                if next < value.matches.len() {
                    Some(next)
                } else {
                    Some(0)
                }
            });
        } else {
            value.active_match = None;
        }

        value
    }
}

/// Finds all non-overlapping UTF-8 byte ranges matching `query` inside `hay`, shifting
/// every returned range by `base_offset`.
fn find_matches_in_str(hay: &str, base_offset: usize, query: &SearchQuery) -> Vec<Range<usize>> {
    if query.query.is_empty() {
        return Vec::new();
    }
    let mut matches = Vec::new();

    if query.case_sensitive {
        let needle = &query.query;
        let mut offset = 0usize;
        while let Some(rel) = hay[offset..].find(needle) {
            let start = offset + rel;
            let end = start + needle.len();
            if !query.whole_word || is_whole_word(hay, start, end) {
                matches.push((base_offset + start)..(base_offset + end));
                offset = end;
            } else {
                let step = hay[start..].chars().next().map_or(1, char::len_utf8);
                offset = start + step;
            }
        }
    } else if query.query.is_ascii() {
        // Fast ASCII case-insensitive scan directly over UTF-8 bytes (zero `Vec<char>` allocation).
        let needle_lower: Vec<u8> = query
            .query
            .bytes()
            .map(|b| b.to_ascii_lowercase())
            .collect();
        let nlen = needle_lower.len();
        let first = needle_lower[0];
        let hbytes = hay.as_bytes();
        let mut i = 0usize;
        while i + nlen <= hbytes.len() {
            if hbytes[i].to_ascii_lowercase() == first
                && hbytes[i..i + nlen]
                    .iter()
                    .zip(needle_lower.iter())
                    .all(|(&hb, &nb)| hb.to_ascii_lowercase() == nb)
            {
                let end = i + nlen;
                if !query.whole_word || is_whole_word(hay, i, end) {
                    matches.push((base_offset + i)..(base_offset + end));
                    i = end;
                    continue;
                }
            }
            i += 1;
        }
    } else {
        // General Unicode case-insensitive scan preserving exact original byte offsets in `hay`.
        let needle_chars: Vec<char> = query.query.chars().flat_map(char::to_lowercase).collect();
        if needle_chars.is_empty() {
            return Vec::new();
        }
        let hay_chars: Vec<(usize, char)> = hay.char_indices().collect();
        let mut i = 0usize;
        while i < hay_chars.len() {
            let start_byte = hay_chars[i].0;
            let mut j = i;
            let mut matched_idx = 0usize;
            let mut end_byte = start_byte;
            let mut ok = true;

            while matched_idx < needle_chars.len() {
                if j >= hay_chars.len() {
                    ok = false;
                    break;
                }
                let (b_idx, ch) = hay_chars[j];
                let mut matched_here = true;
                for lc in ch.to_lowercase() {
                    if matched_idx >= needle_chars.len() || lc != needle_chars[matched_idx] {
                        matched_here = false;
                        break;
                    }
                    matched_idx += 1;
                }
                if !matched_here {
                    ok = false;
                    break;
                }
                end_byte = b_idx + ch.len_utf8();
                j += 1;
            }

            if ok && (!query.whole_word || is_whole_word(hay, start_byte, end_byte)) {
                matches.push((base_offset + start_byte)..(base_offset + end_byte));
                i = j;
            } else {
                i += 1;
            }
        }
    }

    matches
}

/// Finds all non-overlapping UTF-8 byte ranges matching `query` in `doc`.
pub fn find_all_matches(doc: &Text, query: &SearchQuery) -> Vec<Range<usize>> {
    if query.query.is_empty() {
        return Vec::new();
    }
    let hay = doc.to_string();
    find_matches_in_str(&hay, 0, query)
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_whole_word(s: &str, start: usize, end: usize) -> bool {
    let before_ok = s[..start]
        .chars()
        .next_back()
        .is_none_or(|c| !is_word_char(c));
    let after_ok = s[end..].chars().next().is_none_or(|c| !is_word_char(c));
    before_ok && after_ok
}

// ---------------------------------------------------------------------------
// Search, Replace & Multi-Cursor Commands
// ---------------------------------------------------------------------------

/// Builds a [`TransactionSpec`] selecting the next match (wrapping around EOF).
pub fn find_next_spec(state: &EditorState) -> Option<TransactionSpec> {
    let search = state.try_field::<SearchField>()?;
    if search.matches.is_empty() {
        return None;
    }
    let cur_to = state.selection().main().to();
    let target = search
        .matches
        .iter()
        .find(|m| m.start >= cur_to)
        .unwrap_or(&search.matches[0]);
    Some(
        TransactionSpec::new()
            .selection(EditorSelection::single(target.start, target.end))
            .user_event(UserEvent::select())
            .scroll_into_view(true),
    )
}

/// Builds a [`TransactionSpec`] selecting the previous match (wrapping around BOF).
pub fn find_previous_spec(state: &EditorState) -> Option<TransactionSpec> {
    let search = state.try_field::<SearchField>()?;
    if search.matches.is_empty() {
        return None;
    }
    let cur_from = state.selection().main().from();
    let target = search
        .matches
        .iter()
        .rev()
        .find(|m| m.end <= cur_from)
        .unwrap_or(search.matches.last()?);
    Some(
        TransactionSpec::new()
            .selection(EditorSelection::single(target.start, target.end))
            .user_event(UserEvent::select())
            .scroll_into_view(true),
    )
}

/// Replaces the currently selected match (or jumps to the next match if not currently on one).
pub fn replace_next_spec(state: &EditorState) -> Option<TransactionSpec> {
    let search = state.try_field::<SearchField>()?;
    if search.matches.is_empty() {
        return None;
    }
    let main_range = state.selection().main().as_range();
    if let Some(idx) = search.matches.iter().position(|m| *m == main_range) {
        let m = &search.matches[idx];
        let rep = search.query.replace.clone();
        let new_cursor = m.start + rep.len();
        Some(
            TransactionSpec::new()
                .replace(m.clone(), rep)
                .cursor(new_cursor)
                .user_event(UserEvent::new_static("input.replace"))
                .scroll_into_view(true),
        )
    } else {
        find_next_spec(state)
    }
}

/// Replaces every active search match in one atomic undoable transaction.
pub fn replace_all_spec(state: &EditorState) -> Option<TransactionSpec> {
    let search = state.try_field::<SearchField>()?;
    if search.matches.is_empty() {
        return None;
    }
    let rep = &search.query.replace;
    let changes: Vec<ChangeSpec> = search
        .matches
        .iter()
        .map(|m| ChangeSpec::replace(m.clone(), rep.as_str()))
        .collect();
    Some(
        TransactionSpec::new()
            .changes(changes)
            .user_event(UserEvent::new_static("input.replace"))
            .scroll_into_view(true),
    )
}

/// Multi-cursor **Select Next Occurrence** (`Mod-d` / `Cmd-d` / `Ctrl-d`):
/// - If the main selection is empty, selects the word under the cursor.
/// - Otherwise finds the next unselected occurrence of the selected text (wrapping around
///   EOF if necessary) and appends it as a new cursor selection range!
pub fn select_next_occurrence_spec(state: &EditorState) -> Option<TransactionSpec> {
    let doc = state.doc();
    let sel = state.selection();
    let main = sel.main();

    if main.is_empty() {
        let word = cursor::word_range_at(doc, main.head);
        if word.is_empty() {
            return None;
        }
        return Some(
            TransactionSpec::new()
                .selection(EditorSelection::single(word.start, word.end))
                .user_event(UserEvent::select())
                .scroll_into_view(true),
        );
    }

    let needle = doc.slice_str(main.as_range()).into_owned();
    if needle.is_empty() {
        return None;
    }
    let all = find_all_matches(doc, &SearchQuery::new(needle).case_sensitive(true));
    if all.len() <= 1 {
        return None;
    }

    let existing: Vec<Range<usize>> = sel.ranges().iter().map(|r| r.as_range()).collect();
    let search_after = sel.ranges().last().map(|r| r.to()).unwrap_or(main.to());

    let next_match = all
        .iter()
        .find(|m| m.start >= search_after && !existing.contains(m))
        .or_else(|| all.iter().find(|m| !existing.contains(m)))?;

    let mut next_ranges = sel.ranges().to_vec();
    let main_idx = next_ranges.len();
    next_ranges.push(SelectionRange::range(next_match.start, next_match.end));

    Some(
        TransactionSpec::new()
            .selection(EditorSelection::create(next_ranges, main_idx))
            .user_event(UserEvent::select())
            .scroll_into_view(true),
    )
}

/// Builds a [`TransactionSpec`] opening the search panel, seeding it with the current
/// single-line selection (if any).
pub fn open_search_spec(state: &EditorState) -> TransactionSpec {
    let main = state.selection().main();
    let seed = if !main.is_empty() {
        let s = state.doc().slice_str(main.as_range()).into_owned();
        if !s.contains('\n') && s.len() <= 120 {
            Some(s)
        } else {
            None
        }
    } else {
        None
    };
    TransactionSpec::new().effect(OpenSearch(seed))
}

/// Keybindings for Find & Replace and multi-cursor `Select Next Occurrence`:
/// - `Mod-f`: Open Find & Replace bar
/// - `Mod-g` / `Mod-Shift-g`: Find Next / Find Previous
/// - `Mod-d`: Select Next Occurrence (multi-cursor!)
/// - `Escape`: Close Find & Replace bar when open (falls through otherwise)
pub fn search_keymap() -> Extension {
    keymap([
        KeyBinding::new("Mod-f", |view, _, cx| {
            let spec = open_search_spec(view.state());
            let _ = view.dispatch(spec, cx);
            true
        }),
        KeyBinding::new("Mod-g", |view, _, cx| {
            if let Some(spec) = find_next_spec(view.state()) {
                let _ = view.dispatch(spec, cx);
                true
            } else {
                false
            }
        }),
        KeyBinding::new("Mod-Shift-g", |view, _, cx| {
            if let Some(spec) = find_previous_spec(view.state()) {
                let _ = view.dispatch(spec, cx);
                true
            } else {
                false
            }
        }),
        KeyBinding::new("Mod-d", |view, _, cx| {
            if let Some(spec) = select_next_occurrence_spec(view.state()) {
                let _ = view.dispatch(spec, cx);
                true
            } else {
                false
            }
        }),
        KeyBinding::new("Escape", |view, _, cx| {
            let is_open = view
                .state()
                .try_field::<SearchField>()
                .is_some_and(|s| s.open);
            if is_open {
                let _ = view.dispatch(TransactionSpec::new().effect(CloseSearch), cx);
                true
            } else {
                false
            }
        }),
    ])
    .with_precedence(Precedence::High)
}

// ---------------------------------------------------------------------------
// Interactive Docked Search Panel (Dogfooding Single-Line `EditorView`!)
// ---------------------------------------------------------------------------

/// Rejection filter turning any `EditorView` into a clean single-line text input.
fn single_line_filter() -> Extension {
    transaction_filter(|tr| {
        if tr.doc_changed() && tr.new_doc().to_string().contains(['\n', '\r']) {
            FilterResult::Reject
        } else {
            FilterResult::Allow
        }
    })
}

struct SyncQueryPlugin {
    host: Entity<EditorView>,
    is_replace: bool,
}

impl ViewPlugin for SyncQueryPlugin {
    fn update(&mut self, update: &ViewUpdate, _viewport: Viewport, cx: &mut Context<EditorView>) {
        if !update.doc_changed() {
            return;
        }
        let text = update.state.doc().to_string();
        let is_replace = self.is_replace;
        let host = self.host.clone();
        // Only dispatch back to host when the query actually differs (prevents cycles
        // when host seeds the search input on `OpenSearch`).
        let needs_sync = {
            let cur = host
                .read(cx)
                .state()
                .try_field::<SearchField>()
                .map(|s| {
                    if is_replace {
                        s.query.replace.as_str()
                    } else {
                        s.query.query.as_str()
                    }
                })
                .unwrap_or("");
            cur != text
        };
        if needs_sync {
            host.update(cx, |v, cx| {
                let mut q = v
                    .state()
                    .try_field::<SearchField>()
                    .map(|s| s.query.clone())
                    .unwrap_or_default();
                if is_replace {
                    q.replace = text;
                } else {
                    q.query = text;
                }
                let _ = v.dispatch(TransactionSpec::new().effect(SetSearchQuery(q)), cx);
            });
        }
    }
}

struct SearchBarView {
    host: Entity<EditorView>,
    find_input: Option<Entity<EditorView>>,
    replace_input: Option<Entity<EditorView>>,
    pending_focus: bool,
    pending_seed: Option<String>,
}

impl SearchBarView {
    fn new(host: Entity<EditorView>) -> Self {
        Self {
            host,
            find_input: None,
            replace_input: None,
            pending_focus: false,
            pending_seed: None,
        }
    }

    fn ensure_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find_input.is_some() {
            return;
        }
        let host_for_find_sync = self.host.clone();
        let host_for_find_keys = self.host.clone();
        let host_for_find_prev = self.host.clone();
        let host_for_find_esc = self.host.clone();

        let host_theme = self.host.read(cx).state().facet::<ThemeFacet>().clone();
        let is_dark = host_theme.background.l < 0.5;
        let base_theme = if is_dark {
            EditorTheme::dark()
        } else {
            EditorTheme::light()
        };
        let input_theme = ThemeOverride::colors_from(&base_theme)
            .font_family(host_theme.font_family.clone())
            .font_size(px(13.0))
            .line_height(px(20.0))
            .padding(px(6.0), px(3.0));

        let bar_entity_for_find_tab = cx.entity().downgrade();
        let find_state = EditorState::create(
            self.host
                .read(cx)
                .state()
                .try_field::<SearchField>()
                .map(|s| s.query.query.clone())
                .unwrap_or_default(),
            (
                default_keymap(),
                history(),
                line_wrapping(false),
                single_line_filter(),
                placeholder("Find…"),
                theme_override(input_theme.clone()),
                view_plugin(move |_, _| SyncQueryPlugin {
                    host: host_for_find_sync.clone(),
                    is_replace: false,
                }),
                keymap([
                    KeyBinding::new("Tab", move |_, window, cx| {
                        if let Some(bar) = bar_entity_for_find_tab.upgrade()
                            && let Some(rep) = bar.read(cx).replace_input.clone()
                        {
                            let fh = rep.read(cx).focus_handle().clone();
                            window.focus(&fh, cx);
                        }
                        true
                    }),
                    KeyBinding::new("Shift-Tab", |_, _, _| true),
                    KeyBinding::new("Mod-/", |_, _, _| true),
                    KeyBinding::new("Enter", move |_, _, cx| {
                        host_for_find_keys.update(cx, |v, cx| {
                            if let Some(spec) = find_next_spec(v.state()) {
                                let _ = v.dispatch(spec, cx);
                            }
                        });
                        true
                    }),
                    KeyBinding::new("Shift-Enter", move |_, _, cx| {
                        host_for_find_prev.update(cx, |v, cx| {
                            if let Some(spec) = find_previous_spec(v.state()) {
                                let _ = v.dispatch(spec, cx);
                            }
                        });
                        true
                    }),
                    KeyBinding::new("Escape", move |_, window, cx| {
                        let fh = host_for_find_esc.read(cx).focus_handle().clone();
                        window.focus(&fh, cx);
                        host_for_find_esc.update(cx, |v, cx| {
                            let _ = v.dispatch(TransactionSpec::new().effect(CloseSearch), cx);
                        });
                        true
                    }),
                ])
                .with_precedence(Precedence::High),
            ),
        );

        let find_entity = cx.new(|cx| EditorView::new(find_state, window, cx));

        let host_for_rep_sync = self.host.clone();
        let host_for_rep_enter = self.host.clone();
        let host_for_rep_esc = self.host.clone();
        let find_for_rep_shift_tab = find_entity.clone();
        let rep_state = EditorState::create(
            self.host
                .read(cx)
                .state()
                .try_field::<SearchField>()
                .map(|s| s.query.replace.clone())
                .unwrap_or_default(),
            (
                default_keymap(),
                history(),
                line_wrapping(false),
                single_line_filter(),
                placeholder("Replace…"),
                theme_override(input_theme),
                view_plugin(move |_, _| SyncQueryPlugin {
                    host: host_for_rep_sync.clone(),
                    is_replace: true,
                }),
                keymap([
                    KeyBinding::new("Tab", |_, _, _| true),
                    KeyBinding::new("Shift-Tab", move |_, window, cx| {
                        let fh = find_for_rep_shift_tab.read(cx).focus_handle().clone();
                        window.focus(&fh, cx);
                        true
                    }),
                    KeyBinding::new("Mod-/", |_, _, _| true),
                    KeyBinding::new("Enter", move |_, _, cx| {
                        host_for_rep_enter.update(cx, |v, cx| {
                            if let Some(spec) = replace_next_spec(v.state()) {
                                let _ = v.dispatch(spec, cx);
                            }
                        });
                        true
                    }),
                    KeyBinding::new("Escape", move |_, window, cx| {
                        let fh = host_for_rep_esc.read(cx).focus_handle().clone();
                        window.focus(&fh, cx);
                        host_for_rep_esc.update(cx, |v, cx| {
                            let _ = v.dispatch(TransactionSpec::new().effect(CloseSearch), cx);
                        });
                        true
                    }),
                ])
                .with_precedence(Precedence::High),
            ),
        );

        let rep_entity = cx.new(|cx| EditorView::new(rep_state, window, cx));

        self.find_input = Some(find_entity);
        self.replace_input = Some(rep_entity);
    }
}

impl Render for SearchBarView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_inputs(window, cx);

        if let Some(seed) = self.pending_seed.take()
            && let Some(find_ed) = &self.find_input
        {
            find_ed.update(cx, |ed, cx| {
                let len = ed.state().doc().len_bytes();
                let seed_len = seed.len();
                let _ = ed.dispatch(
                    TransactionSpec::new()
                        .replace(0..len, seed)
                        .selection(EditorSelection::single(0, seed_len)),
                    cx,
                );
            });
        }

        if self.pending_focus {
            self.pending_focus = false;
            if let Some(find_ed) = &self.find_input {
                let fh = find_ed.read(cx).focus_handle().clone();
                window.focus(&fh, cx);
            }
        }

        let host_state = self.host.read(cx).state().clone();
        let is_dark = host_state.facet::<ThemeFacet>().background.l < 0.5;
        let search = host_state
            .try_field::<SearchField>()
            .cloned()
            .unwrap_or_default();

        let (bar_bg, border, fg, muted, btn_bg, active_bg, active_fg) = if is_dark {
            (
                rgb(0x181825),
                rgb(0x313244),
                rgb(0xcdd6f4),
                rgb(0x6c7086),
                rgb(0x313244),
                rgb(0x89b4fa),
                rgb(0x11111b),
            )
        } else {
            (
                rgb(0xf6f8fa),
                rgb(0xd0d7de),
                rgb(0x24292f),
                rgb(0x6e7781),
                rgb(0xeaf0f6),
                rgb(0x0969da),
                rgb(0xffffff),
            )
        };

        let count_label = if search.query.query.is_empty() {
            "Find…".to_owned()
        } else if search.matches.is_empty() {
            "No results".to_owned()
        } else {
            format!(
                "{} / {}",
                search.active_match.map(|i| i + 1).unwrap_or(1),
                search.matches.len()
            )
        };

        let host_case = self.host.clone();
        let host_word = self.host.clone();
        let host_prev = self.host.clone();
        let host_next = self.host.clone();
        let host_rep = self.host.clone();
        let host_all = self.host.clone();
        let host_close = self.host.clone();

        let find_box = self.find_input.as_ref().unwrap();
        let rep_box = self.replace_input.as_ref().unwrap();

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(6.0))
            .bg(bar_bg)
            .border_b_1()
            .border_color(border)
            .text_size(px(12.0))
            .text_color(fg)
            // Keep all unhandled shortcuts and IME events inside the search panel so they
            // never bubble up into the parent host `EditorView`.
            .on_key_down(|_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().text_color(muted).child("Find:"))
                    .child(
                        Editor::new(find_box)
                            .w(px(170.0))
                            .h(px(26.0))
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(border),
                    )
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .bg(if search.query.case_sensitive {
                                active_bg
                            } else {
                                btn_bg
                            })
                            .text_color(if search.query.case_sensitive {
                                active_fg
                            } else {
                                fg
                            })
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                cx.stop_propagation();
                                host_case.update(cx, |v, cx| {
                                    let _ = v.dispatch(
                                        TransactionSpec::new().effect(ToggleCaseSensitive),
                                        cx,
                                    );
                                });
                            })
                            .child("Aa"),
                    )
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .bg(if search.query.whole_word {
                                active_bg
                            } else {
                                btn_bg
                            })
                            .text_color(if search.query.whole_word {
                                active_fg
                            } else {
                                fg
                            })
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                cx.stop_propagation();
                                host_word.update(cx, |v, cx| {
                                    let _ = v.dispatch(
                                        TransactionSpec::new().effect(ToggleWholeWord),
                                        cx,
                                    );
                                });
                            })
                            .child("W"),
                    )
                    .child(
                        div()
                            .px(px(7.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .bg(btn_bg)
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                cx.stop_propagation();
                                host_prev.update(cx, |v, cx| {
                                    if let Some(spec) = find_previous_spec(v.state()) {
                                        let _ = v.dispatch(spec, cx);
                                    }
                                });
                            })
                            .child("↑"),
                    )
                    .child(
                        div()
                            .px(px(7.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .bg(btn_bg)
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                cx.stop_propagation();
                                host_next.update(cx, |v, cx| {
                                    if let Some(spec) = find_next_spec(v.state()) {
                                        let _ = v.dispatch(spec, cx);
                                    }
                                });
                            })
                            .child("↓"),
                    )
                    .child(div().min_w(px(64.0)).text_color(muted).child(count_label))
                    .child(div().text_color(muted).child("Replace:"))
                    .child(
                        Editor::new(rep_box)
                            .w(px(140.0))
                            .h(px(26.0))
                            .rounded(px(5.0))
                            .border_1()
                            .border_color(border),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .bg(btn_bg)
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                cx.stop_propagation();
                                host_rep.update(cx, |v, cx| {
                                    if let Some(spec) = replace_next_spec(v.state()) {
                                        let _ = v.dispatch(spec, cx);
                                    }
                                });
                            })
                            .child("Replace"),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .bg(btn_bg)
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                cx.stop_propagation();
                                host_all.update(cx, |v, cx| {
                                    if let Some(spec) = replace_all_spec(v.state()) {
                                        let _ = v.dispatch(spec, cx);
                                    }
                                });
                            })
                            .child("All"),
                    ),
            )
            .child(
                div()
                    .px(px(7.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(btn_bg)
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        let fh = host_close.read(cx).focus_handle().clone();
                        window.focus(&fh, cx);
                        host_close.update(cx, |v, cx| {
                            let _ = v.dispatch(TransactionSpec::new().effect(CloseSearch), cx);
                        });
                    })
                    .child("×"),
            )
    }
}

struct SearchPanelPlugin {
    open: bool,
    bar: Entity<SearchBarView>,
}

impl SearchPanelPlugin {
    fn new(state: &EditorState, cx: &mut Context<EditorView>) -> Self {
        let host = cx.entity();
        let open = state.try_field::<SearchField>().is_some_and(|s| s.open);
        let bar = cx.new(|_| SearchBarView::new(host));
        Self { open, bar }
    }
}

fn search_decorations_for_viewport(
    search_state: &SearchState,
    viewport: Viewport,
) -> Option<RangeSet<Decoration>> {
    if !search_state.open || search_state.matches.is_empty() {
        return None;
    }
    let match_bg = rgba(0xf9e2af44).into();
    let active_bg = rgba(0xfab38788).into();
    let has_viewport = viewport.to > viewport.from;
    let start_idx = if has_viewport {
        search_state
            .matches
            .partition_point(|m| m.end < viewport.from)
    } else {
        0
    };
    let mut entries = Vec::new();
    for (rel_idx, r) in search_state.matches[start_idx..].iter().enumerate() {
        if has_viewport && r.start > viewport.to {
            break;
        }
        let idx = start_idx + rel_idx;
        let bg = if search_state.active_match == Some(idx) {
            active_bg
        } else {
            match_bg
        };
        entries.push(RangeEntry::new(
            r.start,
            r.end,
            Decoration::Mark(MarkStyle::default().with_background(bg)),
        ));
    }
    if entries.is_empty() {
        None
    } else {
        Some(RangeSet::of(entries))
    }
}

impl ViewPlugin for SearchPanelPlugin {
    fn update(&mut self, update: &ViewUpdate, _viewport: Viewport, cx: &mut Context<EditorView>) {
        let now_open = update
            .state
            .try_field::<SearchField>()
            .is_some_and(|s| s.open);
        let opened_effect = update
            .transaction
            .effects_of::<OpenSearch>()
            .next()
            .map(|e| e.0.clone());

        self.open = now_open;
        if now_open {
            let should_focus = opened_effect.is_some();
            let seed = opened_effect.flatten();
            self.bar.update(cx, |bar, cx| {
                if should_focus {
                    bar.pending_focus = true;
                }
                if let Some(s) = seed {
                    bar.pending_seed = Some(s);
                }
                cx.notify();
            });
        }
    }

    fn decorations(
        &self,
        state: &EditorState,
        viewport: Viewport,
        _is_focused: bool,
    ) -> Option<RangeSet<Decoration>> {
        let search_state = state.try_field::<SearchField>()?;
        search_decorations_for_viewport(search_state, viewport)
    }

    fn panel(&self) -> Option<(PanelPosition, AnyElement)> {
        if self.open {
            Some((PanelPosition::Top, self.bar.clone().into_any_element()))
        } else {
            None
        }
    }
}

/// Complete Find & Replace + multi-cursor `Mod-d` search extension:
/// - [`SearchField`] tracking open state, query, and sorted match ranges
/// - Docked interactive `SearchBarView` and viewport-sliced match highlights via [`ViewPlugin`]
/// - [`search_keymap()`] (`Mod-f`, `Mod-g`, `Mod-Shift-g`, `Mod-d`, `Escape`)
pub fn search() -> Extension {
    (
        StateFieldExt::new(SearchField),
        view_plugin(SearchPanelPlugin::new),
        search_keymap(),
    )
        .into_extension()
}

// ---------------------------------------------------------------------------
// `highlight_selection_matches()` ViewPlugin
// ---------------------------------------------------------------------------

struct SelectionMatchesPlugin;

impl ViewPlugin for SelectionMatchesPlugin {
    fn decorations(
        &self,
        state: &EditorState,
        viewport: Viewport,
        is_focused: bool,
    ) -> Option<RangeSet<Decoration>> {
        if !is_focused || state.selection().ranges().len() != 1 {
            return None;
        }
        let main = state.selection().main();
        if main.is_empty() {
            return None;
        }
        let sel_range = main.as_range();
        let doc = state.doc();
        let needle = doc.slice_str(sel_range.clone()).into_owned();
        if needle.len() < 2
            || needle.len() > 120
            || needle.contains('\n')
            || needle.trim().is_empty()
        {
            return None;
        }

        let whole_word = needle.chars().all(is_word_char);
        let query = SearchQuery::new(needle.clone())
            .case_sensitive(true)
            .whole_word(whole_word);

        let has_viewport = viewport.to > viewport.from;
        let matches = if has_viewport {
            // Slice only the visible viewport (+ small padding for whole-word boundary checks)
            // instead of allocating and scanning the entire document on every frame.
            let pad = needle.len() + 8;
            let slice_from = doc.floor_char_boundary(viewport.from.saturating_sub(pad));
            let mut slice_to = (viewport.to + pad).min(doc.len_bytes());
            while slice_to < doc.len_bytes() && !doc.is_char_boundary(slice_to) {
                slice_to += 1;
            }
            let slice = doc.slice_str(slice_from..slice_to);
            find_matches_in_str(&slice, slice_from, &query)
        } else {
            find_all_matches(doc, &query)
        };

        let is_dark = state.facet::<ThemeFacet>().background.l < 0.5;
        let bg = if is_dark {
            rgba(0x94e2d52c).into()
        } else {
            rgba(0x0969da1e).into()
        };

        let mut entries = Vec::new();
        for m in matches {
            if m == sel_range {
                continue;
            }
            if has_viewport && (m.end < viewport.from || m.start > viewport.to) {
                continue;
            }
            entries.push(RangeEntry::new(
                m.start,
                m.end,
                Decoration::Mark(MarkStyle::default().with_background(bg)),
            ));
        }

        if entries.is_empty() {
            None
        } else {
            Some(RangeSet::of(entries))
        }
    }
}

/// Highlights all other occurrences of the currently selected word/text inside the
/// visible viewport (mirroring CodeMirror 6's `highlightSelectionMatches`).
pub fn highlight_selection_matches() -> Extension {
    view_plugin(|_, _| SelectionMatchesPlugin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_matches_case_insensitive_case_sensitive_and_whole_word() {
        let doc = Text::from("Hello hello helloworld HELLO!");
        assert_eq!(
            find_all_matches(&doc, &SearchQuery::new("hello")),
            vec![0..5, 6..11, 12..17, 23..28]
        );
        assert_eq!(
            find_all_matches(&doc, &SearchQuery::new("hello").case_sensitive(true)),
            vec![6..11, 12..17]
        );
        assert_eq!(
            find_all_matches(&doc, &SearchQuery::new("hello").whole_word(true)),
            vec![0..5, 6..11, 23..28]
        );
    }

    #[test]
    fn find_next_prev_and_replace_all_work_atomically() {
        let state = EditorState::create("foo bar foo baz foo", search());
        let state = state
            .update(
                TransactionSpec::new()
                    .effect(OpenSearch(Some("foo".into())))
                    .effect(SetSearchQuery(SearchQuery::new("foo").with_replace("qux"))),
            )
            .unwrap()
            .into_state();

        assert_eq!(
            state.field::<SearchField>().matches,
            vec![0..3, 8..11, 16..19]
        );
        // Match decorations should be viewport-sliced cleanly via SearchPanelPlugin!
        let all_decs =
            search_decorations_for_viewport(state.field::<SearchField>(), Viewport::default())
                .unwrap();
        assert_eq!(all_decs.len(), 3);
        let sliced = search_decorations_for_viewport(
            state.field::<SearchField>(),
            Viewport {
                from: 7,
                to: 12,
                first_line: 0,
                last_line_excl: 1,
            },
        )
        .unwrap();
        assert_eq!(sliced.len(), 1);

        // Next match moves 0..3 -> 8..11 -> 16..19 -> wraps to 0..3
        let state = state
            .update(find_next_spec(&state).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(state.selection().main().as_range(), 0..3);
        let state = state
            .update(find_next_spec(&state).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(state.selection().main().as_range(), 8..11);
        let state = state
            .update(find_previous_spec(&state).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(state.selection().main().as_range(), 0..3);

        // Replace All replaces every match in one transaction!
        let state = state
            .update(replace_all_spec(&state).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(state.doc().to_string(), "qux bar qux baz qux");
        assert!(state.field::<SearchField>().matches.is_empty());
    }

    #[test]
    fn select_next_occurrence_builds_multi_cursor_selection() {
        let state = EditorState::create("let alpha = alpha + alpha;", search());
        // Cursor inside first `alpha` (empty selection) -> selects `alpha` (4..9)
        let state = state
            .update(TransactionSpec::new().cursor(6))
            .unwrap()
            .into_state();
        let state = state
            .update(select_next_occurrence_spec(&state).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(state.selection().ranges().len(), 1);
        assert_eq!(state.selection().main().as_range(), 4..9);

        // Second Mod-d adds second `alpha` (12..17)
        let state = state
            .update(select_next_occurrence_spec(&state).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(state.selection().ranges().len(), 2);
        assert_eq!(state.selection().ranges()[1].as_range(), 12..17);

        // Third Mod-d adds third `alpha` (20..25)
        let state = state
            .update(select_next_occurrence_spec(&state).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(state.selection().ranges().len(), 3);
        assert_eq!(state.selection().ranges()[2].as_range(), 20..25);

        // Fourth Mod-d returns None (all occurrences already selected!)
        assert!(select_next_occurrence_spec(&state).is_none());
    }
}
