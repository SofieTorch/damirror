//! Bracket matching ([`bracket_matching`]) and auto-closing / skip-over / paired-delete
//! brackets ([`close_brackets`]).

use damirror_state::{
    EditorState, Extension, RangeEntry, RangeSet, Text, TransactionSpec, transaction_extender,
};
use damirror_view::{Decoration, MarkStyle, ThemeFacet, ViewPlugin, Viewport, view_plugin};
use gpui::{UnderlineStyle, px, rgba};

/// Maximum byte window scanned in each direction when searching for a matching bracket.
const MAX_SCAN_BYTES: usize = 16_384;

/// Result of looking for a bracket adjacent to a cursor position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BracketMatch {
    /// Byte offset of the bracket adjacent to the cursor.
    pub pos: usize,
    /// Byte offset of its matching partner, or `None` if unmatched within the scan window.
    pub matched: Option<usize>,
}

/// Finds a bracket (`()`, `[]`, `{}`) immediately before or at `cursor_pos` and locates
/// its matching counterpart (skipping simple double-quoted string literals).
pub fn find_matching_bracket(doc: &Text, cursor_pos: usize) -> Option<BracketMatch> {
    let len = doc.len_bytes();
    if len == 0 {
        return None;
    }
    let pos = doc.floor_char_boundary(cursor_pos.min(len));

    // Prefer the bracket immediately before the cursor (natural right after typing `)`),
    // falling back to the bracket immediately under/after the cursor.
    if pos > 0
        && let Some(ch) = prev_char_before(doc, pos)
        && is_bracket(ch)
    {
        let bracket_pos = pos - ch.len_utf8();
        let matched = scan_partner(doc, bracket_pos, ch);
        return Some(BracketMatch {
            pos: bracket_pos,
            matched,
        });
    }

    if pos < len
        && let Some(ch) = next_char_at(doc, pos)
        && is_bracket(ch)
    {
        let matched = scan_partner(doc, pos, ch);
        return Some(BracketMatch { pos, matched });
    }

    None
}

fn is_bracket(ch: char) -> bool {
    matches!(ch, '(' | ')' | '[' | ']' | '{' | '}')
}

fn matching_pair(ch: char) -> Option<(char, bool)> {
    match ch {
        '(' => Some((')', true)),
        '[' => Some((']', true)),
        '{' => Some(('}', true)),
        ')' => Some(('(', false)),
        ']' => Some(('[', false)),
        '}' => Some(('{', false)),
        _ => None,
    }
}

fn scan_partner(doc: &Text, bracket_pos: usize, ch: char) -> Option<usize> {
    let (partner, forward) = matching_pair(ch)?;
    let open_byte = ch as u8;
    let close_byte = partner as u8;
    let len = doc.len_bytes();

    if forward {
        let end = doc.floor_char_boundary((bracket_pos + 1 + MAX_SCAN_BYTES).min(len));
        let slice = doc.slice_str(bracket_pos + 1..end);
        let bytes = slice.as_bytes();
        let mut depth = 1usize;
        let mut i = 0;
        let mut in_string = false;

        while i < bytes.len() {
            let b = bytes[i];
            if in_string {
                if b == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if b == b'"' || b == b'\n' {
                    in_string = false;
                }
                i += 1;
                continue;
            }
            if b == b'"' {
                in_string = true;
            } else if b == open_byte {
                depth += 1;
            } else if b == close_byte {
                depth -= 1;
                if depth == 0 {
                    return Some(bracket_pos + 1 + i);
                }
            }
            i += 1;
        }
        None
    } else {
        let start = doc.floor_char_boundary(bracket_pos.saturating_sub(MAX_SCAN_BYTES));
        let slice = doc.slice_str(start..bracket_pos);
        let bytes = slice.as_bytes();
        let mut depth = 1usize;
        let mut i = bytes.len();
        let mut in_string = false;

        while i > 0 {
            i -= 1;
            let b = bytes[i];
            if in_string {
                if (b == b'"' && !is_escaped(bytes, i)) || b == b'\n' {
                    in_string = false;
                }
                continue;
            }
            if b == b'"' && !is_escaped(bytes, i) {
                in_string = true;
            } else if b == open_byte {
                depth += 1;
            } else if b == close_byte {
                depth -= 1;
                if depth == 0 {
                    return Some(start + i);
                }
            }
        }
        None
    }
}

