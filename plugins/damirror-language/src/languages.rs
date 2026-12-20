//! Built-in pure-Rust, WASM-safe language tokenizers (`rust_language`, `typst_language`).

use std::ops::Range;

use damirror_state::{ChangeSet, Extension, Text};

use crate::highlight::{HighlightTag, ParseOutput, SyntaxProvider, Token, language};
use crate::tree::SyntaxTree;

/// Maximum byte span a single Rust `#[...]` / `#![...]` attribute may cover.
/// Bounding this keeps incremental lookback strictly `O(1)` when `]` is typed
/// while comfortably covering even huge multi-line derive/cfg attributes.
const MAX_ATTR_BYTES: usize = 4_096;

/// Maximum dirty window size (in bytes) for incremental re-tokenization before
/// falling back to a full-document scan.
const MAX_INCREMENTAL_WINDOW_BYTES: usize = 256 * 1024;

/// Document byte threshold above which built-in tokenizers switch to on-demand
/// viewport tokenization so 100k–500k+ line files stay `O(viewport)` on every edit
/// and multi-megabyte paste.
const LARGE_DOC_VIEWPORT_THRESHOLD_BYTES: usize = 256 * 1024;

/// Lookback context (bytes) tokenized above `viewport.start` in large-document mode
/// so multi-line comments/strings starting just above the viewport highlight accurately.
const VIEWPORT_LOOKBACK_BYTES: usize = 8 * 1024;

/// Hard upper bound on bytes tokenized in a single `tokenize_viewport` call so
/// multi-megabyte minified single-line files never copy or lex the entire line.
const MAX_VIEWPORT_TOKENIZE_BYTES: usize = 64 * 1024;

/// Maximum byte length of a Typst `<label>` token (prevents `O(L^2)` scans on `<a<a<a...`).
const MAX_TYPST_LABEL_BYTES: usize = 128;

// ---------------------------------------------------------------------------
// Shared Incremental Window Helper
// ---------------------------------------------------------------------------

struct DirtyWindow {
    old_start: usize,
    old_end: usize,
    new_start: usize,
    new_end: usize,
    byte_delta: isize,
    prefix_end: usize,
    suffix_start: usize,
}

fn compute_dirty_window(
    old_doc: &Text,
    new_doc: &Text,
    changes: &ChangeSet,
    old_tokens: &[Token],
    lookback_for_attr: bool,
) -> Option<DirtyWindow> {
    if changes.is_empty() {
        return None;
    }

    let mut min_from_a = usize::MAX;
    let mut max_to_a = 0usize;
    let mut any = false;
    changes.iter_changes(|from_a, to_a, _, _, _| {
        any = true;
        if from_a < min_from_a {
            min_from_a = from_a;
        }
        if to_a > max_to_a {
            max_to_a = to_a;
        }
    });
    if !any {
        return None;
    }

    let old_len = old_doc.len_bytes();
    let new_len = new_doc.len_bytes();
    let byte_delta = new_len as isize - old_len as isize;

    let mut old_start = old_doc.line_info_at(min_from_a.min(old_len)).from;
    let mut old_end = old_doc.line_info_at(max_to_a.min(old_len)).to_with_newline;

    // If `]` was inserted or deleted in Rust, check up to `MAX_ATTR_BYTES` before
    // `old_start` for an unclosed `#[` / `#![` that might now open or close.
    if lookback_for_attr && old_start > 0 {
        let probe_start = old_doc.floor_char_boundary(old_start.saturating_sub(MAX_ATTR_BYTES));
        let probe = old_doc.slice_str(probe_start..old_start);
        if probe.contains("#[") || probe.contains("#![") {
            old_start = old_doc.line_info_at(probe_start).from;
        }
    }

    // Expand over any existing tokens that cross or touch `old_start` / `old_end`
    // (including unclosed multi-line strings/comments reaching EOF).
    let mut prefix_end;
    let mut suffix_start;
    let mut iterations = 0usize;
    loop {
        iterations += 1;
        if iterations > 8 || old_end.saturating_sub(old_start) > MAX_INCREMENTAL_WINDOW_BYTES {
            return None;
        }

        // Strict `<` catches both crossing tokens (`start < old_start < end`) and
        // unclosed multi-line tokens whose `end == old_start` (having consumed `\n`).
        prefix_end = old_tokens.partition_point(|t| t.range.end < old_start);
        let mut expanded = false;
        if prefix_end < old_tokens.len() && old_tokens[prefix_end].range.start < old_start {
            old_start = old_doc
                .line_info_at(old_tokens[prefix_end].range.start)
                .from;
            expanded = true;
        }

        suffix_start = old_tokens.partition_point(|t| t.range.start < old_end);
        if suffix_start > 0 && old_tokens[suffix_start - 1].range.end > old_end {
            let tok_end = old_tokens[suffix_start - 1].range.end.min(old_len);
            old_end = old_doc.line_info_at(tok_end).to_with_newline;
            expanded = true;
        }

        if !expanded {
            break;
        }
    }

    let new_start = old_start;
    let new_end = old_end.checked_add_signed(byte_delta)?;

    if new_start > new_end || new_end > new_len {
        return None;
    }
    if new_end - new_start > MAX_INCREMENTAL_WINDOW_BYTES {
        return None;
    }
    // If the dirty window is already more than half the file, full scan is just as cheap.
    if new_len > 4096 && (new_end - new_start) * 2 >= new_len {
        return None;
    }
    if !new_doc.is_char_boundary(new_start) || !new_doc.is_char_boundary(new_end) {
        return None;
    }
    // Guarantee `at_line_start` holds cleanly at both boundaries so line-anchored rules
    // (headings, comments, etc.) produce identical output to a full-document parse.
    if new_start > 0 && new_doc.rope().byte(new_start - 1) != b'\n' {
        return None;
    }
    if new_end > 0 && new_end < new_len && new_doc.rope().byte(new_end - 1) != b'\n' {
        return None;
    }

    Some(DirtyWindow {
        old_start,
        old_end,
        new_start,
        new_end,
        byte_delta,
        prefix_end,
        suffix_start,
    })
}

