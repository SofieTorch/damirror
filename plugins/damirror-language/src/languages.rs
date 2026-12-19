//! Built-in pure-Rust, WASM-safe language tokenizers (`rust_language`, `typst_language`).

use damirror_state::{Extension, Text};

use crate::highlight::{HighlightTag, SyntaxProvider, Token, language};

/// Built-in Rust syntax tokenizer supporting comments (line & nested block),
/// normal/raw strings, char literals, lifetimes, attributes, macros, numbers,
/// keywords, types, and function calls.
pub struct RustTokenizer;

impl SyntaxProvider for RustTokenizer {
    fn tokenize(&self, doc: &Text) -> Vec<Token> {
        let src = doc.to_string();
        let bytes = src.as_bytes();
        let len = bytes.len();
        let mut tokens = Vec::new();
        let mut i = 0;
        let mut no_more_attr_close = false;

        while i < len {
            // Line comment `// ...`
            if src[i..].starts_with("//") {
                let start = i;
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
                tokens.push(Token::new(start..i, HighlightTag::Comment));
                continue;
            }

            // Nested block comment `/* ... */`
            if src[i..].starts_with("/*") {
                let start = i;
                i += 2;
                let mut depth = 1usize;
                while i < len && depth > 0 {
                    if src[i..].starts_with("/*") {
                        depth += 1;
                        i += 2;
                    } else if src[i..].starts_with("*/") {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += src[i..].chars().next().map_or(1, char::len_utf8);
                    }
                }
                tokens.push(Token::new(start..i, HighlightTag::Comment));
                continue;
            }

            // Attributes `#[...]` / `#![...]` (string- and bracket-depth-aware, strictly O(N))
            if !no_more_attr_close && (src[i..].starts_with("#[") || src[i..].starts_with("#![")) {
                let start = i;
                let bracket_start = if bytes[i + 1] == b'!' { i + 2 } else { i + 1 };
                let mut j = bracket_start + 1;
                let mut depth = 1usize;
                let mut in_str = false;
                while j < len && depth > 0 {
                    let b = bytes[j];
                    if in_str {
                        if b == b'\\' && j + 1 < len {
                            j += 1;
                            j += src[j..].chars().next().map_or(1, char::len_utf8);
                            continue;
                        }
                        if b == b'"' {
                            in_str = false;
                        }
                        j += src[j..].chars().next().map_or(1, char::len_utf8);
                        continue;
                    }
                    match b {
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
                            j += src[j..].chars().next().map_or(1, char::len_utf8);
                        }
                    }
                }
                if depth == 0 {
                    i = j;
                    tokens.push(Token::new(start..i, HighlightTag::Meta));
                    continue;
                } else {
                    no_more_attr_close = true;
                }
            }

            // Raw string `r#"..."#` or `r"..."`
            if bytes[i] == b'r' && i + 1 < len && (bytes[i + 1] == b'#' || bytes[i + 1] == b'"') {
                let start = i;
                let mut j = i + 1;
                let mut hashes = 0usize;
                while j < len && bytes[j] == b'#' {
                    hashes += 1;
                    j += 1;
                }
                if j < len && bytes[j] == b'"' {
                    j += 1;
                    let closer = format!("\"{}", "#".repeat(hashes));
                    if let Some(rel) = src[j..].find(&closer) {
                        i = j + rel + closer.len();
                    } else {
                        i = len;
                    }
                    tokens.push(Token::new(start..i, HighlightTag::String));
                    continue;
                }
            }

            // Double-quoted string literal `"..."`
            if bytes[i] == b'"' {
                let start = i;
                i += 1;
                while i < len {
                    if bytes[i] == b'\\' && i + 1 < len {
                        i += 1;
                        i += src[i..].chars().next().map_or(1, char::len_utf8);
                    } else if bytes[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        i += src[i..].chars().next().map_or(1, char::len_utf8);
                    }
                }
                tokens.push(Token::new(start..i, HighlightTag::String));
                continue;
            }

            // Lifetime `'static` / `'a` vs char literal `'x'`, `'\''`, `'\u{1F600}'`
            if bytes[i] == b'\'' && i + 1 < len {
                let start = i;
                // Check escaped char literal first (bounded to max 12 bytes so never O(N^2)):
                // handles `'\n'`, `'\''`, `'\x7f'`, `'\u{10FFFF}'`.
                if bytes[i + 1] == b'\\' && i + 3 < len {
                    let esc_char_len = src[i + 2..].chars().next().map_or(1, char::len_utf8);
                    let search_from = i + 2 + esc_char_len;
                    let search_end = src.floor_char_boundary((i + 14).min(len));
                    if search_from < search_end
                        && let Some(rel) = src[search_from..search_end].find('\'')
                    {
                        i = search_from + rel + 1;
                        tokens.push(Token::new(start..i, HighlightTag::String));
                        continue;
                    }
                }
                let next_ch = src[i + 1..].chars().next();
                if let Some(ch) = next_ch {
                    let after_ch = i + 1 + ch.len_utf8();
                    if after_ch < len && bytes[after_ch] == b'\'' {
                        i = after_ch + 1;
                        tokens.push(Token::new(start..i, HighlightTag::String));
                        continue;
                    }
                    if ch.is_ascii_alphabetic() || ch == '_' {
                        i += 1;
                        while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                            i += 1;
                        }
                        tokens.push(Token::new(start..i, HighlightTag::Meta));
                        continue;
                    }
                }
            }

