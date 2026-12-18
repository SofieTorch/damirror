//! Smart auto-indentation on newline and closing-brace dedent ([`auto_indent`]),
//! mirroring CodeMirror 6's `indentOnInput`.

use damirror_state::{Extension, TabSize, TransactionSpec, transaction_extender};

/// Automatically maintains line indentation on `Enter`, increases indent after `{`, `(`,
/// and `[`, splits empty delimiter pairs (`{|}` → indented middle line + aligned closing
/// line), and dedents closing `}`, `)`, `]` typed on an indented line.
pub fn auto_indent() -> Extension {
    transaction_extender(|tr| {
        if !tr.doc_changed() || !tr.is_user_event("input.type") {
            return None;
        }
        if tr.start_state().selection().ranges().len() != 1
            || tr.new_selection().ranges().len() != 1
        {
            return None;
        }

        let mut single: Option<(usize, usize, usize, usize, String)> = None;
        let mut count = 0usize;
        tr.changes()
            .iter_changes(|from_a, to_a, from_b, to_b, ins| {
                count += 1;
                if count == 1 {
                    single = Some((from_a, to_a, from_b, to_b, ins.to_owned()));
                }
            });
        if count != 1 {
            return None;
        }
        let (_from_a, _to_a, from_b, to_b, inserted) = single?;
        let doc = tr.new_doc();
        let tab = *tr.start_state().facet::<TabSize>();

        // Case 1: Enter (`"\n"`) -> preserve indent, indent after openers, split `{|}`.
        if inserted == "\n" {
            let prev_line_idx = doc.line_of_byte(from_b);
            let prev_text = doc.line_text(prev_line_idx);
            let base_indent_len = prev_text
                .bytes()
                .take_while(|&b| b == b' ' || b == b'\t')
                .count();
            let base_indent = &prev_text[..base_indent_len];

            let trimmed_prev = prev_text.trim_end();
            let last_non_ws = trimmed_prev.chars().next_back();
            let opens_block = matches!(last_non_ws, Some('{' | '(' | '['));

            let cur_line_idx = doc.line_of_byte(to_b);
            let cur_info = doc.line_info(cur_line_idx);
            let cur_text = doc.line_text(cur_line_idx);
            let after_cursor = &cur_text[(to_b - cur_info.from).min(cur_text.len())..];
            let next_non_ws = after_cursor.trim_start().chars().next();

            let is_matching_pair = matches!(
                (last_non_ws, next_non_ws),
                (Some('{'), Some('}')) | (Some('('), Some(')')) | (Some('['), Some(']'))
            );

            let mut inner_indent = String::with_capacity(base_indent.len() + tab);
            inner_indent.push_str(base_indent);
            if opens_block {
                for _ in 0..tab {
                    inner_indent.push(' ');
                }
            }

            if is_matching_pair {
                let cursor_pos = to_b + inner_indent.len();
                let insert_text = format!("{inner_indent}\n{base_indent}");
                return Some(
                    TransactionSpec::new()
                        .insert(to_b, insert_text)
                        .cursor(cursor_pos),
                );
            }

            if !inner_indent.is_empty() {
                let cursor_pos = to_b + inner_indent.len();
                return Some(
                    TransactionSpec::new()
                        .insert(to_b, inner_indent)
                        .cursor(cursor_pos),
                );
            }
            return None;
        }

        // Case 2: Typing `}`, `)`, or `]` on an otherwise whitespace-only indented line -> dedent by 1 tab stop.
        if matches!(inserted.as_str(), "}" | ")" | "]") {
            let line_idx = doc.line_of_byte(from_b);
            let info = doc.line_info(line_idx);
            let local_start = from_b.saturating_sub(info.from);
            if local_start == 0 {
                return None;
            }
            let line_text = doc.line_text(line_idx);
            let before = &line_text[..local_start.min(line_text.len())];
            if !before.bytes().all(|b| b == b' ' || b == b'\t') {
                return None;
            }
            let remove_len = if before.ends_with('\t') {
                1
            } else {
                before.len().min(tab)
            };
            if remove_len > 0 {
                let del_from = from_b - remove_len;
                let next_cursor = to_b - remove_len;
                return Some(
                    TransactionSpec::new()
                        .delete(del_from..from_b)
                        .cursor(next_cursor),
                );
            }
        }

        None
    })
}