fn splice_tokens(
    old_tokens: &[Token],
    prefix_end: usize,
    suffix_start: usize,
    mid: Vec<Token>,
    byte_delta: isize,
) -> Vec<Token> {
    let suffix_len = old_tokens.len().saturating_sub(suffix_start);
    let mut out = Vec::with_capacity(prefix_end + mid.len() + suffix_len);
    out.extend_from_slice(&old_tokens[..prefix_end]);
    out.extend(mid);
    if byte_delta == 0 {
        out.extend_from_slice(&old_tokens[suffix_start..]);
    } else {
        for tok in &old_tokens[suffix_start..] {
            out.push(Token::new(
                tok.range.start.wrapping_add_signed(byte_delta)
                    ..tok.range.end.wrapping_add_signed(byte_delta),
                tok.tag.clone(),
            ));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// RustTokenizer
// ---------------------------------------------------------------------------

/// Built-in Rust syntax tokenizer supporting comments (line & nested block),
/// normal/raw strings, char literals, lifetimes, attributes, macros, numbers,
/// keywords, types, and function calls.
pub struct RustTokenizer;

/// Scans a Rust UTF-8 slice starting at `base_offset`.
/// Returns `(tokens, leaked)` where `leaked` is `true` if a multi-line construct
/// (`/*`, `"`, `r#"`, `#[`, or trailing `'`) reached the end of `src` unclosed.
fn tokenize_rust_slice(src: &str, base_offset: usize, check_leak: bool) -> (Vec<Token>, bool) {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    let mut no_more_attr_close = false;
    // Cached byte index of the next `]` at or after `next_rbracket_from` so repeated unclosed
    // `#[` runs never degrade to `O(N * MAX_ATTR_BYTES)`.
    let mut next_rbracket_checked_from = 0usize;
    let mut next_rbracket_pos: Option<usize> = None;
    let mut leaked = false;

    while i < len {
        let b = bytes[i];

        match b {
            // Fast skip over common ASCII whitespace and punctuation.
            b' ' | b'\t' | b'\n' | b'\r' | b',' | b'.' | b';' | b':' | b'(' | b')' | b'{'
            | b'}' | b'[' | b']' | b'=' | b'+' | b'-' | b'*' | b'<' | b'>' | b'&' | b'|' | b'!'
            | b'?' | b'^' | b'%' | b'~' | b'@' | b'$' => {
                i += 1;
            }

            // Line comment `// ...` or nested block comment `/* ... */`
            b'/' => {
                if i + 1 < len && bytes[i + 1] == b'/' {
                    let start = i;
                    i += 2;
                    while i < len && bytes[i] != b'\n' {
                        i += 1;
                    }
                    tokens.push(Token::new(
                        (base_offset + start)..(base_offset + i),
                        HighlightTag::Comment,
                    ));
                } else if i + 1 < len && bytes[i + 1] == b'*' {
                    let start = i;
                    i += 2;
                    let mut depth = 1usize;
                    while i < len && depth > 0 {
                        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                            depth += 1;
                            i += 2;
                        } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                            depth -= 1;
                            i += 2;
                        } else {
                            i += 1;
                        }
                    }
                    if check_leak && depth > 0 {
                        leaked = true;
                    }
                    tokens.push(Token::new(
                        (base_offset + start)..(base_offset + i),
                        HighlightTag::Comment,
                    ));
                } else {
                    i += 1;
                }
            }

            // Attributes `#[...]` / `#![...]` (string- and bracket-depth-aware, strictly O(N))
            b'#' => {
                let bracket_start = if !no_more_attr_close && i + 1 < len && bytes[i + 1] == b'[' {
                    Some(i + 1)
                } else if !no_more_attr_close
                    && i + 2 < len
                    && bytes[i + 1] == b'!'
                    && bytes[i + 2] == b'['
                {
                    Some(i + 2)
                } else {
                    None
                };

                if let Some(bs) = bracket_start {
                    let start = i;
                    let scan_limit = (start + MAX_ATTR_BYTES).min(len);
                    // O(1) amortized check: if the next `]` in the entire slice is beyond
                    // `scan_limit` (or absent), skip immediately instead of scanning 4096 bytes.
                    if next_rbracket_pos.is_none_or(|p| p <= bs) && next_rbracket_checked_from <= bs
                    {
                        next_rbracket_pos = bytes[bs + 1..]
                            .iter()
                            .position(|&c| c == b']')
                            .map(|rel| bs + 1 + rel);
                        next_rbracket_checked_from = next_rbracket_pos.unwrap_or(len);
                        if next_rbracket_pos.is_none() {
                            no_more_attr_close = true;
                            if check_leak {
                                leaked = true;
                            }
                            i += 1;
                            continue;
                        }
                    }
                    if next_rbracket_pos.is_none_or(|p| p >= scan_limit) {
                        i += 1;
                        continue;
                    }
                    let mut j = bs + 1;
                    let mut depth = 1usize;
                    let mut in_str = false;
                    while j < scan_limit && depth > 0 {
                        let cb = bytes[j];
                        if in_str {
                            if cb == b'\\' && j + 1 < scan_limit {
                                j += 1;
                                j += if bytes[j] < 0x80 {
                                    1
                                } else {
                                    src[j..].chars().next().map_or(1, char::len_utf8)
                                };
                                continue;
                            }
                            if cb == b'"' {
                                in_str = false;
                            }
                            j += 1;
                            continue;
                        }
                        match cb {
                            b'"' => {
                                in_str = true;
                                j += 1;
                            }
                            b'[' => {
                                depth += 1;
                                j += 1;
                            }
                            b']' => {
                                depth -= 1;
                                j += 1;
                            }
                            _ => {
                                j += 1;
                            }
                        }
                    }
                    if depth == 0 {
                        i = j;
                        tokens.push(Token::new(
                            (base_offset + start)..(base_offset + i),
                            HighlightTag::Meta,
                        ));
                    } else {
                        if j >= len {
                            no_more_attr_close = true;
                            if check_leak {
                                leaked = true;
                            }
                        }
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }

            // Double-quoted string literal `"..."`
            b'"' => {
                let start = i;
                i += 1;
                let mut closed = false;
                while i < len {
                    let cb = bytes[i];
                    if cb == b'\\' && i + 1 < len {
                        i += 1;
                        i += if bytes[i] < 0x80 {
                            1
                        } else {
                            src[i..].chars().next().map_or(1, char::len_utf8)
                        };
                    } else if cb == b'"' {
                        i += 1;
                        closed = true;
                        break;
                    } else {
                        i += 1;
                    }
                }
                if check_leak && !closed {
                    leaked = true;
                }
                tokens.push(Token::new(
                    (base_offset + start)..(base_offset + i),
                    HighlightTag::String,
                ));
            }

            // Lifetime `'static` / `'a` vs char literal `'x'`, `'\''`, `'\u{1F600}'`
            b'\'' => {
                if i + 1 < len {
                    let start = i;
                    if check_leak && i + 2 >= len {
                        leaked = true;
                    }
                    // Escaped char literal (bounded to max 14 bytes so never O(N^2)).
                    if bytes[i + 1] == b'\\' && i + 3 < len {
                        let esc_char_len = if bytes[i + 2] < 0x80 {
                            1
                        } else {
                            src[i + 2..].chars().next().map_or(1, char::len_utf8)
                        };
                        let search_from = i + 2 + esc_char_len;
                        let search_end = src.floor_char_boundary((i + 14).min(len));
                        if search_from < search_end
                            && let Some(rel) = src[search_from..search_end].find('\'')
                        {
                            i = search_from + rel + 1;
                            tokens.push(Token::new(
                                (base_offset + start)..(base_offset + i),
                                HighlightTag::String,
                            ));
                            continue;
                        }
                    }
                    let next_ch = if bytes[i + 1] < 0x80 {
                        Some(bytes[i + 1] as char)
                    } else {
                        src[i + 1..].chars().next()
                    };
                    if let Some(ch) = next_ch {
                        let after_ch = i + 1 + ch.len_utf8();
                        if after_ch < len && bytes[after_ch] == b'\'' {
                            i = after_ch + 1;
                            tokens.push(Token::new(
                                (base_offset + start)..(base_offset + i),
                                HighlightTag::String,
                            ));
                            continue;
                        }
                        if ch.is_ascii_alphabetic() || ch == '_' {
                            i += 1;
                            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_')
                            {
                                i += 1;
                            }
                            tokens.push(Token::new(
                                (base_offset + start)..(base_offset + i),
                                HighlightTag::Meta,
                            ));
                            continue;
                        }
                    }
                }
                i += 1;
            }

            // Numeric literals (decimal, hex, float, underscore separators)
            b'0'..=b'9' => {
                let start = i;
                i += 1;
                while i < len
                    && (bytes[i].is_ascii_alphanumeric()
                        || bytes[i] == b'_'
                        || (bytes[i] == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit()))
                {
                    i += 1;
                }
                tokens.push(Token::new(
                    (base_offset + start)..(base_offset + i),
                    HighlightTag::Number,
                ));
            }

            // Raw strings `r#"..."#`, identifiers, keywords, macros, types, function calls
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                // Raw string `r#"..."#` or `r"..."`
                if b == b'r' && i + 1 < len && (bytes[i + 1] == b'#' || bytes[i + 1] == b'"') {
                    let start = i;
                    let mut j = i + 1;
                    let mut hashes = 0usize;
                    while j < len && bytes[j] == b'#' {
                        hashes += 1;
                        j += 1;
                    }
                    if j < len && bytes[j] == b'"' {
                        j += 1;
                        let found = match hashes {
                            0 => src[j..].find('"').map(|rel| j + rel + 1),
                            1 => src[j..].find("\"#").map(|rel| j + rel + 2),
                            2 => src[j..].find("\"##").map(|rel| j + rel + 3),
                            _ => {
                                let closer = format!("\"{}", "#".repeat(hashes));
                                src[j..].find(&closer).map(|rel| j + rel + closer.len())
                            }
                        };
                        if let Some(end) = found {
                            i = end;
                        } else {
                            if check_leak {
                                leaked = true;
                            }
                            i = len;
                        }
                        tokens.push(Token::new(
                            (base_offset + start)..(base_offset + i),
                            HighlightTag::String,
                        ));
                        continue;
                    }
                }

                let start = i;
                i += 1;
                while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }

                // Macro invocation `println!`
                if i < len && bytes[i] == b'!' {
                    i += 1;
                    tokens.push(Token::new(
                        (base_offset + start)..(base_offset + i),
                        HighlightTag::Meta,
                    ));
                    continue;
                }

                let word = &src[start..i];
                let tag = match word {
                    "if" | "else" | "match" | "for" | "while" | "loop" | "break" | "continue"
                    | "return" | "yield" | "await" => Some(HighlightTag::ControlKeyword),
                    "fn" | "pub" | "struct" | "enum" | "trait" | "impl" | "let" | "mut"
                    | "const" | "static" | "use" | "mod" | "crate" | "super" | "self" | "Self"
                    | "type" | "where" | "as" | "in" | "ref" | "move" | "async" | "unsafe"
                    | "extern" | "dyn" => Some(HighlightTag::Keyword),
                    "true" | "false" => Some(HighlightTag::Number),
                    "bool" | "char" | "str" | "u8" | "u16" | "u32" | "u64" | "u128" | "usize"
                    | "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "f32" | "f64" => {
                        Some(HighlightTag::TypeName)
                    }
                    _ if b.is_ascii_uppercase() => Some(HighlightTag::TypeName),
                    _ if i < len && bytes[i] == b'(' => Some(HighlightTag::FunctionName),
                    _ => None,
                };

                if let Some(t) = tag {
                    tokens.push(Token::new((base_offset + start)..(base_offset + i), t));
                }
            }

            // Non-ASCII UTF-8 bytes or other ASCII characters (`\` etc.): all Rust lexical
            // triggers are pure ASCII `< 0x80`, so advancing byte-by-byte is 100% UTF-8-safe.
            _ => {
                i += 1;
            }
        }
    }

    (tokens, leaked)
}

