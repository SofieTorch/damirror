//! Immutable rope-backed document text (`Text`) with UTF-8 byte offsets,
//! line info, UTF-16 helpers (for platform IME), and grapheme cluster stepping.

use std::borrow::Cow;
use std::fmt;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEXT_VERSION_ID: AtomicU64 = AtomicU64::new(1);

#[inline]
fn next_text_version_id() -> u64 {
    NEXT_TEXT_VERSION_ID.fetch_add(1, Ordering::Relaxed)
}

use ropey::Rope;
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};

/// Metadata about a single logical line in a [`Text`] document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineInfo {
    /// 0-based line index.
    pub index: usize,
    /// Start UTF-8 byte offset of the line in the document.
    pub from: usize,
    /// End UTF-8 byte offset of the line content (excluding any trailing `\n` or `\r\n`).
    pub to: usize,
    /// End UTF-8 byte offset including any trailing line break (`\n` or `\r\n`).
    pub to_with_newline: usize,
}

impl LineInfo {
    /// Byte length of the line excluding its trailing line break.
    #[inline]
    pub fn len_bytes(&self) -> usize {
        self.to.saturating_sub(self.from)
    }

    /// Whether the line has no content before its line break.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.from == self.to
    }

    /// Byte range excluding any trailing line break.
    #[inline]
    pub fn range(&self) -> Range<usize> {
        self.from..self.to
    }

    /// Byte range including any trailing line break.
    #[inline]
    pub fn range_with_newline(&self) -> Range<usize> {
        self.from..self.to_with_newline
    }
}

/// Immutable, cheaply cloneable text buffer backed by [`ropey::Rope`].
///
/// All positions in `damirror-state` are **UTF-8 byte offsets** unless explicitly
/// documented as char or UTF-16 offsets.
#[derive(Clone)]
pub struct Text {
    rope: Rope,
    version_id: u64,
}

impl Default for Text {
    fn default() -> Self {
        Self::new()
    }
}

impl PartialEq for Text {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.version_id == other.version_id || self.rope == other.rope
    }
}

impl Eq for Text {}

impl Text {
    /// Creates an empty document.
    #[inline]
    pub fn new() -> Self {
        Self {
            rope: Rope::new(),
            version_id: next_text_version_id(),
        }
    }

    /// Creates a document from a [`Rope`].
    #[inline]
    pub fn from_rope(rope: Rope) -> Self {
        Self {
            rope,
            version_id: next_text_version_id(),
        }
    }

    /// Returns a unique version identifier shared by all clones of this immutable `Text`
    /// snapshot, changing whenever a new document is created or edited.
    ///
    /// Useful for `O(1)` per-document caching in fold services, linters, and view plugins.
    #[inline]
    pub fn version_id(&self) -> u64 {
        self.version_id
    }

    /// Returns a reference to the underlying [`Rope`].
    #[inline]
    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    /// Total length of the document in UTF-8 bytes.
    #[inline]
    pub fn len_bytes(&self) -> usize {
        self.rope.len_bytes()
    }

    /// Total number of Unicode scalar values (`char`s).
    #[inline]
    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    /// Total length in UTF-16 code units (used by GPUI `EntityInputHandler`).
    #[inline]
    pub fn len_utf16(&self) -> usize {
        self.rope.len_utf16_cu()
    }

    /// Number of logical lines in the document (always `>= 1`).
    ///
    /// Matches CodeMirror 6 and `ropey`: `""` has 1 line; `"a\n"` has 2 lines
    /// (`"a"` and `""`).
    #[inline]
    pub fn len_lines(&self) -> usize {
        self.rope.len_lines()
    }

