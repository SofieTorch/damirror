//! Pluggable indentation oracle (`IndentContext`, `IndentService`, `IndentServiceFacet`,
//! [`indent_service`], [`indent_service_fn`], [`get_indentation`], [`indent_line_spec`])
//! and smart auto-indentation on input ([`auto_indent`]).

use std::sync::Arc;

use damirror_state::{
    ChangeSpec, EditorState, Extension, Facet, TabSize, Text, TransactionSpec, facet_of,
    transaction_extender,
};

use crate::tree::{SyntaxTree, syntax_tree};

/// Context passed to [`IndentService::line_indent`].
///
/// Always carries the up-to-date document (`doc`) and the exact UTF-8 byte offset
/// `line_start` of the line being indented — including the newly created line on
/// `Enter` inside [`auto_indent`].
pub struct IndentContext<'a> {
    /// Document being indented (post-edit `tr.new_doc()` during `auto_indent`, or
    /// `state.doc()` during `get_indentation`).
    pub doc: &'a Text,
    /// Editor state snapshot for querying facets and fields.
    pub state: &'a EditorState,
    /// UTF-8 byte offset at column 0 of the line being indented.
    pub line_start: usize,
    /// 0-based line index of the line being indented.
    pub line_index: usize,
    /// Active [`TabSize`] in spaces.
    pub tab_size: usize,
}

impl<'a> IndentContext<'a> {
    /// Text of the line being indented (without trailing newline).
    pub fn line_text(&self) -> std::borrow::Cow<'_, str> {
        self.doc.line_text(self.line_index)
    }

    /// Text of the preceding line, if `self.line_index > 0`.
    pub fn prev_line_text(&self) -> Option<std::borrow::Cow<'_, str>> {
        self.line_index
            .checked_sub(1)
            .map(|idx| self.doc.line_text(idx))
    }

    /// Active [`SyntaxTree`] from `self.state`, if a language extension is installed.
    pub fn syntax_tree(&self) -> Option<&'a SyntaxTree> {
        syntax_tree(self.state)
    }
}

/// Language-specific indentation oracle.
///
/// Given an [`IndentContext`] pointing at the start of the target line, returns the
/// desired indentation width in spaces (`Some(spaces)`), or `None` to fall through to
/// lower-precedence services or [`DefaultIndentService`].
pub trait IndentService: Send + Sync + 'static {
    fn line_indent(&self, ctx: &IndentContext<'_>) -> Option<usize>;
}

struct FnIndentService<F>(F);