impl RustTokenizer {
    fn tokenize_incremental_inner(
        &self,
        old_doc: &Text,
        new_doc: &Text,
        changes: &ChangeSet,
        old_tokens: &[Token],
    ) -> Vec<Token> {
        // Check if any edited text mentions `]` so we know whether an earlier `#[` could match.
        let mut touches_rbracket = false;
        changes.iter_changes(|from_a, to_a, _, _, ins| {
            if ins.as_bytes().contains(&b']')
                || (from_a < to_a && old_doc.slice_str(from_a..to_a).as_bytes().contains(&b']'))
            {
                touches_rbracket = true;
            }
        });

        if let Some(win) =
            compute_dirty_window(old_doc, new_doc, changes, old_tokens, touches_rbracket)
        {
            let new_slice = new_doc.slice_str(win.new_start..win.new_end);
            let check_leak = win.new_end < new_doc.len_bytes();
            let (mid_tokens, leaked) = tokenize_rust_slice(&new_slice, win.new_start, check_leak);
            if !leaked {
                return splice_tokens(
                    old_tokens,
                    win.prefix_end,
                    win.suffix_start,
                    mid_tokens,
                    win.byte_delta,
                );
            }
        }

        self.tokenize(new_doc)
    }
}

impl SyntaxProvider for RustTokenizer {
    fn tokenize(&self, doc: &Text) -> Vec<Token> {
        let src = doc.to_string();
        tokenize_rust_slice(&src, 0, false).0
    }