    /// Returns `true` if the document contains 0 bytes.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.rope.len_bytes() == 0
    }

    /// Returns `true` if `byte_offset` lies on a valid UTF-8 character boundary
    /// within `0..=self.len_bytes()`.
    #[inline]
    pub fn is_char_boundary(&self, byte_offset: usize) -> bool {
        let len = self.len_bytes();
        if byte_offset > len {
            return false;
        }
        if byte_offset == len {
            return true;
        }
        let (chunk, chunk_start, _, _) = self.rope.chunk_at_byte(byte_offset);
        chunk.is_char_boundary(byte_offset - chunk_start)
    }

    /// Clamps `byte_offset` down to the nearest valid UTF-8 character boundary.
    #[inline]
    pub fn floor_char_boundary(&self, byte_offset: usize) -> usize {
        let len = self.len_bytes();
        let clamped = byte_offset.min(len);
        if clamped == len {
            return clamped;
        }
        let (chunk, chunk_start, _, _) = self.rope.chunk_at_byte(clamped);
        let mut rel = clamped - chunk_start;
        while rel > 0 && !chunk.is_char_boundary(rel) {
            rel -= 1;
        }
        chunk_start + rel
    }

    /// Returns the 0-based line index containing `byte_offset`.
    ///
    /// Out-of-bounds offsets are clamped to `self.len_bytes()`.
    #[inline]
    pub fn line_of_byte(&self, byte_offset: usize) -> usize {
        self.rope.byte_to_line(byte_offset.min(self.len_bytes()))
    }

    /// Returns metadata for the 0-based `line_index`.
    ///
    /// Panics if `line_index >= self.len_lines()`.
    pub fn line_info(&self, line_index: usize) -> LineInfo {
        let line_count = self.rope.len_lines();
        let from = self.rope.line_to_byte(line_index);
        let to_with_newline = if line_index + 1 < line_count {
            self.rope.line_to_byte(line_index + 1)
        } else {
            self.rope.len_bytes()
        };
        let raw_len = to_with_newline - from;

        let mut content_len = raw_len;
        if content_len > 0 {
            let last_pos = to_with_newline - 1;
            let (chunk, chunk_start, _, _) = self.rope.chunk_at_byte(last_pos);
            let chunk_bytes = chunk.as_bytes();
            let byte_at = |abs_pos: usize| -> u8 {
                if abs_pos >= chunk_start && abs_pos < chunk_start + chunk_bytes.len() {
                    chunk_bytes[abs_pos - chunk_start]
                } else {
                    self.rope.byte(abs_pos)
                }
            };

            let last = byte_at(last_pos);
            match last {
                b'\n' => {
                    content_len -= 1;
                    if content_len > 0 && byte_at(from + content_len - 1) == b'\r' {
                        content_len -= 1;
                    }
                }
                b'\r' | 0x0B | 0x0C => {
                    content_len -= 1;
                }
                0x85 if content_len >= 2 && byte_at(from + content_len - 2) == 0xC2 => {
                    // U+0085 NEXT LINE (NEL)
                    content_len -= 2;
                }
                0xA8 | 0xA9
                    if content_len >= 3
                        && byte_at(from + content_len - 2) == 0x80
                        && byte_at(from + content_len - 3) == 0xE2 =>
                {
                    // U+2028 LINE SEPARATOR / U+2029 PARAGRAPH SEPARATOR
                    content_len -= 3;
                }
                _ => {}
            }
        }

        LineInfo {
            index: line_index,
            from,
            to: from + content_len,
            to_with_newline,
        }
    }

    /// Returns metadata for the line containing `byte_offset`.
    #[inline]
    pub fn line_info_at(&self, byte_offset: usize) -> LineInfo {
        self.line_info(self.line_of_byte(byte_offset))
    }

    /// Returns a UTF-8 slice of the document for `range`.
    ///
    /// Zero-copy (`Cow::Borrowed`) whenever the slice lies within a single rope chunk.
    /// Panics if `range` is out of bounds or not on UTF-8 character boundaries.
    pub fn slice_str(&self, range: Range<usize>) -> Cow<'_, str> {
        let slice = self.rope.byte_slice(range);
        match slice.as_str() {
            Some(s) => Cow::Borrowed(s),
            None => Cow::Owned(slice.to_string()),
        }
    }

    /// Returns the content of `line_index` **without** its trailing line break.
    pub fn line_text(&self, line_index: usize) -> Cow<'_, str> {
        let info = self.line_info(line_index);
        self.slice_str(info.range())
    }

    /// Converts a UTF-8 byte offset to a UTF-16 code unit offset.
    pub fn byte_to_utf16(&self, byte_offset: usize) -> usize {
        let clamped = byte_offset.min(self.len_bytes());
        let ch = self.rope.byte_to_char(clamped);
        self.rope.char_to_utf16_cu(ch)
    }

    /// Converts a UTF-16 code unit offset to a UTF-8 byte offset.
    pub fn utf16_to_byte(&self, utf16_offset: usize) -> usize {
        let clamped = utf16_offset.min(self.len_utf16());
        let ch = self.rope.utf16_cu_to_char(clamped);
        self.rope.char_to_byte(ch)
    }

    /// Returns the UTF-8 byte offset of the next extended grapheme cluster boundary
    /// strictly after `byte_offset` (or `self.len_bytes()` if already at EOF).
    ///
    /// Operates directly over rope chunks in bounded `O(log N)` time without materializing
    /// the line or scanning unbounded adversarial combining-mark runs.
    pub fn next_grapheme(&self, byte_offset: usize) -> usize {
        const MAX_CHUNK_STEPS: usize = 32;
        let len = self.len_bytes();
        let offset = self.floor_char_boundary(byte_offset);
        if offset >= len {
            return len;
        }

        let mut cursor = GraphemeCursor::new(offset, len, true);
        let (mut chunk, mut chunk_start, _, _) = self.rope.chunk_at_byte(offset);
        let mut steps = 0usize;

        loop {
            steps += 1;
            if steps > MAX_CHUNK_STEPS {
                // Fall back to next Unicode scalar value so adversarial 100 MB combining
                // runs cannot freeze the UI thread.
                let (c, s, _, _) = self.rope.chunk_at_byte(offset);
                let step = c[offset - s..].chars().next().map_or(1, char::len_utf8);
                return (offset + step).min(len);
            }
            match cursor.next_boundary(chunk, chunk_start) {
                Ok(Some(boundary)) => return boundary,
                Ok(None) => return len,
                Err(GraphemeIncomplete::NextChunk) => {
                    let next_byte = chunk_start + chunk.len();
                    if next_byte >= len {
                        return len;
                    }
                    let (c, s, _, _) = self.rope.chunk_at_byte(next_byte);
                    chunk = c;
                    chunk_start = s;
                }
                Err(GraphemeIncomplete::PreContext(idx)) => {
                    if idx == 0 {
                        cursor.provide_context("", 0);
                        continue;
                    }
                    let (ctx_chunk, ctx_start, _, _) = self.rope.chunk_at_byte(idx - 1);
                    cursor.provide_context(ctx_chunk, ctx_start);
                }
                Err(GraphemeIncomplete::PrevChunk) => {
                    if chunk_start == 0 {
                        return len;
                    }
                    let (c, s, _, _) = self.rope.chunk_at_byte(chunk_start - 1);
                    chunk = c;
                    chunk_start = s;
                }
                Err(GraphemeIncomplete::InvalidOffset) => return len,
            }
        }
    }

    /// Returns the UTF-8 byte offset of the previous extended grapheme cluster boundary
    /// strictly before `byte_offset` (or `0` if already at BOF).
    pub fn prev_grapheme(&self, byte_offset: usize) -> usize {
        const MAX_CHUNK_STEPS: usize = 32;
        let len = self.len_bytes();
        let offset = self.floor_char_boundary(byte_offset);
        if offset == 0 {
            return 0;
        }

        let mut cursor = GraphemeCursor::new(offset, len, true);
        let (mut chunk, mut chunk_start, _, _) = self.rope.chunk_at_byte(offset - 1);
        let mut steps = 0usize;

        loop {
            steps += 1;
            if steps > MAX_CHUNK_STEPS {
                let (c, s, _, _) = self.rope.chunk_at_byte(offset - 1);
                let step = c[..offset - s]
                    .chars()
                    .next_back()
                    .map_or(1, char::len_utf8);
                return offset.saturating_sub(step);
            }
            match cursor.prev_boundary(chunk, chunk_start) {
                Ok(Some(boundary)) => return boundary,
                Ok(None) => return 0,
                Err(GraphemeIncomplete::PrevChunk) => {
                    if chunk_start == 0 {
                        return 0;
                    }
                    let (c, s, _, _) = self.rope.chunk_at_byte(chunk_start - 1);
                    chunk = c;
                    chunk_start = s;
                }
                Err(GraphemeIncomplete::PreContext(idx)) => {
                    if idx == 0 {
                        cursor.provide_context("", 0);
                        continue;
                    }
                    let (ctx_chunk, ctx_start, _, _) = self.rope.chunk_at_byte(idx - 1);
                    cursor.provide_context(ctx_chunk, ctx_start);
                }
                Err(GraphemeIncomplete::NextChunk) => {
                    let next_byte = chunk_start + chunk.len();
                    if next_byte >= len {
                        return 0;
                    }
                    let (c, s, _, _) = self.rope.chunk_at_byte(next_byte);
                    chunk = c;
                    chunk_start = s;
                }
                Err(GraphemeIncomplete::InvalidOffset) => return 0,
            }
        }
    }
}