            // Numeric literals (decimal, hex, float, underscore separators)
            if bytes[i].is_ascii_digit() {
                let start = i;
                while i < len
                    && (bytes[i].is_ascii_alphanumeric()
                        || bytes[i] == b'_'
                        || (bytes[i] == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit()))
                {
                    i += 1;
                }
                tokens.push(Token::new(start..i, HighlightTag::Number));
                continue;
            }

            // Identifiers, keywords, macros, types, function calls
            if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
                let start = i;
                while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let word = &src[start..i];

                // Macro invocation `println!`
                if i < len && bytes[i] == b'!' {
                    i += 1;
                    tokens.push(Token::new(start..i, HighlightTag::Meta));
                    continue;
                }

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
                    _ if word.chars().next().is_some_and(char::is_uppercase) => {
                        Some(HighlightTag::TypeName)
                    }
                    _ if i < len && bytes[i] == b'(' => Some(HighlightTag::FunctionName),
                    _ => None,
                };

                if let Some(t) = tag {
                    tokens.push(Token::new(start..i, t));
                }
                continue;
            }

            i += src[i..].chars().next().map_or(1, char::len_utf8);
        }

        tokens
    }
}

/// Rust syntax highlighting extension (`SyntaxField` + automatic Dark/Light palette).
pub fn rust_language() -> Extension {
    language(RustTokenizer)
}

/// Built-in Typst syntax tokenizer supporting headings (`= `), comments (`//`, `/* */`),
/// directives (`#let`, `#set`, `#show`, `#import`, `#if`, `#for`, `#func`), math (`$...$`),
/// raw code (`` `...` ``), bold (`*...*`), labels (`<label>`), references (`@ref`),
/// strings, and numbers with Typst units (`12pt`, `1.5em`).
pub struct TypstTokenizer;

