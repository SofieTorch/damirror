//! Official pluggable autocomplete & slash-command plugin for `damirror` —
//! mirroring `@codemirror/autocomplete`.
//!
//! Built **100% on public `damirror-state` and `damirror-view` APIs**:
//! - [`CompletionSourceFacet`]: register any number of completion sources (language keywords,
//!   snippets, `/` slash commands, emoji pickers) independently.
//! - [`CompletionField`]: tracks open completion items, anchor span, and active selection index.
//! - [`TooltipFacet`]: renders a theme-aware floating dropdown
//!   anchored directly to `from`.
//! - [`autocomplete_keymap()`]: [`Precedence::High`] bindings for `Up`, `Down`, `Enter`, `Tab`,
//!   `Escape`, and `Ctrl-Space` that cleanly fall through when the menu is closed.

use std::ops::Range;
use std::sync::Arc;

use damirror_state::{
    Assoc, EditorState, Extension, Facet, IntoExtension, Precedence, ReadOnly, StateField,
    StateFieldExt, Text, Transaction, TransactionSpec, UserEvent, facet_of,
};
use damirror_view::{EditorView, KeyBinding, ThemeFacet, TooltipFacet, TooltipSpec, keymap};
use gpui::{
    AnyElement, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Styled,
    div, px, rgb, rgba,
};

// ---------------------------------------------------------------------------
// Public Completion Data Types & `CompletionSourceFacet`
// ---------------------------------------------------------------------------

/// Visual badge category for a [`CompletionOption`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CompletionKind {
    #[default]
    Text,
    Keyword,
    Function,
    Snippet,
    Command,
    Variable,
    Type,
}

impl CompletionKind {
    fn badge(self) -> &'static str {
        match self {
            Self::Text => "txt",
            Self::Keyword => "kw",
            Self::Function => "fn",
            Self::Snippet => "snip",
            Self::Command => "/",
            Self::Variable => "var",
            Self::Type => "type",
        }
    }
}

/// One candidate item shown inside the completion menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionOption {
    /// Human-readable label shown in the list.
    pub label: String,
    /// Optional secondary description shown on the right.
    pub detail: Option<String>,
    /// Replacement text inserted over `CompletionResult::from..to`.
    pub apply: String,
    /// Optional UTF-8 byte offset relative to `apply` where the cursor lands after acceptance.
    pub cursor_offset: Option<usize>,
    /// Visual badge category.
    pub kind: CompletionKind,
    /// Higher `boost` sorts earlier among matching items.
    pub boost: i32,
}

impl CompletionOption {
    /// Creates a basic completion option whose `apply` text equals `label`.
    pub fn new(label: impl Into<String>) -> Self {
        let label = label.into();
        Self {
            apply: label.clone(),
            label,
            detail: None,
            cursor_offset: None,
            kind: CompletionKind::Text,
            boost: 0,
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn with_apply(mut self, apply: impl Into<String>) -> Self {
        self.apply = apply.into();
        self
    }

    pub fn with_cursor_offset(mut self, offset: usize) -> Self {
        self.cursor_offset = Some(offset);
        self
    }

    pub fn with_kind(mut self, kind: CompletionKind) -> Self {
        self.kind = kind;
        self
    }

    pub fn with_boost(mut self, boost: i32) -> Self {
        self.boost = boost;
        self
    }
}

/// Context passed to every [`CompletionSource`] when querying completions.
pub struct CompletionContext<'a> {
    /// The up-to-date document text (already reflecting the triggering edit).
    pub doc: &'a Text,
    /// Editor state snapshot (for querying static configuration facets and fields).
    pub state: &'a EditorState,
    /// Document UTF-8 byte offset of the primary cursor.
    pub pos: usize,
    /// `true` when explicitly invoked by the user (e.g., `Ctrl-Space`),
    /// `false` when triggered automatically while typing.
    pub explicit: bool,
}

/// Maximum bytes read before the cursor in [`CompletionContext::line_before`] (protects
/// against multi-MB single-line minified files).
const MAX_LINE_BEFORE_BYTES: usize = 4_096;

/// Maximum bytes scanned backwards in [`CompletionContext::match_before`].
const MAX_MATCH_BEFORE_BYTES: usize = 512;

impl<'a> CompletionContext<'a> {
    /// Returns the text on the current line strictly before `self.pos` (capped to the last
    /// 4 KB on huge single-line files so typing never copies megabytes).
    pub fn line_before(&self) -> String {
        let len = self.doc.len_bytes();
        let pos = self.doc.floor_char_boundary(self.pos.min(len));
        let line = self.doc.line_info_at(pos);
        let start = self
            .doc
            .floor_char_boundary(pos.saturating_sub(MAX_LINE_BEFORE_BYTES).max(line.from));
        self.doc.slice_str(start..pos).into_owned()
    }