    fn parse_incremental(
        &self,
        old_doc: &Text,
        new_doc: &Text,
        changes: &ChangeSet,
        old_tokens: &[Token],
        _old_tree: &SyntaxTree,
    ) -> ParseOutput {
        let tokens = self.tokenize_incremental_inner(old_doc, new_doc, changes, old_tokens);
        let tree = self.parse_tree(new_doc, &tokens);
        ParseOutput { tokens, tree }
    }

    fn uses_default_delimiter_tree(&self) -> bool {
        true
    }

    fn parse_incremental_tokens_only(
        &self,
        old_doc: &Text,
        new_doc: &Text,
        changes: &ChangeSet,
        old_tokens: &[Token],
    ) -> Option<Vec<Token>> {
        Some(self.tokenize_incremental_inner(old_doc, new_doc, changes, old_tokens))
    }

    fn large_doc_viewport_threshold(&self) -> Option<usize> {
        Some(LARGE_DOC_VIEWPORT_THRESHOLD_BYTES)
    }

    fn tokenize_viewport(&self, doc: &Text, viewport: Range<usize>) -> Option<Vec<Token>> {
        let len = doc.len_bytes();
        let vp_start = doc.floor_char_boundary(viewport.start.min(len));
        let vp_end = doc.floor_char_boundary(
            viewport
                .end
                .min(len)
                .min(vp_start.saturating_add(MAX_VIEWPORT_TOKENIZE_BYTES)),
        );
        if vp_start >= vp_end {
            return Some(Vec::new());
        }
        let min_ctx = doc.floor_char_boundary(vp_start.saturating_sub(VIEWPORT_LOOKBACK_BYTES));
        let line_ctx_start = doc.line_info_at(min_ctx).from;
        let ctx_start = if vp_start.saturating_sub(line_ctx_start) > VIEWPORT_LOOKBACK_BYTES * 2 {
            min_ctx
        } else {
            line_ctx_start
        };
        let raw_ctx_end = doc.line_info_at(vp_end).to_with_newline.min(len);
        let ctx_end = doc.floor_char_boundary(
            raw_ctx_end.min(ctx_start.saturating_add(MAX_VIEWPORT_TOKENIZE_BYTES)),
        );
        if ctx_start >= ctx_end {
            return Some(Vec::new());
        }
        let slice = doc.slice_str(ctx_start..ctx_end);
        let (mut tokens, _) = tokenize_rust_slice(&slice, ctx_start, false);
        tokens.retain(|t| t.range.end >= vp_start && t.range.start <= vp_end);
        Some(tokens)
    }
}