impl SyntaxProvider for TypstTokenizer {
    fn tokenize(&self, doc: &Text) -> Vec<Token> {
        let src = doc.to_string();
        let bytes = src.as_bytes();
        let len = bytes.len();
        let mut tokens = Vec::new();
        let mut i = 0;
        let mut no_more_dollar = false;

        while i < len {
            let at_line_start = i == 0 || bytes[i - 1] == b'\n';

            // Typst heading line `= ...`, `== ...`
            if at_line_start && bytes[i] == b'=' {
                let start = i;
                let mut j = i;
                while j < len && bytes[j] == b'=' {
                    j += 1;
                }
                if j < len && bytes[j] == b' ' {
                    while i < len && bytes[i] != b'\n' {
                        i += 1;
                    }
                    tokens.push(Token::new(start..i, HighlightTag::Heading));
                    continue;
                }
            }

            // Line comment `//`
            if src[i..].starts_with("//") {
                let start = i;
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
                tokens.push(Token::new(start..i, HighlightTag::Comment));
                continue;
            }

            // Block comment `/* ... */`
            if src[i..].starts_with("/*") {
                let start = i;
                if let Some(rel) = src[i + 2..].find("*/") {
                    i = i + 2 + rel + 2;
                } else {
                    i = len;
                }
                tokens.push(Token::new(start..i, HighlightTag::Comment));
                continue;
            }

            // Raw / fenced code `` ```...``` `` or `` `...` ``
            if bytes[i] == b'`' {
                let start = i;
                if src[i..].starts_with("```") {
                    i += 3;
                    if let Some(rel) = src[i..].find("```") {
                        i += rel + 3;
                    } else {
                        i = len;
                    }
                } else {
                    i += 1;
                    if let Some(rel) = src[i..].find('`') {
                        i += rel + 1;
                    } else {
                        i = len;
                    }
                }
                tokens.push(Token::new(start..i, HighlightTag::Monospace));
                continue;
            }

            // Math `$ ... $`
            if bytes[i] == b'$' {
                let start = i;
                i += 1;
                if !no_more_dollar {
                    if let Some(rel) = src[i..].find('$') {
                        i += rel + 1;
                        tokens.push(Token::new(start..i, HighlightTag::Operator));
                    } else {
                        no_more_dollar = true;
                    }
                }
                continue;
            }

            // String `"..."`
            if bytes[i] == b'"' {
                let start = i;
                i += 1;
                while i < len {
                    if bytes[i] == b'\\' && i + 1 < len {
                        i += 1;
                        i += src[i..].chars().next().map_or(1, char::len_utf8);
                    } else if bytes[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        i += src[i..].chars().next().map_or(1, char::len_utf8);
                    }
                }
                tokens.push(Token::new(start..i, HighlightTag::String));
                continue;
            }

            // Typst `#keyword` or `#function`
            if bytes[i] == b'#'
                && i + 1 < len
                && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_')
            {
                let start = i;
                i += 1;
                while i < len
                    && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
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
                tokens.push(Token::new(start..i, tag));
                continue;
            }

            // Reference `@label`
            if bytes[i] == b'@' && i + 1 < len && bytes[i + 1].is_ascii_alphanumeric() {
                let start = i;
                i += 1;
                while i < len
                    && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_')
                {
                    i += 1;
                }
                tokens.push(Token::new(start..i, HighlightTag::Link));
                continue;
            }

            // Label `<name>` (stop immediately at whitespace or newline so never O(N^2))
            if bytes[i] == b'<' && i + 1 < len && bytes[i + 1].is_ascii_alphabetic() {
                let start = i;
                let mut j = i + 1;
                while j < len && bytes[j] != b'>' && !bytes[j].is_ascii_whitespace() {
                    j += src[j..].chars().next().map_or(1, char::len_utf8);
                }
                if j < len && bytes[j] == b'>' {
                    i = j + 1;
                    tokens.push(Token::new(start..i, HighlightTag::Meta));
                    continue;
                }
            }

            // Strong `*bold*` (bounded to current line so never O(N^2))
            if bytes[i] == b'*' {
                let line_end = src[i + 1..].find('\n').map_or(len, |rel| i + 1 + rel);
                if let Some(rel) = src[i + 1..line_end].find('*')
                    && rel > 0
                {
                    let start = i;
                    i = i + 1 + rel + 1;
                    tokens.push(Token::new(start..i, HighlightTag::Strong));
                    continue;
                }
            }

            // Number with optional Typst unit (`12pt`, `1.5em`, `50%`)
            if bytes[i].is_ascii_digit() {
                let start = i;
                while i < len
                    && (bytes[i].is_ascii_digit()
                        || (bytes[i] == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit()))
                {
                    i += 1;
                }
                // Optional unit suffix (`pt`, `mm`, `cm`, `em`, `%`, `fr`, `deg`)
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
                tokens.push(Token::new(start..i, HighlightTag::Number));
                continue;
            }

            i += src[i..].chars().next().map_or(1, char::len_utf8);
        }

        tokens
    }
}

/// Typst syntax highlighting extension (`SyntaxField` + automatic Dark/Light palette).
pub fn typst_language() -> Extension {
    language(TypstTokenizer)
}