    /// Scans backwards from `self.pos` within the current line while `pred(ch)` holds,
    /// returning the matched document byte range if non-empty (bounded to 512 bytes).
    pub fn match_before(&self, pred: impl Fn(char) -> bool) -> Option<Range<usize>> {
        let len = self.doc.len_bytes();
        let pos = self.doc.floor_char_boundary(self.pos.min(len));
        let line = self.doc.line_info_at(pos);
        let scan_from = self
            .doc
            .floor_char_boundary(pos.saturating_sub(MAX_MATCH_BEFORE_BYTES).max(line.from));
        let prefix = self.doc.slice_str(scan_from..pos);
        let mut start = prefix.len();
        for (idx, ch) in prefix.char_indices().rev() {
            if pred(ch) {
                start = idx;
            } else {
                break;
            }
        }
        if start < prefix.len() {
            Some((scan_from + start)..pos)
        } else {
            None
        }
    }
}

/// Result returned by a [`CompletionSource`].
#[derive(Clone, Debug)]
pub struct CompletionResult {
    /// Start document byte offset replaced when accepting an option.
    pub from: usize,
    /// End document byte offset replaced when accepting an option.
    pub to: usize,
    /// Matching options to display.
    pub options: Vec<CompletionOption>,
}

/// A pluggable source of completion candidates.
pub trait CompletionSource: Send + Sync + 'static {
    fn complete(&self, ctx: &CompletionContext<'_>) -> Option<CompletionResult>;
}

struct FnCompletionSource<F>(F);

impl<F> CompletionSource for FnCompletionSource<F>
where
    F: Fn(&CompletionContext<'_>) -> Option<CompletionResult> + Send + Sync + 'static,
{
    fn complete(&self, ctx: &CompletionContext<'_>) -> Option<CompletionResult> {
        (self.0)(ctx)
    }
}

/// Facet collecting all registered [`CompletionSource`]s in precedence order.
pub struct CompletionSourceFacet;

impl Facet for CompletionSourceFacet {
    type Input = Arc<dyn CompletionSource>;
    type Output = Vec<Arc<dyn CompletionSource>>;

    fn combine(inputs: &[&Arc<dyn CompletionSource>]) -> Vec<Arc<dyn CompletionSource>> {
        inputs.iter().map(|s| Arc::clone(s)).collect()
    }
}

/// Registers a [`CompletionSource`] struct as an [`Extension`].
pub fn completion_source(source: impl CompletionSource) -> Extension {
    facet_of::<CompletionSourceFacet>(Arc::new(source))
}

/// Registers a closure-based completion source as an [`Extension`].
pub fn completion_source_fn(
    f: impl Fn(&CompletionContext<'_>) -> Option<CompletionResult> + Send + Sync + 'static,
) -> Extension {
    completion_source(FnCompletionSource(f))
}

// ---------------------------------------------------------------------------
// Completion StateField & Typed Effects
// ---------------------------------------------------------------------------

/// Active open completion menu snapshot stored inside [`CompletionField`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveCompletion {
    pub from: usize,
    pub to: usize,
    pub options: Vec<CompletionOption>,
    pub selected: usize,
    pub explicit: bool,
}

/// Persistent state stored in [`EditorState`] by [`CompletionField`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompletionState {
    pub active: Option<ActiveCompletion>,
    /// Unfiltered option pool retained for pushed/async completions (`SetCompletions`)
    /// so typing and backspacing re-filter cleanly without permanently dropping items.
    pushed_options: Option<Arc<Vec<CompletionOption>>>,
}

/// Effect pushing external / asynchronous completion results (e.g. from an LSP server
/// responding off the UI thread).
#[derive(Clone, Debug)]
pub struct SetCompletions(pub CompletionResult);

/// Builds a [`TransactionSpec`] pushing external / async completion results.
pub fn set_completions_spec(result: CompletionResult) -> TransactionSpec {
    TransactionSpec::new().effect(SetCompletions(result))
}

/// Effect triggering an explicit completion query at the current cursor.
pub struct StartCompletion;

/// Effect dismissing the active completion menu.
pub struct CloseCompletion;

/// Effect moving the highlighted completion item by `delta` (`-1` up, `+1` down).
pub struct MoveCompletionSelection(pub isize);

/// Effect setting the highlighted completion item directly.
pub struct SetCompletionSelection(pub usize);

/// [`StateField`] driving `damirror-autocomplete`.
pub struct CompletionField;

impl StateField for CompletionField {
    type Value = CompletionState;