/// Rust syntax highlighting extension (`SyntaxField` + automatic Dark/Light palette).
pub fn rust_language() -> Extension {
    language(RustTokenizer)
}

// ---------------------------------------------------------------------------
// TypstTokenizer
// ---------------------------------------------------------------------------

/// Built-in Typst syntax tokenizer supporting headings (`= `), comments (`//`, `/* */`),
/// directives (`#let`, `#set`, `#show`, `#import`, `#if`, `#for`, `#func`), math (`$...$`),
/// raw code (`` `...` ``), bold (`*...*`), labels (`<label>`), references (`@ref`),
/// strings, and numbers with Typst units (`12pt`, `1.5em`).
pub struct TypstTokenizer;

/// Scans a Typst UTF-8 slice starting at `base_offset`.
/// Returns `(tokens, leaked)` where `leaked` is `true` if a multi-line construct
/// (`/*`, `` ` ``, `"`, or `$`) reached the end of `src` unclosed.
fn tokenize_typst_slice(src: &str, base_offset: usize, check_leak: bool) -> (Vec<Token>, bool) {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    let mut no_more_dollar = false;
    let mut cached_line_end = 0usize;
    let mut no_star_until = 0usize;
    let mut leaked = false;

    while i < len {
        let b = bytes[i];

        match b {
            // Fast skip over common prose characters that never start a Typst token.
            b' '
            | b'\t'
            | b'\n'
            | b'\r'
            | b'a'..=b'z'
            | b'A'..=b'Z'
            | b','
            | b'.'
            | b';'
            | b':'
            | b'('
            | b')'
            | b'{'
            | b'}'
            | b'['
            | b']'
            | b'-'
            | b'_'
            | b'!'
            | b'?'
            | b'+'
            | b'>'
            | b'\'' => {
                i += 1;
            }

            // Typst heading line `= ...`, `== ...`
            b'=' => {
                let at_line_start = i == 0 || bytes[i - 1] == b'\n';
                if at_line_start {
                    let start = i;
                    let mut j = i;
                    while j < len && bytes[j] == b'=' {
                        j += 1;
                    }
                    if j < len && bytes[j] == b' ' {
                        i = j;
                        while i < len && bytes[i] != b'\n' {
                            i += 1;
                        }
                        tokens.push(Token::new(
                            (base_offset + start)..(base_offset + i),
                            HighlightTag::Heading,
                        ));
                        continue;
                    }
                }
                i += 1;
            }

            // Line comment `//` or block comment `/* ... */`
            b'/' => {
                if i + 1 < len && bytes[i + 1] == b'/' {
                    let start = i;
                    i += 2;
                    while i < len && bytes[i] != b'\n' {
                        i += 1;
                    }
                    tokens.push(Token::new(
                        (base_offset + start)..(base_offset + i),
                        HighlightTag::Comment,
                    ));
                } else if i + 1 < len && bytes[i + 1] == b'*' {
                    let start = i;
                    if let Some(rel) = src[i + 2..].find("*/") {
                        i = i + 2 + rel + 2;
                    } else {
                        if check_leak {
                            leaked = true;
                        }
                        i = len;
                    }
                    tokens.push(Token::new(
                        (base_offset + start)..(base_offset + i),
                        HighlightTag::Comment,
                    ));
                } else {
                    i += 1;
                }
            }

            // Raw / fenced code `` ```...``` `` or `` `...` ``
            b'`' => {
                let start = i;
                if i + 2 < len && bytes[i + 1] == b'`' && bytes[i + 2] == b'`' {
                    i += 3;
                    if let Some(rel) = src[i..].find("```") {
                        i += rel + 3;
                    } else {
                        if check_leak {
                            leaked = true;
                        }
                        i = len;
                    }
                } else {
                    i += 1;
                    if let Some(rel) = src[i..].find('`') {
                        i += rel + 1;
                    } else {
                        if check_leak {
                            leaked = true;
                        }
                        i = len;
                    }
                }
                tokens.push(Token::new(
                    (base_offset + start)..(base_offset + i),
                    HighlightTag::Monospace,
                ));
            }

            // Math `$ ... $`
            b'$' => {
                let start = i;
                i += 1;
                if !no_more_dollar {
                    if let Some(rel) = src[i..].find('$') {
                        i += rel + 1;
                        tokens.push(Token::new(
                            (base_offset + start)..(base_offset + i),
                            HighlightTag::Operator,
                        ));
                    } else {
                        no_more_dollar = true;
                        if check_leak {
                            leaked = true;
                        }
                    }
                }
            }

            // String `"..."`
            b'"' => {
                let start = i;
                i += 1;
                let mut closed = false;
                while i < len {
                    let cb = bytes[i];
                    if cb == b'\\' && i + 1 < len {
                        i += 1;
                        i += if bytes[i] < 0x80 {
                            1
                        } else {
                            src[i..].chars().next().map_or(1, char::len_utf8)
                        };
                    } else if cb == b'"' {
                        i += 1;
                        closed = true;
                        break;
                    } else {
                        i += 1;
                    }
                }
                if check_leak && !closed {
                    leaked = true;
                }
                tokens.push(Token::new(
                    (base_offset + start)..(base_offset + i),
                    HighlightTag::String,
                ));
            }

            // Typst `#keyword` or `#function`
            b'#' => {
                if i + 1 < len && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_') {
                    let start = i;
                    i += 1;
                    while i < len
                        && (bytes[i].is_ascii_alphanumeric()
                            || bytes[i] == b'_'
                            || bytes[i] == b'-')
                    {
                        i += 1;
                    }
                    let ident = &src[start + 1..i];
                    let tag = match ident {
                        "if" | "else" | "for" | "while" | "return" | "break" | "continue" => {
                            HighlightTag::ControlKeyword
                        }
                        "let" | "set" | "show" | "import" | "include" | "as" | "in" => {
                            HighlightTag::Keyword
                        }
                        _ => HighlightTag::FunctionName,
                    };
                    tokens.push(Token::new((base_offset + start)..(base_offset + i), tag));
                } else {
                    i += 1;
                }
            }

            // Reference `@label`
            b'@' => {
                if i + 1 < len && bytes[i + 1].is_ascii_alphanumeric() {
                    let start = i;
                    i += 1;
                    while i < len
                        && (bytes[i].is_ascii_alphanumeric()
                            || bytes[i] == b'-'
                            || bytes[i] == b'_')
                    {
                        i += 1;
                    }
                    tokens.push(Token::new(
                        (base_offset + start)..(base_offset + i),
                        HighlightTag::Link,
                    ));
                } else {
                    i += 1;
                }
            }

            // Label `<name>` (bounded length + stop on `<` or whitespace so strictly O(N))
            b'<' => {
                if i + 1 < len && bytes[i + 1].is_ascii_alphabetic() {
                    let start = i;
                    let limit = (i + 1 + MAX_TYPST_LABEL_BYTES).min(len);
                    let mut j = i + 1;
                    while j < limit
                        && bytes[j] != b'>'
                        && bytes[j] != b'<'
                        && !bytes[j].is_ascii_whitespace()
                    {
                        j += 1;
                    }
                    if j < limit && bytes[j] == b'>' {
                        i = j + 1;
                        tokens.push(Token::new(
                            (base_offset + start)..(base_offset + i),
                            HighlightTag::Meta,
                        ));
                        continue;
                    }
                }
                i += 1;
            }

            // Strong `*bold*` (cached line end + no-star memoization so strictly O(N) on long lines)
            b'*' => {
                if i >= cached_line_end {
                    cached_line_end = src[i..].find('\n').map_or(len, |rel| i + rel);
                }
                if i < no_star_until {
                    i += 1;
                    continue;
                }
                if let Some(rel) = src[i + 1..cached_line_end].find('*') {
                    if rel > 0 {
                        let start = i;
                        i = i + 1 + rel + 1;
                        tokens.push(Token::new(
                            (base_offset + start)..(base_offset + i),
                            HighlightTag::Strong,
                        ));
                        continue;
                    }
                } else {
                    no_star_until = cached_line_end;
                }
                i += 1;
            }

            // Number with optional Typst unit (`12pt`, `1.5em`, `50%`)
            b'0'..=b'9' => {
                let start = i;
                i += 1;
                while i < len
                    && (bytes[i].is_ascii_digit()
                        || (bytes[i] == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit()))
                {
                    i += 1;
                }
                let unit_start = i;
                while i < len && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'%') {
                    i += 1;
                }
                if i > unit_start
                    && !matches!(
                        &src[unit_start..i],
                        "pt" | "mm" | "cm" | "in" | "em" | "fr" | "deg" | "rad" | "%"
                    )
                {
                    i = unit_start;
                }
                tokens.push(Token::new(
                    (base_offset + start)..(base_offset + i),
                    HighlightTag::Number,
                ));
            }

            _ => {
                i += 1;
            }
        }
    }

    (tokens, leaked)
}

