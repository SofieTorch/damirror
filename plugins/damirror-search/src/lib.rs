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
use std::sync::Arc;

/// Maximum matches retained in [`SearchState::matches`] so searching for a common token
/// (e.g. `" "` or `"a"`) in a 200 MB file never allocates gigabytes of match ranges.
pub const MAX_SEARCH_MATCHES: usize = 10_000;

/// Streaming window size (bytes) when scanning large ropes in `find_all_matches` and
/// `select_next_occurrence_spec` (keeps peak scratch memory bounded to ~256 KB even on 500 MB files).
const SEARCH_WINDOW_BYTES: usize = 256 * 1024;

/// Maximum viewport byte slice scanned by `highlight_selection_matches` (protects against
/// multi-megabyte single-line minified files).
const MAX_SELECTION_HIGHLIGHT_VIEWPORT_BYTES: usize = 64 * 1024;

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
    /// `true` if the document contained more than [`MAX_SEARCH_MATCHES`] matches and
    /// `matches` was capped to keep search instant and memory-bounded.
    pub truncated: bool,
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

    fn update(&self, value: SearchState, tr: &Transaction) -> SearchState {
        self.update_ref(&value, tr).unwrap_or(value)
    }

    fn update_ref(&self, value: &SearchState, tr: &Transaction) -> Option<SearchState> {
        let open_eff = tr.effects_of::<OpenSearch>().next();
        let close_eff = tr.effects_of::<CloseSearch>().next().is_some();
        let set_q_eff = tr.effects_of::<SetSearchQuery>().next();
        let toggle_case = tr.effects_of::<ToggleCaseSensitive>().next().is_some();
        let toggle_word = tr.effects_of::<ToggleWholeWord>().next().is_some();
        let has_effect =
            open_eff.is_some() || close_eff || set_q_eff.is_some() || toggle_case || toggle_word;

        // Zero-copy fast path when search is closed (99% of editing) or nothing relevant changed.
        if !value.open && !has_effect {
            return None;
        }
        if value.open && !has_effect && !tr.doc_changed() && !tr.selection_changed() {
            return None;
        }

        if close_eff {
            if !value.open && value.matches.is_empty() && value.active_match.is_none() {
                return None;
            }
            let mut next = value.clone();
            next.open = false;
            next.matches.clear();
            next.active_match = None;
            next.truncated = false;
            return Some(next);
        }

        let mut next = value.clone();
        let mut query_dirty = false;
        let doc_changed = tr.doc_changed();

        if let Some(OpenSearch(seed)) = open_eff {
            next.open = true;
            if let Some(q) = seed
                && !q.is_empty()
            {
                next.query.query = q.clone();
                query_dirty = true;
            } else if next.matches.is_empty() && !next.query.query.is_empty() {
                query_dirty = true;
            }
        }

        if let Some(SetSearchQuery(q)) = set_q_eff
            && next.query != *q
        {
            next.query = q.clone();
            query_dirty = true;
        }

        if toggle_case {
            next.query.case_sensitive = !next.query.case_sensitive;
            query_dirty = true;
        }

        if toggle_word {
            next.query.whole_word = !next.query.whole_word;
            query_dirty = true;
        }

        if next.open && (query_dirty || doc_changed) {
            let new_doc = tr.new_doc();
            let used_incremental = !query_dirty
                && doc_changed
                && new_doc.len_bytes() > SEARCH_WINDOW_BYTES
                && !next.query.query.is_empty()
                && update_matches_incrementally(
                    tr.start_state().doc(),
                    new_doc,
                    tr.changes(),
                    &next.query,
                    &mut next.matches,
                    &mut next.truncated,
                );
            if !used_incremental {
                let (matches, truncated) =
                    find_matches_in_doc_capped(new_doc, &next.query, MAX_SEARCH_MATCHES);
                next.matches = matches;
                next.truncated = truncated;
            }
        }

        if next.open && !next.matches.is_empty() {
            let main = tr.new_selection().main();
            let sel_range = main.as_range();
            let exact_idx = next
                .matches
                .binary_search_by_key(&sel_range.start, |m| m.start)
                .ok()
                .filter(|&i| next.matches[i] == sel_range);
            next.active_match = exact_idx.or_else(|| {
                let idx = next.matches.partition_point(|m| m.start < main.head);
                if idx < next.matches.len() {
                    Some(idx)
                } else {
                    Some(0)
                }
            });
        } else {
            next.active_match = None;
        }

        Some(next)
    }
}