impl From<&str> for Text {
    #[inline]
    fn from(s: &str) -> Self {
        Self {
            rope: Rope::from_str(s),
            version_id: next_text_version_id(),
        }
    }
}

impl From<String> for Text {
    #[inline]
    fn from(s: String) -> Self {
        Self {
            rope: Rope::from_str(&s),
            version_id: next_text_version_id(),
        }
    }
}

impl From<Rope> for Text {
    #[inline]
    fn from(rope: Rope) -> Self {
        Self::from_rope(rope)
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.rope)
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const MAX_DEBUG_BYTES: usize = 256;
        let len = self.len_bytes();
        if len <= MAX_DEBUG_BYTES {
            write!(f, "Text({:?})", self.rope.to_string())
        } else {
            let head_end = self.floor_char_boundary(128);
            let head = self.slice_str(0..head_end);
            write!(
                f,
                "Text({:?}… <{} bytes, {} lines>)",
                head.as_ref(),
                len,
                self.len_lines()
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_info_handles_lf_crlf_and_trailing_newline() {
        let doc = Text::from("hello\nworld\r\n");
        assert_eq!(doc.len_lines(), 3);

        let l0 = doc.line_info(0);
        assert_eq!(l0.from, 0);
        assert_eq!(l0.to, 5);
        assert_eq!(l0.to_with_newline, 6);
        assert_eq!(doc.line_text(0), "hello");

        let l1 = doc.line_info(1);
        assert_eq!(l1.from, 6);
        assert_eq!(l1.to, 11);
        assert_eq!(l1.to_with_newline, 13);
        assert_eq!(doc.line_text(1), "world");

        let l2 = doc.line_info(2);
        assert_eq!(l2.from, 13);
        assert_eq!(l2.to, 13);
        assert_eq!(l2.to_with_newline, 13);
        assert_eq!(doc.line_text(2), "");
    }

    #[test]
    fn utf16_roundtrip_with_emoji_and_cjk() {
        let doc = Text::from("a😀中b");
        // 'a' (1B, 1u16), '😀' (4B, 2u16), '中' (3B, 1u16), 'b' (1B, 1u16)
        assert_eq!(doc.len_bytes(), 9);
        assert_eq!(doc.len_utf16(), 5);

        assert_eq!(doc.byte_to_utf16(0), 0);
        assert_eq!(doc.byte_to_utf16(1), 1);
        assert_eq!(doc.byte_to_utf16(5), 3);
        assert_eq!(doc.byte_to_utf16(8), 4);
        assert_eq!(doc.byte_to_utf16(9), 5);

        assert_eq!(doc.utf16_to_byte(0), 0);
        assert_eq!(doc.utf16_to_byte(1), 1);
        assert_eq!(doc.utf16_to_byte(3), 5);
        assert_eq!(doc.utf16_to_byte(4), 8);
        assert_eq!(doc.utf16_to_byte(5), 9);
    }

    #[test]
    fn grapheme_stepping_handles_zwj_and_combining_marks() {
        // "e\u{0301}" (combining acute) + family ZWJ emoji + "\r\n" + "x"
        let s = "e\u{0301}👨‍👩‍👧‍👦\r\nx";
        let doc = Text::from(s);

        let b1 = doc.next_grapheme(0);
        assert_eq!(&s[0..b1], "e\u{0301}");

        let b2 = doc.next_grapheme(b1);
        assert_eq!(&s[b1..b2], "👨‍👩‍👧‍👦");

        let b3 = doc.next_grapheme(b2);
        assert_eq!(&s[b2..b3], "\r\n");

        let b4 = doc.next_grapheme(b3);
        assert_eq!(&s[b3..b4], "x");
        assert_eq!(b4, doc.len_bytes());

        // Step backwards
        assert_eq!(doc.prev_grapheme(b4), b3);
        assert_eq!(doc.prev_grapheme(b3), b2);
        assert_eq!(doc.prev_grapheme(b2), b1);
        assert_eq!(doc.prev_grapheme(b1), 0);
        assert_eq!(doc.prev_grapheme(0), 0);
    }

    #[test]
    fn char_boundary_checks() {
        let doc = Text::from("a😀b");
        assert!(doc.is_char_boundary(0));
        assert!(doc.is_char_boundary(1));
        assert!(!doc.is_char_boundary(2));
        assert!(!doc.is_char_boundary(3));
        assert!(!doc.is_char_boundary(4));
        assert!(doc.is_char_boundary(5));
        assert!(doc.is_char_boundary(6));
        assert!(!doc.is_char_boundary(7));
    }
}