impl TypstTokenizer {
    fn tokenize_incremental_inner(
        &self,
        old_doc: &Text,
        new_doc: &Text,
        changes: &ChangeSet,
        old_tokens: &[Token],
    ) -> Vec<Token> {
        if let Some(win) = compute_dirty_window(old_doc, new_doc, changes, old_tokens, false) {
            // `$` can pair with an earlier unmatched `$` anywhere in the document; fall back
            // to a full scan if the dirty window touches `$`.
            let old_slice = old_doc.slice_str(win.old_start..win.old_end);
            let new_slice = new_doc.slice_str(win.new_start..win.new_end);
            if !old_slice.as_bytes().contains(&b'$') && !new_slice.as_bytes().contains(&b'$') {
                let check_leak = win.new_end < new_doc.len_bytes();
                let (mid_tokens, leaked) =
                    tokenize_typst_slice(&new_slice, win.new_start, check_leak);
                if !leaked {
                    return splice_tokens(
                        old_tokens,
                        win.prefix_end,
                        win.suffix_start,
                        mid_tokens,
                        win.byte_delta,
                    );
                }
            }
        }

        self.tokenize(new_doc)
    }
}

impl SyntaxProvider for TypstTokenizer {
    fn tokenize(&self, doc: &Text) -> Vec<Token> {
        let src = doc.to_string();
        tokenize_typst_slice(&src, 0, false).0
    }