fn is_escaped(bytes: &[u8], idx: usize) -> bool {
    let mut backslashes = 0usize;
    let mut j = idx;
    while j > 0 && bytes[j - 1] == b'\\' {
        backslashes += 1;
        j -= 1;
    }
    backslashes % 2 == 1
}

fn next_char_at(doc: &Text, pos: usize) -> Option<char> {
    let len = doc.len_bytes();
    if pos >= len {
        return None;
    }
    let pos = doc.floor_char_boundary(pos);
    let (chunk, chunk_start, _, _) = doc.rope().chunk_at_byte(pos);
    chunk[pos - chunk_start..].chars().next()
}

fn prev_char_before(doc: &Text, pos: usize) -> Option<char> {
    if pos == 0 {
        return None;
    }
    let pos = doc.floor_char_boundary(pos.min(doc.len_bytes()));
    if pos == 0 {
        return None;
    }
    let (chunk, chunk_start, _, _) = doc.rope().chunk_at_byte(pos - 1);
    let rel_end = (pos - chunk_start).min(chunk.len());
    chunk[..rel_end].chars().next_back()
}

// ---------------------------------------------------------------------------
// `bracket_matching()` ViewPlugin
// ---------------------------------------------------------------------------

struct BracketMatchingPlugin;

impl ViewPlugin for BracketMatchingPlugin {
    fn decorations(
        &self,
        state: &EditorState,
        _viewport: Viewport,
        is_focused: bool,
    ) -> Option<RangeSet<Decoration>> {
        if !is_focused {
            return None;
        }
        let main = state.selection().main();
        if !main.is_empty() {
            return None;
        }
        let m = find_matching_bracket(state.doc(), main.head)?;
        let is_dark = state.facet::<ThemeFacet>().background.l < 0.5;

        let mut entries = Vec::with_capacity(2);
        match m.matched {
            Some(partner) => {
                let (bg, ul_color) = if is_dark {
                    (rgba(0x89b4fa38).into(), rgba(0x89b4faaa).into())
                } else {
                    (rgba(0x0969da24).into(), rgba(0x0969da99).into())
                };
                let style =
                    MarkStyle::default()
                        .with_background(bg)
                        .with_underline(UnderlineStyle {
                            thickness: px(1.5),
                            color: Some(ul_color),
                            wavy: false,
                        });
                let (a, b) = if m.pos < partner {
                    (m.pos, partner)
                } else {
                    (partner, m.pos)
                };
                entries.push(RangeEntry::new(a, a + 1, Decoration::Mark(style.clone())));
                entries.push(RangeEntry::new(b, b + 1, Decoration::Mark(style)));
            }
            None => {
                let (bg, ul_color) = if is_dark {
                    (rgba(0xf38ba844).into(), rgba(0xf38ba8dd).into())
                } else {
                    (rgba(0xcf222e2b).into(), rgba(0xcf222ecc).into())
                };
                let style =
                    MarkStyle::default()
                        .with_background(bg)
                        .with_underline(UnderlineStyle {
                            thickness: px(1.5),
                            color: Some(ul_color),
                            wavy: true,
                        });
                entries.push(RangeEntry::new(m.pos, m.pos + 1, Decoration::Mark(style)));
            }
        }

        Some(RangeSet::of(entries))
    }
}

/// Highlights matching `()`, `[]`, and `{}` pairs around the cursor (and flags unmatched
/// brackets in red), automatically adapting to Dark and Light themes.
pub fn bracket_matching() -> Extension {
    view_plugin(|_, _| BracketMatchingPlugin)
}

// ---------------------------------------------------------------------------
// `close_brackets()` TransactionExtender
// ---------------------------------------------------------------------------

fn auto_close_pair(open: char) -> Option<&'static str> {
    match open {
        '(' => Some(")"),
        '[' => Some("]"),
        '{' => Some("}"),
        '"' => Some("\""),
        '`' => Some("`"),
        _ => None,
    }
}