impl<F> IndentService for FnIndentService<F>
where
    F: Fn(&IndentContext<'_>) -> Option<usize> + Send + Sync + 'static,
{
    fn line_indent(&self, ctx: &IndentContext<'_>) -> Option<usize> {
        (self.0)(ctx)
    }
}

/// Facet collecting active [`IndentService`] providers ordered by `(Precedence, order)`.
pub struct IndentServiceFacet;

impl Facet for IndentServiceFacet {
    type Input = Arc<dyn IndentService>;
    type Output = Vec<Arc<dyn IndentService>>;

    fn combine(inputs: &[&Arc<dyn IndentService>]) -> Vec<Arc<dyn IndentService>> {
        inputs.iter().map(|s| Arc::clone(s)).collect()
    }
}

/// Registers a custom [`IndentService`] as an [`Extension`].
pub fn indent_service(service: impl IndentService) -> Extension {
    facet_of::<IndentServiceFacet>(Arc::new(service))
}

/// Convenience wrapper for closure-based [`IndentService`]s.
pub fn indent_service_fn(
    f: impl Fn(&IndentContext<'_>) -> Option<usize> + Send + Sync + 'static,
) -> Extension {
    indent_service(FnIndentService(f))
}

/// Maximum prefix/suffix bytes inspected per line during indentation heuristics so
/// multi-megabyte minified single lines never allocate megabytes on `Enter` or `}`.
const MAX_INDENT_SCAN_BYTES: usize = 1_024;

/// Returns `(indent_byte_len, visual_cols, first_non_ws_char)` for `line_idx` without
/// allocating the full line.
fn scan_line_start(doc: &Text, line_idx: usize, tab: usize) -> (usize, usize, Option<char>) {
    let info = doc.line_info(line_idx);
    let probe_end =
        doc.floor_char_boundary(info.from.saturating_add(MAX_INDENT_SCAN_BYTES).min(info.to));
    let slice = doc.slice_str(info.from..probe_end);
    let mut byte_len = 0usize;
    let mut cols = 0usize;
    for ch in slice.chars() {
        if ch == ' ' {
            byte_len += 1;
            cols += 1;
        } else if ch == '\t' {
            byte_len += 1;
            cols += tab;
        } else {
            return (byte_len, cols, Some(ch));
        }
    }
    (byte_len, cols, None)
}

/// Returns the last non-whitespace character on `line_idx` without allocating the full line.
fn last_non_ws_on_line(doc: &Text, line_idx: usize) -> Option<char> {
    let info = doc.line_info(line_idx);
    if info.from >= info.to {
        return None;
    }
    let probe_start =
        doc.floor_char_boundary(info.to.saturating_sub(MAX_INDENT_SCAN_BYTES).max(info.from));
    let slice = doc.slice_str(probe_start..info.to);
    slice.trim_end().chars().next_back()
}

/// Built-in indentation oracle that consults [`syntax_tree`] nesting (`BraceBlock`,
/// `ParenGroup`, `BracketGroup`) when available, or falls back to previous-line indent
/// and delimiter heuristics.
pub struct DefaultIndentService;

impl IndentService for DefaultIndentService {
    fn line_indent(&self, ctx: &IndentContext<'_>) -> Option<usize> {
        let tab = ctx.tab_size;
        let (_, _, first_non_ws) = scan_line_start(ctx.doc, ctx.line_index, tab);
        let starts_with_closer = matches!(first_non_ws, Some('}' | ')' | ']'));

        // 1. If a structured SyntaxTree is active, aligned with `ctx.doc`, AND not deferred
        //    on a huge (>256 KB) document, derive indentation from enclosing delimiter blocks.
        if ctx.doc.len_bytes() == ctx.state.doc().len_bytes()
            && let Some(tree) = ctx.syntax_tree()
            && !tree.is_lazy_from_provider()
        {
            let probe = ctx.line_start;
            let mut depth = 0usize;
            for node in tree.ancestors(probe) {
                let is_block = matches!(
                    node.kind.as_ref(),
                    "BraceBlock" | "ParenGroup" | "BracketGroup"
                );
                if is_block && node.range.start < probe && node.range.end >= probe {
                    depth += 1;
                }
            }
            if starts_with_closer && depth > 0 {
                depth -= 1;
            }
            return Some(depth * tab);
        }

        // 2. Fallback heuristic using the preceding line in `ctx.doc` (bounded O(1) scan).
        let Some(prev_idx) = ctx.line_index.checked_sub(1) else {
            return Some(0);
        };
        let (_, base, _) = scan_line_start(ctx.doc, prev_idx, tab);
        let opens = matches!(
            last_non_ws_on_line(ctx.doc, prev_idx),
            Some('{' | '(' | '[')
        );
        let indent = if opens { base + tab } else { base };
        let indent = if starts_with_closer {
            indent.saturating_sub(tab)
        } else {
            indent
        };
        Some(indent)
    }
}

/// Computes the recommended indentation width (in spaces) for the line containing byte
/// offset `pos`, querying registered [`IndentServiceFacet`] providers first and falling
/// back to [`DefaultIndentService`].
pub fn get_indentation(state: &EditorState, pos: usize) -> Option<usize> {
    let doc = state.doc();
    let info = doc.line_info_at(pos.min(doc.len_bytes()));
    let ctx = IndentContext {
        doc,
        state,
        line_start: info.from,
        line_index: info.index,
        tab_size: *state.facet::<TabSize>(),
    };
    for svc in state.facet::<IndentServiceFacet>().iter() {
        if let Some(cols) = svc.line_indent(&ctx) {
            return Some(cols);
        }
    }
    DefaultIndentService.line_indent(&ctx)
}

/// Produces a [`TransactionSpec`] re-indenting `line_idx` to the column computed by
/// [`get_indentation`], or `None` if the line already matches.
pub fn indent_line_spec(state: &EditorState, line_idx: usize) -> Option<TransactionSpec> {
    let doc = state.doc();
    if line_idx >= doc.len_lines() {
        return None;
    }
    let info = doc.line_info(line_idx);
    let desired = get_indentation(state, info.from)?;
    let tab = *state.facet::<TabSize>();
    let (cur_ws_len, _, _) = scan_line_start(doc, line_idx, tab);
    let cur_ws = doc.slice_str(info.from..info.from + cur_ws_len);
    let replacement = " ".repeat(desired);
    if cur_ws.as_ref() == replacement {
        return None;
    }
    Some(
        TransactionSpec::new()
            .changes([ChangeSpec::replace(
                info.from..info.from + cur_ws_len,
                replacement,
            )])
            .scroll_into_view(true),
    )
}

/// Automatically maintains line indentation on `Enter`, consults custom [`IndentServiceFacet`]
/// providers with the new post-`Enter` document and line start, increases indent after `{`,
/// `(`, `[`, splits empty delimiter pairs (`{|}` → indented middle line + aligned closing
/// line), and dedents closing `}`, `)`, `]` typed on an indented whitespace-only line.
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

        let mut single: Option<(usize, usize, usize, usize, char)> = None;
        let mut count = 0usize;
        tr.changes()
            .iter_changes(|from_a, to_a, from_b, to_b, ins| {
                count += 1;
                if count == 1
                    && ins.len() == 1
                    && let Some(ch) = ins.chars().next()
                {
                    single = Some((from_a, to_a, from_b, to_b, ch));
                }
            });
        if count != 1 {
            return None;
        }
        let (_from_a, _to_a, from_b, to_b, inserted) = single?;
        let doc = tr.new_doc();
        let tab = *tr.start_state().facet::<TabSize>();
        let custom_services = tr.start_state().facet::<IndentServiceFacet>();

        // Case 1: Enter (`"\n"`) -> consult custom IndentService on the NEW line in `tr.new_doc()`,
        // preserve indent, indent after openers, and split `{|}`.
        if inserted == '\n' {
            let prev_line_idx = doc.line_of_byte(from_b);
            let prev_info = doc.line_info(prev_line_idx);
            let (base_indent_len, _, _) = scan_line_start(doc, prev_line_idx, tab);
            let base_indent = doc.slice_str(prev_info.from..prev_info.from + base_indent_len);

            let last_non_ws = last_non_ws_on_line(doc, prev_line_idx);
            let opens_block = matches!(last_non_ws, Some('{' | '(' | '['));

            let cur_line_idx = doc.line_of_byte(to_b);
            let cur_info = doc.line_info(cur_line_idx);
            let after_end = doc
                .floor_char_boundary(to_b.saturating_add(MAX_INDENT_SCAN_BYTES).min(cur_info.to));
            let after_cursor = doc.slice_str(to_b.min(after_end)..after_end);
            let next_non_ws = after_cursor.trim_start().chars().next();

            let is_matching_pair = matches!(
                (last_non_ws, next_non_ws),
                (Some('{'), Some('}')) | (Some('('), Some(')')) | (Some('['), Some(']'))
            );

            let custom_cols = if !custom_services.is_empty() {
                let ctx = IndentContext {
                    doc,
                    state: tr.start_state(),
                    line_start: cur_info.from,
                    line_index: cur_line_idx,
                    tab_size: tab,
                };
                custom_services.iter().find_map(|svc| svc.line_indent(&ctx))
            } else {
                None
            };

            let inner_indent = if let Some(cols) = custom_cols {
                " ".repeat(cols)
            } else {
                let mut s = String::with_capacity(base_indent.len() + tab);
                s.push_str(&base_indent);
                if opens_block {
                    for _ in 0..tab {
                        s.push(' ');
                    }
                }
                s
            };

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

        // Case 2: Typing `}`, `)`, or `]` on an otherwise whitespace-only indented line.
        if matches!(inserted, '}' | ')' | ']') {
            let line_idx = doc.line_of_byte(from_b);
            let info = doc.line_info(line_idx);
            let local_start = from_b.saturating_sub(info.from);
            if local_start == 0 || local_start > MAX_INDENT_SCAN_BYTES {
                return None;
            }
            let before = doc.slice_str(info.from..from_b.min(info.to));
            if !before.bytes().all(|b| b == b' ' || b == b'\t') {
                return None;
            }

            if !custom_services.is_empty() {
                let ctx = IndentContext {
                    doc,
                    state: tr.start_state(),
                    line_start: info.from,
                    line_index: line_idx,
                    tab_size: tab,
                };
                if let Some(desired) = custom_services.iter().find_map(|svc| svc.line_indent(&ctx))
                {
                    let replacement = " ".repeat(desired);
                    if before.as_ref() != replacement {
                        let next_cursor = info.from + replacement.len() + (to_b - from_b);
                        return Some(
                            TransactionSpec::new()
                                .replace(info.from..from_b, replacement)
                                .cursor(next_cursor),
                        );
                    }
                    return None;
                }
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