    fn create(&self, _state: &EditorState) -> CompletionState {
        CompletionState::default()
    }

    fn update(&self, value: CompletionState, tr: &Transaction) -> CompletionState {
        self.update_ref(&value, tr).unwrap_or(value)
    }

    fn update_ref(&self, value: &CompletionState, tr: &Transaction) -> Option<CompletionState> {
        let close_eff = tr.effects_of::<CloseCompletion>().next().is_some();
        let set_sel_eff = tr.effects_of::<SetCompletionSelection>().next();
        let move_sel_eff = tr.effects_of::<MoveCompletionSelection>().next();
        let set_comp_eff = tr.effects_of::<SetCompletions>().next();
        let explicit = tr.effects_of::<StartCompletion>().next().is_some();
        let user_edited = tr.doc_changed()
            && ((tr.is_user_event("input") && !tr.is_user_event("input.paste"))
                || tr.is_user_event("delete"));

        let has_any_effect = close_eff
            || set_sel_eff.is_some()
            || move_sel_eff.is_some()
            || set_comp_eff.is_some()
            || explicit;

        // Zero-copy fast path: when menu is closed and no completion trigger fired, skip cloning
        // and preserve `Arc::ptr_eq` (so `damirror-state` skips re-evaluating `TooltipFacet`!).
        if value.active.is_none()
            && value.pushed_options.is_none()
            && !has_any_effect
            && !user_edited
        {
            return None;
        }

        if close_eff {
            if value.active.is_none() && value.pushed_options.is_none() {
                return None;
            }
            return Some(CompletionState::default());
        }

        if let Some(SetCompletionSelection(idx)) = set_sel_eff {
            let ac = value.active.as_ref()?;
            if ac.options.is_empty() {
                return None;
            }
            let next_sel = (*idx).min(ac.options.len() - 1);
            if next_sel == ac.selected {
                return None;
            }
            let mut next = value.clone();
            if let Some(next_ac) = &mut next.active {
                next_ac.selected = next_sel;
            }
            return Some(next);
        }

        if let Some(MoveCompletionSelection(delta)) = move_sel_eff {
            let ac = value.active.as_ref()?;
            if ac.options.is_empty() {
                return None;
            }
            let len = ac.options.len() as i128;
            let next_sel = ((ac.selected as i128 + *delta as i128).rem_euclid(len)) as usize;
            if next_sel == ac.selected {
                return None;
            }
            let mut next = value.clone();
            if let Some(next_ac) = &mut next.active {
                next_ac.selected = next_sel;
            }
            return Some(next);
        }

        if let Some(SetCompletions(res)) = set_comp_eff {
            let doc = tr.new_doc();
            let len = doc.len_bytes();
            let from = doc.floor_char_boundary(res.from.min(len));
            let to = doc.floor_char_boundary(res.to.min(len)).max(from);
            if res.options.is_empty() {
                return Some(CompletionState::default());
            }
            let mut options = res.options.clone();
            options.sort_by(|a, b| b.boost.cmp(&a.boost).then_with(|| a.label.cmp(&b.label)));
            let prev_label = value
                .active
                .as_ref()
                .and_then(|ac| ac.options.get(ac.selected))
                .map(|o| o.label.as_str());
            let selected = prev_label
                .and_then(|lbl| options.iter().position(|o| o.label == lbl))
                .unwrap_or(0);
            let pushed_pool = Arc::new(options.clone());
            return Some(CompletionState {
                pushed_options: Some(pushed_pool),
                active: Some(ActiveCompletion {
                    from,
                    to,
                    options,
                    selected,
                    explicit: true,
                }),
            });
        }

        if explicit || user_edited {
            let sel = tr.new_selection().main();
            if !sel.is_empty() {
                return if value.active.is_some() || value.pushed_options.is_some() {
                    Some(CompletionState::default())
                } else {
                    None
                };
            }
            let doc = tr.new_doc();
            let doc_len = doc.len_bytes();
            let pos = sel.head;
            let start_state = tr.start_state();
            let sources = tr.facet::<CompletionSourceFacet>();
            let ctx = CompletionContext {
                doc,
                state: start_state,
                pos,
                explicit,
            };

            let mut best_from = pos;
            let mut best_to = pos;
            let mut merged: Vec<CompletionOption> = Vec::new();
            let mut found_any = false;

            for src in sources.iter() {
                if let Some(res) = src.complete(&ctx)
                    && !res.options.is_empty()
                {
                    let safe_from = doc.floor_char_boundary(res.from.min(doc_len));
                    let safe_to = doc.floor_char_boundary(res.to.min(doc_len)).max(safe_from);
                    if !found_any || safe_from < best_from {
                        best_from = safe_from;
                        best_to = safe_to;
                        found_any = true;
                    }
                    merged.extend(res.options);
                }
            }

            if found_any {
                merged.sort_by(|a, b| b.boost.cmp(&a.boost).then_with(|| a.label.cmp(&b.label)));
                let prev_label = value
                    .active
                    .as_ref()
                    .and_then(|ac| ac.options.get(ac.selected))
                    .map(|o| o.label.as_str());
                let selected = prev_label
                    .and_then(|lbl| merged.iter().position(|o| o.label == lbl))
                    .unwrap_or(0);
                return Some(CompletionState {
                    pushed_options: None,
                    active: Some(ActiveCompletion {
                        from: best_from,
                        to: best_to,
                        options: merged,
                        selected,
                        explicit,
                    }),
                });
            }

            if user_edited
                && let Some(prev) = value.active.as_ref()
                && let Some(all_pushed) = value.pushed_options.as_ref()
            {
                // Keep pushed async/LSP completions open and client-filtered while the
                // user continues typing or backspacing within the completion prefix until
                // the next `SetCompletions` response arrives.
                let desc = tr.changes().desc();
                let new_from = doc.floor_char_boundary(desc.map_pos(prev.from, Assoc::Before));
                if pos >= new_from && doc.line_of_byte(pos) == doc.line_of_byte(new_from) {
                    let query = doc.slice_str(new_from..pos).to_lowercase();
                    let prev_label = prev.options.get(prev.selected).map(|o| o.label.as_str());
                    let filtered: Vec<CompletionOption> = all_pushed
                        .iter()
                        .filter(|o| query.is_empty() || o.label.to_lowercase().contains(&query))
                        .cloned()
                        .collect();
                    if !filtered.is_empty() {
                        let selected = prev_label
                            .and_then(|lbl| filtered.iter().position(|o| o.label == lbl))
                            .unwrap_or(0);
                        return Some(CompletionState {
                            pushed_options: Some(Arc::clone(all_pushed)),
                            active: Some(ActiveCompletion {
                                from: new_from,
                                to: pos,
                                options: filtered,
                                selected,
                                explicit: prev.explicit,
                            }),
                        });
                    }
                }
            }

            return if value.active.is_some() || value.pushed_options.is_some() {
                Some(CompletionState::default())
            } else {
                None
            };
        }

        // If cursor moved away or doc changed non-interactively (e.g. undo/redo), close cleanly.
        if (tr.doc_changed() || tr.selection_changed())
            && (value.active.is_some() || value.pushed_options.is_some())
        {
            return Some(CompletionState::default());
        }

        None
    }
}

// ---------------------------------------------------------------------------
// Commands & Keymap
// ---------------------------------------------------------------------------

/// Builds a [`TransactionSpec`] accepting completion option `index` (or the active selected option).
pub fn accept_completion_spec(
    state: &EditorState,
    index: Option<usize>,
) -> Option<TransactionSpec> {
    let ac = state.try_field::<CompletionField>()?.active.as_ref()?;
    let idx = index.unwrap_or(ac.selected);
    let opt = ac.options.get(idx)?;

    let doc = state.doc();
    let doc_len = doc.len_bytes();
    let from = doc.floor_char_boundary(ac.from.min(doc_len));
    let to = doc.floor_char_boundary(ac.to.min(doc_len)).max(from);

    let cursor_offset = opt
        .cursor_offset
        .map(|o| opt.apply.floor_char_boundary(o.min(opt.apply.len())))
        .unwrap_or(opt.apply.len());
    let new_cursor = from + cursor_offset;

    Some(
        TransactionSpec::new()
            .replace(from..to, opt.apply.clone())
            .cursor(new_cursor)
            .effect(CloseCompletion)
            .user_event(UserEvent::input_type())
            .scroll_into_view(true),
    )
}

/// High-precedence keymap for navigating and accepting completions (`Down`, `Up`, `Enter`, `Tab`,
/// `Escape`, `Ctrl-Space`). All menu keys return `false` when no menu is open so normal editor
/// keybindings run untouched.
pub fn autocomplete_keymap() -> Extension {
    keymap([
        KeyBinding::new("Down", |view, _, cx| {
            let is_open = view
                .state()
                .try_field::<CompletionField>()
                .and_then(|c| c.active.as_ref())
                .is_some();
            if is_open {
                let _ = view.dispatch(
                    TransactionSpec::new().effect(MoveCompletionSelection(1)),
                    cx,
                );
                true
            } else {
                false
            }
        }),
        KeyBinding::new("Up", |view, _, cx| {
            let is_open = view
                .state()
                .try_field::<CompletionField>()
                .and_then(|c| c.active.as_ref())
                .is_some();
            if is_open {
                let _ = view.dispatch(
                    TransactionSpec::new().effect(MoveCompletionSelection(-1)),
                    cx,
                );
                true
            } else {
                false
            }
        }),
        KeyBinding::new("Enter", |view, _, cx| {
            if *view.state().facet::<ReadOnly>() {
                let is_open = view
                    .state()
                    .try_field::<CompletionField>()
                    .and_then(|c| c.active.as_ref())
                    .is_some();
                if is_open {
                    let _ = view.dispatch(TransactionSpec::new().effect(CloseCompletion), cx);
                }
                return false;
            }
            if let Some(spec) = accept_completion_spec(view.state(), None) {
                let _ = view.dispatch(spec, cx);
                true
            } else {
                false
            }
        }),
        KeyBinding::new("Tab", |view, _, cx| {
            if *view.state().facet::<ReadOnly>() {
                let is_open = view
                    .state()
                    .try_field::<CompletionField>()
                    .and_then(|c| c.active.as_ref())
                    .is_some();
                if is_open {
                    let _ = view.dispatch(TransactionSpec::new().effect(CloseCompletion), cx);
                }
                return false;
            }
            if let Some(spec) = accept_completion_spec(view.state(), None) {
                let _ = view.dispatch(spec, cx);
                true
            } else {
                false
            }
        }),
        KeyBinding::new("Escape", |view, _, cx| {
            let is_open = view
                .state()
                .try_field::<CompletionField>()
                .and_then(|c| c.active.as_ref())
                .is_some();
            if is_open {
                let _ = view.dispatch(TransactionSpec::new().effect(CloseCompletion), cx);
                true
            } else {
                false
            }
        }),
        KeyBinding::new("Ctrl-Space", |view, _, cx| {
            let _ = view.dispatch(TransactionSpec::new().effect(StartCompletion), cx);
            true
        }),
    ])
    .with_precedence(Precedence::High)
}

// ---------------------------------------------------------------------------
// Floating Dropdown Rendering via `TooltipFacet`
// ---------------------------------------------------------------------------

fn render_completion_tooltip(
    ac: &ActiveCompletion,
    state: &EditorState,
    view: &gpui::Entity<EditorView>,
) -> AnyElement {
    let is_dark = state.facet::<ThemeFacet>().background.l < 0.5;
    let (bg, border, fg, muted, sel_bg, sel_fg, badge_bg, badge_fg) = if is_dark {
        (
            rgb(0x181825),
            rgb(0x45475a),
            rgb(0xcdd6f4),
            rgb(0x6c7086),
            rgb(0x313244),
            rgb(0xffffff),
            rgba(0x89b4fa28),
            rgb(0x89b4fa),
        )
    } else {
        (
            rgb(0xffffff),
            rgb(0xd0d7de),
            rgb(0x24292f),
            rgb(0x6e7781),
            rgb(0xddf4ff),
            rgb(0x0969da),
            rgba(0x0969da1a),
            rgb(0x0969da),
        )
    };

    let visible_max = 8usize;
    let start_idx = if ac.selected >= visible_max {
        ac.selected + 1 - visible_max
    } else {
        0
    };
    let end_idx = (start_idx + visible_max).min(ac.options.len());

    let mut menu = div()
        .flex()
        .flex_col()
        .w(px(280.0))
        .p(px(5.0))
        .gap(px(2.0))
        .rounded(px(8.0))
        .bg(bg)
        .border_1()
        .border_color(border);

    for idx in start_idx..end_idx {
        let opt = &ac.options[idx];
        let is_selected = idx == ac.selected;
        let ed = view.clone();

        let mut row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                let fh = ed.read(cx).focus_handle().clone();
                window.focus(&fh, cx);
                ed.update(cx, |v, cx| {
                    if let Some(spec) = accept_completion_spec(v.state(), Some(idx)) {
                        let _ = v.dispatch(spec, cx);
                    }
                });
            });