fn can_auto_close_after(next: Option<char>) -> bool {
    match next {
        None => true,
        Some(c) => {
            c.is_whitespace() || matches!(c, ')' | ']' | '}' | ',' | ';' | '.' | ':' | '"' | '\'')
        }
    }
}

fn can_auto_open_quote_before(prev: Option<char>, quote: char) -> bool {
    match prev {
        None => true,
        Some(c) => !c.is_alphanumeric() && c != '_' && c != '\\' && c != quote,
    }
}

/// Automatically inserts matching closing delimiters for `(`, `[`, `{`, `"`, and `` ` ``,
/// skips over existing closing delimiters when re-typed, and deletes empty pairs together
/// on Backspace.
pub fn close_brackets() -> Extension {
    transaction_extender(|tr| {
        if !tr.doc_changed() {
            return None;
        }
        let is_type = tr.is_user_event("input.type");
        let is_backspace = tr.is_user_event("delete.backward");
        if !is_type && !is_backspace {
            return None;
        }
        if tr.start_state().selection().ranges().len() != 1
            || tr.new_selection().ranges().len() != 1
        {
            return None;
        }

        // Collect all changed spans; only act on a single 0-or-1-byte atomic edit
        // (avoids allocating/cloning multi-megabyte pastes).
        let mut single: Option<(usize, usize, usize, usize, Option<char>)> = None;
        let mut count = 0usize;
        tr.changes()
            .iter_changes(|from_a, to_a, from_b, to_b, ins| {
                count += 1;
                if count == 1 && ins.len() <= 1 {
                    single = Some((from_a, to_a, from_b, to_b, ins.chars().next()));
                }
            });
        if count != 1 {
            return None;
        }
        let (from_a, to_a, from_b, to_b, inserted_char) = single?;

        // 1. Typing a single delimiter character.
        if is_type
            && from_a == to_a
            && let Some(typed) = inserted_char
        {
            let new_doc = tr.new_doc();
            let next_ch = next_char_at(new_doc, to_b);

            // Skip over an already-present closing delimiter (`)`, `]`, `}`, `"`, `` ` ``).
            // For quotes (`"`, `` ` ``), avoid eating an opening quote directly before an identifier (`|"foo"`).
            let quote_skip_ok = !matches!(typed, '"' | '`')
                || !next_char_at(new_doc, to_b + 1)
                    .is_some_and(|c| c.is_alphanumeric() || c == '_');
            if matches!(typed, ')' | ']' | '}' | '"' | '`')
                && next_ch == Some(typed)
                && quote_skip_ok
            {
                return Some(TransactionSpec::new().delete(to_b..to_b + 1).cursor(to_b));
            }

            // Auto-close an opening delimiter (`(`, `[`, `{`, `"`, `` ` ``).
            if let Some(closer) = auto_close_pair(typed) {
                let is_quote = matches!(typed, '"' | '`');
                let prev_ok = !is_quote
                    || can_auto_open_quote_before(prev_char_before(new_doc, from_b), typed);
                if prev_ok && can_auto_close_after(next_ch) {
                    return Some(TransactionSpec::new().insert(to_b, closer).cursor(to_b));
                }
            }
        }

        // 2. Backspace inside an empty pair (`(|)`, `[|]`, `{|}`, `"|"`, `` `|` ``).
        // Only fire when deleting from a collapsed caret (not when deleting a 1-char selection).
        if is_backspace
            && tr.start_state().selection().main().is_empty()
            && to_a == from_a + 1
            && inserted_char.is_none()
            && from_b == to_b
        {
            let deleted = tr.start_state().doc().slice_str(from_a..to_a);
            if let Some(open_ch) = deleted.chars().next()
                && deleted.len() == open_ch.len_utf8()
                && let Some(closer_str) = auto_close_pair(open_ch)
                && let Some(closer_ch) = closer_str.chars().next()
                && next_char_at(tr.new_doc(), from_b) == Some(closer_ch)
            {
                return Some(
                    TransactionSpec::new()
                        .delete(from_b..from_b + closer_ch.len_utf8())
                        .cursor(from_b),
                );
            }
        }

        None
    })
}