/// Builds a KMP prefix table for strictly `O(N + M)` ASCII case-insensitive search
/// (eliminates `O(N * M)` worst-case backtracking on repetitive inputs like `"aaa...ab"`).
fn build_kmp_table(pat: &[u8]) -> Vec<usize> {
    let mut lps = vec![0usize; pat.len()];
    let mut len = 0usize;
    let mut i = 1usize;
    while i < pat.len() {
        if pat[i] == pat[len] {
            len += 1;
            lps[i] = len;
            i += 1;
        } else if len > 0 {
            len = lps[len - 1];
        } else {
            lps[i] = 0;
            i += 1;
        }
    }
    lps
}

/// Finds up to `max_matches` non-overlapping UTF-8 byte ranges matching `query` inside `hay`,
/// shifting every returned range by `base_offset`. Uses a whole-word checker closure so
/// streaming rope searches can verify exact document boundaries across chunk edges.
/// Returns `(matches, hit_cap)` with zero `Vec<(usize, char)>` allocations even for Unicode.
fn find_matches_in_str_capped(
    hay: &str,
    base_offset: usize,
    query: &SearchQuery,
    max_matches: usize,
    mut whole_word_ok: impl FnMut(usize, usize) -> bool,
) -> (Vec<Range<usize>>, bool) {
    if query.query.is_empty() || max_matches == 0 {
        return (Vec::new(), false);
    }
    let mut matches = Vec::new();
    let mut truncated = false;

    if query.case_sensitive {
        let needle = &query.query;
        let mut offset = 0usize;
        while let Some(rel) = hay[offset..].find(needle) {
            let start = offset + rel;
            let end = start + needle.len();
            if !query.whole_word || whole_word_ok(start, end) {
                if matches.len() >= max_matches {
                    truncated = true;
                    break;
                }
                matches.push((base_offset + start)..(base_offset + end));
                offset = end;
            } else {
                let step = hay[start..].chars().next().map_or(1, char::len_utf8);
                offset = start + step;
            }
        }
    } else if query.query.is_ascii() {
        // Strictly O(N + M) KMP ASCII case-insensitive search directly over UTF-8 bytes.
        let needle_lower: Vec<u8> = query
            .query
            .bytes()
            .map(|b| b.to_ascii_lowercase())
            .collect();
        let nlen = needle_lower.len();
        let lps = build_kmp_table(&needle_lower);
        let hbytes = hay.as_bytes();
        let mut i = 0usize;
        let mut j = 0usize;
        while i < hbytes.len() {
            let hb = hbytes[i].to_ascii_lowercase();
            if hb == needle_lower[j] {
                i += 1;
                j += 1;
                if j == nlen {
                    let start = i - nlen;
                    let end = i;
                    if !query.whole_word || whole_word_ok(start, end) {
                        if matches.len() >= max_matches {
                            truncated = true;
                            break;
                        }
                        matches.push((base_offset + start)..(base_offset + end));
                        j = 0;
                    } else {
                        j = lps[j - 1];
                    }
                }
            } else if j > 0 {
                j = lps[j - 1];
            } else {
                i += 1;
            }
        }
    } else {
        // Streaming Unicode case-insensitive scan directly over `hay.char_indices()` with
        // ZERO `Vec<(usize, char)>` allocation (saves gigabytes on large non-ASCII documents).
        let needle_chars: Vec<char> = query.query.chars().flat_map(char::to_lowercase).collect();
        if needle_chars.is_empty() {
            return (Vec::new(), false);
        }
        let first_needle = needle_chars[0];
        let first_ascii = if first_needle.is_ascii() {
            let lo = first_needle as u8;
            Some((lo, lo.to_ascii_uppercase()))
        } else {
            None
        };
        let hbytes = hay.as_bytes();
        let mut pos = 0usize;
        let len = hbytes.len();
        while pos < len {
            let b = hbytes[pos];
            // Fast raw-byte skip over non-matching ASCII bytes (avoids `char::to_lowercase`
            // Unicode table lookups on 99%+ of a 50+ MB document!).
            if b < 0x80 {
                match first_ascii {
                    Some((lo, hi)) if b == lo || b == hi => {}
                    _ => {
                        pos += 1;
                        continue;
                    }
                }
            }
            let Some(ch) = hay[pos..].chars().next() else {
                break;
            };
            let ch_len = ch.len_utf8();
            let first_lc = if b < 0x80 {
                Some((b.to_ascii_lowercase()) as char)
            } else {
                ch.to_lowercase().next()
            };
            if first_lc == Some(first_needle) {
                let mut matched_idx = 0usize;
                let mut end_byte = pos;
                let mut ok = true;
                let mut iter = hay[pos..].char_indices();
                while matched_idx < needle_chars.len() {
                    let Some((rel, c)) = iter.next() else {
                        ok = false;
                        break;
                    };
                    let mut matched_here = true;
                    for lc in c.to_lowercase() {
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
                    end_byte = pos + rel + c.len_utf8();
                }

                if ok && (!query.whole_word || whole_word_ok(pos, end_byte)) {
                    if matches.len() >= max_matches {
                        truncated = true;
                        break;
                    }
                    matches.push((base_offset + pos)..(base_offset + end_byte));
                    pos = end_byte.max(pos + ch_len);
                    continue;
                }
            }
            pos += ch_len;
        }
    }

    (matches, truncated)
}

#[inline]
fn prev_char_before_in_doc(doc: &Text, byte_pos: usize) -> Option<char> {
    if byte_pos == 0 {
        return None;
    }
    let (chunk, chunk_start, _, _) = doc.rope().chunk_at_byte(byte_pos - 1);
    let rel = (byte_pos - chunk_start).min(chunk.len());
    chunk[..rel].chars().next_back()
}

#[inline]
fn next_char_at_in_doc(doc: &Text, byte_pos: usize) -> Option<char> {
    if byte_pos >= doc.len_bytes() {
        return None;
    }
    let (chunk, chunk_start, _, _) = doc.rope().chunk_at_byte(byte_pos);
    chunk[byte_pos - chunk_start..].chars().next()
}

#[inline]
fn is_whole_word_in_doc(doc: &Text, abs_start: usize, abs_end: usize) -> bool {
    let before_ok = prev_char_before_in_doc(doc, abs_start).is_none_or(|c| !is_word_char(c));
    let after_ok = next_char_at_in_doc(doc, abs_end).is_none_or(|c| !is_word_char(c));
    before_ok && after_ok
}

/// Incrementally updates `matches` in `O(dirty_window + M)` when typing/editing inside a
/// large document (`> SEARCH_WINDOW_BYTES`) with the search bar open, avoiding a full 100 MB
/// rescan on every keystroke. Returns `false` if the edit span itself exceeds
/// `SEARCH_WINDOW_BYTES` (falling back to a full capped scan).
fn update_matches_incrementally(
    old_doc: &Text,
    new_doc: &Text,
    changes: &damirror_state::ChangeSet,
    query: &SearchQuery,
    matches: &mut Vec<Range<usize>>,
    truncated: &mut bool,
) -> bool {
    let mut min_from_a = usize::MAX;
    let mut max_to_a = 0usize;
    let mut min_from_b = usize::MAX;
    let mut max_to_b = 0usize;
    let mut any = false;
    changes.iter_changes(|from_a, to_a, from_b, to_b, _| {
        any = true;
        min_from_a = min_from_a.min(from_a);
        max_to_a = max_to_a.max(to_a);
        min_from_b = min_from_b.min(from_b);
        max_to_b = max_to_b.max(to_b);
    });
    if !any {
        return true;
    }

    let pad = query.query.len().saturating_mul(4).saturating_add(16);
    if max_to_b.saturating_sub(min_from_b) > SEARCH_WINDOW_BYTES
        || max_to_a.saturating_sub(min_from_a) > SEARCH_WINDOW_BYTES
    {
        return false;
    }

    let old_len = old_doc.len_bytes();
    let new_len = new_doc.len_bytes();
    let delta = new_len as isize - old_len as isize;

    // Expand the dirty window so no existing match straddles either boundary and whole-word
    // boundaries around the edit are safely re-evaluated.
    let mut old_dirty_start = min_from_a.saturating_sub(pad);
    let mut old_dirty_end = max_to_a.saturating_add(pad).min(old_len);

    // If `old_dirty_start` lands inside an existing match, pull it back to that match's start.
    let mut prefix_count = matches.partition_point(|m| m.end <= old_dirty_start);
    if prefix_count < matches.len() && matches[prefix_count].start < old_dirty_start {
        old_dirty_start = matches[prefix_count].start;
        prefix_count = matches.partition_point(|m| m.end <= old_dirty_start);
    }

    // If an old match before `suffix_start` extends past `old_dirty_end`, push `old_dirty_end`
    // forward to that match's end so we never split a match in half.
    let mut suffix_start = matches.partition_point(|m| m.start < old_dirty_end);
    if suffix_start > prefix_count && matches[suffix_start - 1].end > old_dirty_end {
        old_dirty_end = matches[suffix_start - 1].end.min(old_len);
        suffix_start = matches.partition_point(|m| m.start < old_dirty_end);
    }

    // Map the untouched outer boundaries directly into `new_doc`:
    // bytes strictly before `min_from_a` didn't shift; bytes at/after `max_to_a` shifted by `delta`.
    let scan_start = new_doc.floor_char_boundary(old_dirty_start.min(new_len));
    let raw_scan_end =
        (old_dirty_end as isize + delta).clamp(scan_start as isize, new_len as isize) as usize;
    let scan_end = new_doc.floor_char_boundary(raw_scan_end);
    if scan_end.saturating_sub(scan_start) > SEARCH_WINDOW_BYTES + pad * 2 {
        return false;
    }

    // If `truncated` was true and the edit happened strictly after the last stored match,
    // none of the stored prefix matches changed.
    if *truncated
        && let Some(last) = matches.last()
        && old_dirty_start >= last.end
    {
        return true;
    }

    let local_matches = if scan_start < scan_end {
        let hay = new_doc.slice_str(scan_start..scan_end);
        let (found, _) = find_matches_in_str_capped(
            &hay,
            scan_start,
            query,
            MAX_SEARCH_MATCHES.saturating_add(1),
            |s, e| is_whole_word_in_doc(new_doc, scan_start + s, scan_start + e),
        );
        found
    } else {
        Vec::new()
    };

    let suffix_len = matches.len().saturating_sub(suffix_start);
    let total_est = prefix_count + local_matches.len() + suffix_len;
    let mut next_matches = Vec::with_capacity(total_est.min(MAX_SEARCH_MATCHES));
    let mut hit_cap = *truncated;

    for m in &matches[..prefix_count] {
        if next_matches.len() >= MAX_SEARCH_MATCHES {
            hit_cap = true;
            break;
        }
        next_matches.push(m.clone());
    }
    for m in local_matches {
        if next_matches.len() >= MAX_SEARCH_MATCHES {
            hit_cap = true;
            break;
        }
        next_matches.push(m);
    }
    for m in &matches[suffix_start..] {
        if next_matches.len() >= MAX_SEARCH_MATCHES {
            hit_cap = true;
            break;
        }
        let s = (m.start as isize + delta).max(0) as usize;
        let e = (m.end as isize + delta).max(s as isize) as usize;
        next_matches.push(s..e);
    }

    *matches = next_matches;
    *truncated = hit_cap;
    true
}

/// Streams `doc` in bounded ~256 KB windows (never calling `doc.to_string()` on 200 MB files),
/// collecting up to `max_matches` non-overlapping matches.
fn find_matches_in_doc_capped(
    doc: &Text,
    query: &SearchQuery,
    max_matches: usize,
) -> (Vec<Range<usize>>, bool) {
    let doc_len = doc.len_bytes();
    if query.query.is_empty() || doc_len == 0 || max_matches == 0 {
        return (Vec::new(), false);
    }

    // Small-document fast path: single slice avoids window overlap bookkeeping.
    if doc_len <= SEARCH_WINDOW_BYTES {
        let hay = doc.slice_str(0..doc_len);
        return find_matches_in_str_capped(&hay, 0, query, max_matches, |s, e| {
            is_whole_word(&hay, s, e)
        });
    }

    // Overlap enough bytes to catch any match crossing a window boundary (accounting for
    // Unicode case-folding length differences, e.g. `İ` <-> `i\u{307}` or `ß`).
    let overlap = query.query.len().saturating_mul(4).saturating_add(16);
    let mut matches: Vec<Range<usize>> = Vec::new();
    let mut truncated = false;
    let mut win_start = 0usize;
    let mut min_next_start = 0usize;

    while win_start < doc_len {
        let raw_end = win_start
            .saturating_add(SEARCH_WINDOW_BYTES)
            .saturating_add(overlap)
            .min(doc_len);
        let win_end = if raw_end >= doc_len {
            doc_len
        } else {
            doc.floor_char_boundary(raw_end)
        };
        if win_end <= win_start {
            break;
        }

        let hay = doc.slice_str(win_start..win_end);
        let remaining = max_matches.saturating_sub(matches.len());
        let (chunk_matches, chunk_trunc) = find_matches_in_str_capped(
            &hay,
            win_start,
            query,
            remaining.saturating_add(1),
            |s, e| is_whole_word_in_doc(doc, win_start + s, win_start + e),
        );

        for m in chunk_matches {
            if m.start < min_next_start {
                continue;
            }
            if matches.len() >= max_matches {
                truncated = true;
                break;
            }
            min_next_start = m.end;
            matches.push(m);
        }
        if truncated || chunk_trunc && matches.len() >= max_matches {
            truncated = true;
            break;
        }
        if win_end >= doc_len {
            break;
        }

        let next_start = doc.floor_char_boundary(
            win_start
                .saturating_add(SEARCH_WINDOW_BYTES)
                .max(min_next_start),
        );
        if next_start <= win_start {
            win_start = doc.next_grapheme(win_start);
        } else {
            win_start = next_start;
        }
    }

    (matches, truncated)
}

/// Finds non-overlapping UTF-8 byte ranges matching `query` in `doc` (capped at
/// [`MAX_SEARCH_MATCHES`] to stay fast and memory-safe on multi-hundred-megabyte files).
pub fn find_all_matches(doc: &Text, query: &SearchQuery) -> Vec<Range<usize>> {
    find_matches_in_doc_capped(doc, query, MAX_SEARCH_MATCHES).0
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

/// Builds a [`TransactionSpec`] selecting the next match (wrapping around EOF) in `O(log M)`.
pub fn find_next_spec(state: &EditorState) -> Option<TransactionSpec> {
    let search = state.try_field::<SearchField>()?;
    if search.matches.is_empty() {
        return None;
    }
    let cur_to = state.selection().main().to();
    let idx = search.matches.partition_point(|m| m.start < cur_to);
    let target = search.matches.get(idx).unwrap_or(&search.matches[0]);
    Some(
        TransactionSpec::new()
            .selection(EditorSelection::single(target.start, target.end))
            .user_event(UserEvent::select())
            .scroll_into_view(true),
    )
}

/// Builds a [`TransactionSpec`] selecting the previous match (wrapping around BOF) in `O(log M)`.
pub fn find_previous_spec(state: &EditorState) -> Option<TransactionSpec> {
    let search = state.try_field::<SearchField>()?;
    if search.matches.is_empty() {
        return None;
    }
    let cur_from = state.selection().main().from();
    let idx = search.matches.partition_point(|m| m.end <= cur_from);
    let target = if idx > 0 {
        &search.matches[idx - 1]
    } else {
        search.matches.last()?
    };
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
    if let Ok(idx) = search
        .matches
        .binary_search_by_key(&main_range.start, |m| m.start)
        && search.matches[idx] == main_range
    {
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
    let rep: Arc<str> = Arc::from(search.query.replace.as_str());
    let changes: Vec<ChangeSpec> = search
        .matches
        .iter()
        .map(|m| ChangeSpec::replace(m.clone(), Arc::clone(&rep)))
        .collect();
    Some(
        TransactionSpec::new()
            .changes(changes)
            .user_event(UserEvent::new_static("input.replace"))
            .scroll_into_view(true),
    )
}

/// Streams through `doc` within `[from, to)` returning the first case-sensitive match of
/// `needle` that is not already present in sorted `existing_ranges` (zero full-doc copy!).
fn find_first_unselected_in_range(
    doc: &Text,
    needle: &str,
    from: usize,
    to: usize,
    existing_ranges: &[Range<usize>],
) -> Option<Range<usize>> {
    let nlen = needle.len();
    if nlen == 0 || from >= to || to.saturating_sub(from) < nlen {
        return None;
    }
    let overlap = nlen.saturating_sub(1);
    let mut win_start = doc.floor_char_boundary(from);
    let limit = doc.floor_char_boundary(to.min(doc.len_bytes()));

    while win_start < limit {
        let raw_end = win_start
            .saturating_add(SEARCH_WINDOW_BYTES)
            .saturating_add(overlap)
            .min(limit);
        let win_end = if raw_end >= limit {
            limit
        } else {
            doc.floor_char_boundary(raw_end)
        };
        if win_end <= win_start {
            break;
        }
        let hay = doc.slice_str(win_start..win_end);
        let mut off = 0usize;
        while let Some(rel) = hay[off..].find(needle) {
            let abs_start = win_start + off + rel;
            let abs_end = abs_start + nlen;
            if abs_start >= from && abs_end <= limit {
                let already = existing_ranges
                    .binary_search_by_key(&abs_start, |r| r.start)
                    .ok()
                    .is_some_and(|idx| existing_ranges[idx].end == abs_end);
                if !already {
                    return Some(abs_start..abs_end);
                }
            }
            off = off + rel + nlen;
        }
        if win_end >= limit {
            break;
        }
        let next_start = doc.floor_char_boundary(win_start.saturating_add(SEARCH_WINDOW_BYTES));
        if next_start <= win_start {
            break;
        }
        win_start = next_start;
    }
    None
}

/// Multi-cursor **Select Next Occurrence** (`Mod-d` / `Cmd-d` / `Ctrl-d`):
/// - If the main selection is empty, selects the word under the cursor.
/// - Otherwise streams forward from the last selection (wrapping around BOF only if needed)
///   to locate the very next unselected occurrence in `O(distance_to_next_match)` time without
///   scanning or copying the entire document.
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

    let sel_len = main.to().saturating_sub(main.from());
    // Guard against selecting a 200 MB document and pressing `Mod-d`.
    if sel_len == 0 || sel_len > 10_000 {
        return None;
    }
    let needle = doc.slice_str(main.as_range()).into_owned();
    if needle.is_empty() {
        return None;
    }

    let existing: Vec<Range<usize>> = sel.ranges().iter().map(|r| r.as_range()).collect();
    let search_after = sel.ranges().last().map(|r| r.to()).unwrap_or(main.to());
    let doc_len = doc.len_bytes();

    let next_match = find_first_unselected_in_range(doc, &needle, search_after, doc_len, &existing)
        .or_else(|| {
            let wrap_end = search_after.saturating_add(needle.len()).min(doc_len);
            find_first_unselected_in_range(doc, &needle, 0, wrap_end, &existing)
        })?;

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
    let sel_len = main.to().saturating_sub(main.from());
    // Check byte length BEFORE slicing so `Cmd+A` followed by `Cmd+F` never copies 200 MB.
    let seed = if sel_len > 0 && sel_len <= 120 {
        let s = state.doc().slice_str(main.as_range()).into_owned();
        if !s.contains('\n') { Some(s) } else { None }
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
        if !tr.doc_changed() {
            return FilterResult::Allow;
        }
        let mut has_newline = false;
        tr.changes().iter_changes(|_, _, _, _, ins| {
            if ins.as_bytes().iter().any(|&b| b == b'\n' || b == b'\r') {
                has_newline = true;
            }
        });
        if has_newline {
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
        // Borrow `SearchState` without cloning `matches` on every 60fps frame!
        let (query_empty, case_sensitive, whole_word, matches_len, active_match, truncated) =
            match host_state.try_field::<SearchField>() {
                Some(s) => (
                    s.query.query.is_empty(),
                    s.query.case_sensitive,
                    s.query.whole_word,
                    s.matches.len(),
                    s.active_match,
                    s.truncated,
                ),
                None => (true, false, false, 0, None, false),
            };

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

        let count_label = if query_empty {
            "Find…".to_owned()
        } else if matches_len == 0 {
            "No results".to_owned()
        } else if truncated {
            format!(
                "{} / {}+",
                active_match.map(|i| i + 1).unwrap_or(1),
                matches_len
            )
        } else {
            format!(
                "{} / {}",
                active_match.map(|i| i + 1).unwrap_or(1),
                matches_len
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
                            .bg(if case_sensitive { active_bg } else { btn_bg })
                            .text_color(if case_sensitive { active_fg } else { fg })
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
                            .bg(if whole_word { active_bg } else { btn_bg })
                            .text_color(if whole_word { active_fg } else { fg })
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
        let sel_len = sel_range.end.saturating_sub(sel_range.start);
        // Check byte length BEFORE slicing so `Cmd+A` on a 200 MB file never copies 200 MB!
        if !(2..=120).contains(&sel_len) {
            return None;
        }
        let has_viewport = viewport.to > viewport.from;
        if !has_viewport {
            return None;
        }

        let doc = state.doc();
        let needle = doc.slice_str(sel_range.clone()).into_owned();
        if needle.contains('\n') || needle.trim().is_empty() {
            return None;
        }

        let whole_word = needle.chars().all(is_word_char);
        let query = SearchQuery::new(needle.clone())
            .case_sensitive(true)
            .whole_word(whole_word);

        // Slice strictly the bounded visible viewport (+ small padding for whole-word boundary
        // checks) so even a 10 MB single minified line stays O(64 KB) per frame.
        let pad = needle.len() + 8;
        let slice_from = doc.floor_char_boundary(viewport.from.saturating_sub(pad));
        let capped_to = viewport
            .to
            .min(slice_from.saturating_add(MAX_SELECTION_HIGHLIGHT_VIEWPORT_BYTES));
        let mut slice_to = capped_to.saturating_add(pad).min(doc.len_bytes());
        while slice_to < doc.len_bytes() && !doc.is_char_boundary(slice_to) {
            slice_to += 1;
        }
        if slice_from >= slice_to {
            return None;
        }
        let slice = doc.slice_str(slice_from..slice_to);
        let (matches, _) = find_matches_in_str_capped(&slice, slice_from, &query, 500, |s, e| {
            is_whole_word(&slice, s, e)
        });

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

    #[test]
    fn incremental_search_matches_full_scan_on_large_doc_edits() {
        // Build a >300 KB doc exceeding `SEARCH_WINDOW_BYTES` so incremental search activates.
        let mut text = String::with_capacity(320 * 1024);
        for i in 0..8_000 {
            if i % 100 == 0 {
                text.push_str("let needle_word = needle + 1;\n");
            } else {
                text.push_str("let filler_value = 1234567890 + 42;\n");
            }
        }
        let state = EditorState::create(text.as_str(), search());
        let state = state
            .update(
                TransactionSpec::new()
                    .effect(OpenSearch(Some("needle".into())))
                    .effect(SetSearchQuery(SearchQuery::new("needle").whole_word(true))),
            )
            .unwrap()
            .into_state();

        let initial_expected =
            find_all_matches(state.doc(), &SearchQuery::new("needle").whole_word(true));
        assert_eq!(state.field::<SearchField>().matches, initial_expected);

        // 1. Insert a new whole-word `needle` right in the middle of the >300 KB file.
        let mid = state.doc().len_bytes() / 2;
        let mid = state.doc().line_info_at(mid).from;
        let s1 = state
            .update(TransactionSpec::new().insert(mid, "/* needle */ "))
            .unwrap()
            .into_state();
        let expected_1 = find_all_matches(s1.doc(), &SearchQuery::new("needle").whole_word(true));
        assert_eq!(s1.field::<SearchField>().matches, expected_1);

        // 2. Break an existing whole-word match by appending a letter directly onto it.
        let target_end = s1.field::<SearchField>().matches[5].end;
        let s2 = s1
            .update(TransactionSpec::new().insert(target_end, "s"))
            .unwrap()
            .into_state();
        let expected_2 = find_all_matches(s2.doc(), &SearchQuery::new("needle").whole_word(true));
        assert_eq!(s2.field::<SearchField>().matches, expected_2);

        // 3. Delete across an existing match.
        let del_range = s2.field::<SearchField>().matches[10].clone();
        let s3 = s2
            .update(TransactionSpec::new().delete(del_range))
            .unwrap()
            .into_state();
        let expected_3 = find_all_matches(s3.doc(), &SearchQuery::new("needle").whole_word(true));
        assert_eq!(s3.field::<SearchField>().matches, expected_3);
    }
}