    fn parse_incremental(
        &self,
        old_doc: &Text,
        new_doc: &Text,
        changes: &ChangeSet,
        old_tokens: &[Token],
        _old_tree: &SyntaxTree,
    ) -> ParseOutput {
        let tokens = self.tokenize_incremental_inner(old_doc, new_doc, changes, old_tokens);
        let tree = self.parse_tree(new_doc, &tokens);
        ParseOutput { tokens, tree }
    }

    fn uses_default_delimiter_tree(&self) -> bool {
        true
    }

    fn parse_incremental_tokens_only(
        &self,
        old_doc: &Text,
        new_doc: &Text,
        changes: &ChangeSet,
        old_tokens: &[Token],
    ) -> Option<Vec<Token>> {
        Some(self.tokenize_incremental_inner(old_doc, new_doc, changes, old_tokens))
    }

    fn large_doc_viewport_threshold(&self) -> Option<usize> {
        Some(LARGE_DOC_VIEWPORT_THRESHOLD_BYTES)
    }

    fn tokenize_viewport(&self, doc: &Text, viewport: Range<usize>) -> Option<Vec<Token>> {
        let len = doc.len_bytes();
        let vp_start = doc.floor_char_boundary(viewport.start.min(len));
        let vp_end = doc.floor_char_boundary(
            viewport
                .end
                .min(len)
                .min(vp_start.saturating_add(MAX_VIEWPORT_TOKENIZE_BYTES)),
        );
        if vp_start >= vp_end {
            return Some(Vec::new());
        }
        let min_ctx = doc.floor_char_boundary(vp_start.saturating_sub(VIEWPORT_LOOKBACK_BYTES));
        let line_ctx_start = doc.line_info_at(min_ctx).from;
        let ctx_start = if vp_start.saturating_sub(line_ctx_start) > VIEWPORT_LOOKBACK_BYTES * 2 {
            min_ctx
        } else {
            line_ctx_start
        };
        let raw_ctx_end = doc.line_info_at(vp_end).to_with_newline.min(len);
        let ctx_end = doc.floor_char_boundary(
            raw_ctx_end.min(ctx_start.saturating_add(MAX_VIEWPORT_TOKENIZE_BYTES)),
        );
        if ctx_start >= ctx_end {
            return Some(Vec::new());
        }
        let slice = doc.slice_str(ctx_start..ctx_end);
        let (mut tokens, _) = tokenize_typst_slice(&slice, ctx_start, false);
        tokens.retain(|t| t.range.end >= vp_start && t.range.start <= vp_end);
        Some(tokens)
    }
}

/// Typst syntax highlighting extension (`SyntaxField` + automatic Dark/Light palette).
pub fn typst_language() -> Extension {
    language(TypstTokenizer)
}