        if is_selected {
            row = row.bg(sel_bg).text_color(sel_fg);
        } else {
            row = row.text_color(fg);
        }

        row = row.child(
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .child(
                    div()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(badge_bg)
                        .text_size(px(10.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(badge_fg)
                        .child(opt.kind.badge()),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(if is_selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .child(opt.label.clone()),
                ),
        );

        if let Some(detail) = &opt.detail {
            row = row.child(
                div()
                    .text_size(px(11.0))
                    .text_color(muted)
                    .child(detail.clone()),
            );
        }

        menu = menu.child(row);
    }

    menu = menu.child(
        div()
            .px(px(8.0))
            .pt(px(4.0))
            .mt(px(2.0))
            .border_t_1()
            .border_color(border)
            .text_size(px(10.0))
            .text_color(muted)
            .child("↑↓ navigate  ·  Enter / Tab accept  ·  Esc close"),
    );

    menu.into_any_element()
}

/// Core autocomplete extension: mounts [`CompletionField`], wires its dynamic
/// [`TooltipFacet`] dropdown, and installs [`autocomplete_keymap()`].
///
/// Pair with one or more [`completion_source`] / [`completion_source_fn`] extensions.
pub fn autocomplete() -> Extension {
    let field_ext = StateFieldExt::new(CompletionField).provide_opt::<TooltipFacet>(|comp_state| {
        let ac = comp_state.active.clone()?;
        let pos = ac.from;
        Some(TooltipSpec::below(pos, move |state, view, _window, _cx| {
            render_completion_tooltip(&ac, state, view)
        }))
    });

    (field_ext, autocomplete_keymap()).into_extension()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slash_source() -> Extension {
        completion_source_fn(|ctx| {
            let range = ctx.match_before(|c| c == '/' || c.is_ascii_alphanumeric())?;
            let typed = ctx.doc.slice_str(range.clone());
            if !typed.starts_with('/') {
                return None;
            }
            let query = &typed[1..].to_lowercase();
            let all = vec![
                CompletionOption::new("Flashcard")
                    .with_detail("Card block")
                    .with_kind(CompletionKind::Command)
                    .with_apply("#flashcard(q: \"\", a: \"\")")
                    .with_cursor_offset(15),
                CompletionOption::new("Task")
                    .with_detail("Checkbox")
                    .with_kind(CompletionKind::Command)
                    .with_apply("- [ ] "),
                CompletionOption::new("Code")
                    .with_detail("Rust block")
                    .with_kind(CompletionKind::Snippet)
                    .with_apply("```rust\n\n```")
                    .with_cursor_offset(8),
            ];
            let options: Vec<_> = all
                .into_iter()
                .filter(|o| query.is_empty() || o.label.to_lowercase().contains(query))
                .collect();
            Some(CompletionResult {
                from: range.start,
                to: range.end,
                options,
            })
        })
    }

    #[test]
    fn autocomplete_triggers_filters_cycles_and_accepts() {
        let state = EditorState::create("", (autocomplete(), slash_source()));

        // Typing `/` opens all 3 slash options and activates TooltipFacet.
        let state = state
            .update(
                TransactionSpec::new()
                    .insert(0, "/")
                    .cursor(1)
                    .user_event(UserEvent::input_type()),
            )
            .unwrap()
            .into_state();
        let ac = state.field::<CompletionField>().active.as_ref().unwrap();
        assert_eq!(ac.options.len(), 3);
        assert_eq!(ac.selected, 0);
        assert_eq!(state.facet::<TooltipFacet>().len(), 1);

        // Down arrow moves selection from 0 -> 1; Up wraps 0 -> 2.
        let state = state
            .update(TransactionSpec::new().effect(MoveCompletionSelection(1)))
            .unwrap()
            .into_state();
        assert_eq!(
            state
                .field::<CompletionField>()
                .active
                .as_ref()
                .unwrap()
                .selected,
            1
        );

        // Typing `fl` filters down to "Flashcard" (with custom cursor_offset = 15!).
        let state = state
            .update(
                TransactionSpec::new()
                    .insert(1, "fl")
                    .cursor(3)
                    .user_event(UserEvent::input_type()),
            )
            .unwrap()
            .into_state();
        let ac = state.field::<CompletionField>().active.as_ref().unwrap();
        assert_eq!(ac.options.len(), 1);
        assert_eq!(ac.options[0].label, "Flashcard");

        // Accepting replaces `/fl` with `#flashcard(q: "", a: "")`, lands cursor inside `q: "|"`,
        // and closes the completion menu.
        let accept = accept_completion_spec(&state, None).unwrap();
        let state = state.update(accept).unwrap().into_state();
        assert_eq!(state.doc().to_string(), "#flashcard(q: \"\", a: \"\")");
        assert_eq!(state.selection().main().head, 15);
        assert!(state.field::<CompletionField>().active.is_none());
        assert!(state.facet::<TooltipFacet>().is_empty());
    }

    #[test]
    fn explicit_trigger_and_escape_close() {
        let state = EditorState::create("/t", (autocomplete(), slash_source()));
        let state = state
            .update(TransactionSpec::new().cursor(2).effect(StartCompletion))
            .unwrap()
            .into_state();
        assert_eq!(
            state
                .field::<CompletionField>()
                .active
                .as_ref()
                .unwrap()
                .options[0]
                .label,
            "Task"
        );

        let state = state
            .update(TransactionSpec::new().effect(CloseCompletion))
            .unwrap()
            .into_state();
        assert!(state.field::<CompletionField>().active.is_none());
    }

    #[test]
    fn pushed_async_completions_open_narrow_and_accept_cleanly() {
        // No synchronous CompletionSource registered (pure LSP / async completion workflow).
        let state = EditorState::create_with_selection(
            "fn pr",
            damirror_state::EditorSelection::cursor(5),
            autocomplete(),
        );

        let state = state
            .update(set_completions_spec(CompletionResult {
                from: 3,
                to: 5,
                options: vec![
                    CompletionOption::new("println!").with_boost(5),
                    CompletionOption::new("print!"),
                    CompletionOption::new("process"),
                ],
            }))
            .unwrap()
            .into_state();
        let ac = state.field::<CompletionField>().active.as_ref().unwrap();
        assert_eq!(ac.options.len(), 3);
        assert_eq!(ac.options[0].label, "println!");

        // While waiting for the next LSP response, typing `in` narrows client-side without closing!
        let narrowed = state
            .update(
                TransactionSpec::new()
                    .insert(5, "in")
                    .cursor(7)
                    .user_event(UserEvent::input_type()),
            )
            .unwrap()
            .into_state();
        let ac = narrowed.field::<CompletionField>().active.as_ref().unwrap();
        assert_eq!(ac.from, 3);
        assert_eq!(ac.to, 7);
        assert_eq!(ac.options.len(), 2);

        let accepted = narrowed
            .update(accept_completion_spec(&narrowed, None).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(accepted.doc().to_string(), "fn println!");
        assert!(accepted.field::<CompletionField>().active.is_none());
    }
}
