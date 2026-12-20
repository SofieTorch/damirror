//! View-layer diagnostic decorations (wavy squiggles), hover tooltips with quick-fix
//! buttons, clickable severity gutter, docked diagnostics panel, keybindings, and [`lint`].

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use damirror_state::{
    EditorState, Extension, IntoExtension, LineInfo, RangeEntry, RangeSet, Text, TransactionSpec,
    facet_of,
};
use damirror_view::{
    Decoration, EditorTheme, EditorView, Gutter, GutterMarker, KeyBinding, MarkStyle, Panel,
    PanelPosition, ThemeFacet, TooltipSpec, ViewPlugin, ViewUpdate, Viewport, gutter,
    hover_tooltip, keymap, view_plugin,
};
use gpui::{
    AnyElement, App, Context, CursorStyle, Entity, FontWeight, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Pixels, Styled, Task, UnderlineStyle, Window, div, px,
    rgb, rgba,
};

use crate::diagnostic::{Diagnostic, FnLintSource, LintSource, Severity};
use crate::state::{
    AsyncLinterIdsFacet, CloseLintPanel, ForceLint, LintField, OpenLintPanel, SetAsyncDiagnostics,
    ToggleLintPanel, jump_to_diagnostic_spec, lint_field, next_diagnostic_spec,
    previous_diagnostic_spec,
};

// ---------------------------------------------------------------------------
// Theme-Adaptive Severity Palette
// ---------------------------------------------------------------------------

fn severity_colors(severity: Severity, is_dark: bool) -> (Hsla, Hsla) {
    match (severity, is_dark) {
        (Severity::Error, true) => (rgb(0xf38ba8).into(), rgba(0xf38ba81e).into()),
        (Severity::Warning, true) => (rgb(0xf9e2af).into(), rgba(0xf9e2af1a).into()),
        (Severity::Info, true) => (rgb(0x89b4fa).into(), rgba(0x89b4fa18).into()),
        (Severity::Hint, true) => (rgb(0x94e2d5).into(), rgba(0x94e2d514).into()),
        (Severity::Error, false) => (rgb(0xcf222e).into(), rgba(0xcf222e14).into()),
        (Severity::Warning, false) => (rgb(0x9a6700).into(), rgba(0xbf870016).into()),
        (Severity::Info, false) => (rgb(0x0969da).into(), rgba(0x0969da12).into()),
        (Severity::Hint, false) => (rgb(0x57606a).into(), rgba(0x57606a10).into()),
    }
}

/// Ensures even zero-width point diagnostics render a visible 1-character underline when possible.
fn underline_range(doc: &Text, diag: &Diagnostic) -> Option<std::ops::Range<usize>> {
    let len = doc.len_bytes();
    if len == 0 {
        return None;
    }
    let start = doc.floor_char_boundary(diag.range.start.min(len));
    let mut end = doc.floor_char_boundary(diag.range.end.min(len));
    if start < end {
        return Some(start..end);
    }
    // Zero-width diagnostic: underline the next character (or previous character at EOF).
    if start < len {
        end = doc.next_grapheme(start);
        if end > start {
            return Some(start..end);
        }
    } else if start > 0 {
        let prev = doc.prev_grapheme(start);
        if start > prev {
            return Some(prev..start);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Wavy Squiggle ViewPlugin (`lint_decorations()`)
// ---------------------------------------------------------------------------

const MAX_VISIBLE_SQUIGGLES: usize = 2_000;
const MAX_HOVER_DIAGNOSTICS: usize = 16;

fn clamp_range_to_doc(doc: &Text, range: std::ops::Range<usize>) -> std::ops::Range<usize> {
    let len = doc.len_bytes();
    let start = doc.floor_char_boundary(range.start.min(len));
    let end = doc.floor_char_boundary(range.end.min(len)).max(start);
    start..end
}

struct LintDecorationsPlugin;

impl ViewPlugin for LintDecorationsPlugin {
    fn decorations(
        &self,
        state: &EditorState,
        viewport: Viewport,
        _is_focused: bool,
    ) -> Option<RangeSet<Decoration>> {
        let lint_state = state.try_field::<LintField>()?;
        if lint_state.diagnostics().is_empty() {
            return None;
        }
        let doc = state.doc();
        let is_dark = state.facet::<ThemeFacet>().background.l < 0.5;
        let has_viewport = viewport.to > viewport.from;
        let mut entries = Vec::new();

        let mut push_diag = |diag: &Diagnostic| -> bool {
            let Some(range) = underline_range(doc, diag) else {
                return true;
            };
            if has_viewport && (range.end < viewport.from || range.start > viewport.to) {
                return true;
            }
            let (fg, bg) = severity_colors(diag.severity, is_dark);
            let style = MarkStyle::default()
                .with_background(bg)
                .with_underline(UnderlineStyle {
                    thickness: px(1.5),
                    color: Some(fg),
                    wavy: true,
                });
            entries.push(RangeEntry::new(
                range.start,
                range.end,
                Decoration::Mark(style),
            ));
            entries.len() < MAX_VISIBLE_SQUIGGLES
        };

        if has_viewport {
            lint_state.for_each_overlapping(viewport.from..viewport.to, push_diag);
        } else {
            for diag in lint_state.diagnostics().iter().take(MAX_VISIBLE_SQUIGGLES) {
                if !push_diag(diag) {
                    break;
                }
            }
        }

        if entries.is_empty() {
            None
        } else {
            Some(RangeSet::of(entries))
        }
    }
}

/// Renders viewport-sliced wavy underlines and subtle background tints for active diagnostics.
pub fn lint_decorations() -> Extension {
    view_plugin(|_, _| LintDecorationsPlugin)
}

// ---------------------------------------------------------------------------
// Hover Tooltip (`lint_tooltip()`)
// ---------------------------------------------------------------------------

/// Registers a [`hover_tooltip`] provider that displays a floating diagnostic card
/// (with severity icon, message, source tag, and clickable quick-fix buttons) whenever
/// the pointer hovers over a diagnostic span.
pub fn lint_tooltip() -> Extension {
    hover_tooltip(|state, pos| {
        let lint_state = state.try_field::<LintField>()?;
        let mut iter = lint_state.diagnostics_at(pos);
        let matching: Vec<Diagnostic> =
            iter.by_ref().take(MAX_HOVER_DIAGNOSTICS).cloned().collect();
        if matching.is_empty() {
            return None;
        }
        let overflow = iter.take(1_000).count();
        let anchor_pos = matching[0].range.start;
        Some(TooltipSpec::below(
            anchor_pos,
            move |state, view, _window, _cx| {
                render_diagnostic_tooltip(&matching, overflow, state, view)
            },
        ))
    })
}

fn render_diagnostic_tooltip(
    diags: &[Diagnostic],
    overflow: usize,
    state: &EditorState,
    view: &Entity<EditorView>,
) -> AnyElement {
    let theme = state.facet::<ThemeFacet>();
    let is_dark = theme.background.l < 0.5;
    let (card_bg, card_border, fg, muted, btn_bg, btn_border) = if is_dark {
        (
            rgb(0x1e1e2e),
            rgb(0x45475a),
            rgb(0xcdd6f4),
            rgb(0x9399b2),
            rgb(0x313244),
            rgb(0x585b70),
        )
    } else {
        (
            rgb(0xffffff),
            rgb(0xd0d7de),
            rgb(0x24292f),
            rgb(0x57606a),
            rgb(0xf6f8fa),
            rgb(0xd0d7de),
        )
    };

    let mut container = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .max_w(px(440.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(6.0))
        .bg(card_bg)
        .border_1()
        .border_color(card_border)
        .text_size(px(12.5))
        .text_color(fg);

    for diag in diags {
        let (sev_color, _) = severity_colors(diag.severity, is_dark);

        let mut header = div()
            .flex()
            .flex_row()
            .items_start()
            .gap(px(6.0))
            .child(
                div()
                    .font_family(theme.font_family.clone())
                    .text_color(sev_color)
                    .font_weight(FontWeight::BOLD)
                    .child(diag.severity.icon()),
            )
            .child(div().flex_1().child(diag.message.clone()));

        if let Some(source) = &diag.source {
            header = header.child(
                div()
                    .text_size(px(11.0))
                    .text_color(muted)
                    .child(format!("[{source}]")),
            );
        }

        let mut entry = div().flex().flex_col().gap(px(4.0)).child(header);

        if !diag.actions.is_empty() {
            let mut action_row = div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(6.0))
                .pl(px(16.0));
            for action in &diag.actions {
                let apply_fn = action.apply.clone();
                let diag_range = diag.range.clone();
                let view_for_click = view.clone();
                action_row = action_row.child(
                    div()
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(btn_bg)
                        .border_1()
                        .border_color(btn_border)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(sev_color)
                        .cursor(CursorStyle::PointingHand)
                        .on_mouse_down(MouseButton::Left, move |_ev, _window, cx| {
                            view_for_click.update(cx, |v, cx| {
                                let cur_state = v.state().clone();
                                let safe_range =
                                    clamp_range_to_doc(cur_state.doc(), diag_range.clone());
                                if let Some(spec) = (apply_fn)(&cur_state, safe_range) {
                                    let _ = v.dispatch(spec, cx);
                                }
                            });
                        })
                        .child(action.name.clone()),
                );
            }
            entry = entry.child(action_row);
        }

        container = container.child(entry);
    }

    if overflow > 0 {
        container = container.child(
            div()
                .text_size(px(11.0))
                .text_color(muted)
                .child(format!("+{overflow} more diagnostics at this position")),
        );
    }

    container.into_any_element()
}

// ---------------------------------------------------------------------------
// Clickable Severity Gutter (`lint_gutter()`)
// ---------------------------------------------------------------------------

struct LintGutter;

impl Gutter for LintGutter {
    fn width(&self, _state: &EditorState, _theme: &EditorTheme) -> Pixels {
        px(18.0)
    }

    fn align_right(&self) -> bool {
        false
    }

    fn marker(
        &self,
        state: &EditorState,
        line_info: LineInfo,
        _is_active_line: bool,
        theme: &EditorTheme,
    ) -> Option<GutterMarker> {
        let lint_state = state.try_field::<LintField>()?;
        let sev = lint_state.max_severity_in(line_info.from..line_info.to)?;
        let is_dark = theme.background.l < 0.5;
        let (color, _) = severity_colors(sev, is_dark);
        Some(
            GutterMarker::text(sev.icon())
                .with_color(color)
                .with_font_weight(FontWeight::BOLD),
        )
    }

    fn on_click(
        &self,
        line_info: LineInfo,
        view: &mut EditorView,
        _window: &mut Window,
        cx: &mut Context<EditorView>,
    ) -> bool {
        let state = view.state().clone();
        let Some(lint_state) = state.try_field::<LintField>() else {
            return false;
        };
        let Some(diag) = lint_state.first_diagnostic_in(line_info.from..line_info.to) else {
            return false;
        };
        let spec = jump_to_diagnostic_spec(diag).effect(OpenLintPanel);
        let _ = view.dispatch(spec, cx);
        true
    }
}

/// Clickable gutter column displaying the highest severity icon (`●`, `▲`, `○`, `◆`)
/// for each line with diagnostics. Clicking a marker jumps to that diagnostic and opens
/// the diagnostics panel.
pub fn lint_gutter() -> Extension {
    gutter(LintGutter)
}

// ---------------------------------------------------------------------------
// Docked Bottom Diagnostics Panel (`LintPanel`)
// ---------------------------------------------------------------------------

pub(crate) struct LintPanel;

impl Panel for LintPanel {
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
        let theme = state.facet::<ThemeFacet>();
        let is_dark = theme.background.l < 0.5;
        let (bg, border, fg, muted, row_bg, btn_bg) = if is_dark {
            (
                rgb(0x181825),
                rgb(0x313244),
                rgb(0xcdd6f4),
                rgb(0x9399b2),
                rgb(0x1e1e2e),
                rgb(0x313244),
            )
        } else {
            (
                rgb(0xf6f8fa),
                rgb(0xd0d7de),
                rgb(0x24292f),
                rgb(0x57606a),
                rgb(0xffffff),
                rgb(0xeaeef2),
            )
        };

        let doc = state.doc();
        let lint_state = state.try_field::<LintField>();
        let counts = lint_state.map(|s| s.counts()).unwrap_or_default();
        let diags: &[Diagnostic] = lint_state.map(|s| s.diagnostics()).unwrap_or(&[]);

        let view_close = view.clone();
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px(px(12.0))
            .py(px(5.0))
            .border_b_1()
            .border_color(border)
            .text_size(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(div().font_weight(FontWeight::BOLD).child("Diagnostics"))
                    .child(div().text_color(muted).child(format!(
                        "{} errors  •  {} warnings  •  {} info",
                        counts.errors,
                        counts.warnings,
                        counts.infos + counts.hints
                    ))),
            )
            .child(
                div()
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(btn_bg)
                    .text_color(fg)
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(MouseButton::Left, move |_ev, _window, cx| {
                        view_close.update(cx, |v, cx| {
                            let _ = v.dispatch(TransactionSpec::new().effect(CloseLintPanel), cx);
                        });
                    })
                    .child("×"),
            );

        let mut list = div()
            .flex()
            .flex_col()
            .max_h(px(160.0))
            .overflow_hidden()
            .bg(row_bg);

        if diags.is_empty() {
            list = list.child(
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_size(px(12.0))
                    .text_color(muted)
                    .child("No problems detected."),
            );
        } else {
            for diag in diags.iter().take(12) {
                let (sev_color, _) = severity_colors(diag.severity, is_dark);
                let line_idx = doc.line_of_byte(diag.range.start);
                let col = diag.range.start - doc.line_info(line_idx).from + 1;
                let jump_diag = diag.clone();
                let view_jump = view.clone();

                let mut row = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .px(px(12.0))
                    .py(px(4.0))
                    .border_b_1()
                    .border_color(border)
                    .text_size(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .flex_1()
                            .cursor(CursorStyle::PointingHand)
                            .on_mouse_down(MouseButton::Left, move |_ev, _window, cx| {
                                view_jump.update(cx, |v, cx| {
                                    let _ = v.dispatch(jump_to_diagnostic_spec(&jump_diag), cx);
                                });
                            })
                            .child(
                                div()
                                    .font_family(theme.font_family.clone())
                                    .text_color(sev_color)
                                    .font_weight(FontWeight::BOLD)
                                    .child(diag.severity.icon()),
                            )
                            .child(div().text_color(muted).child(format!(
                                "{}:{}",
                                line_idx + 1,
                                col
                            )))
                            .child(div().text_color(fg).child(diag.message.clone())),
                    );

                if !diag.actions.is_empty() {
                    let mut btns = div().flex().flex_row().items_center().gap(px(6.0));
                    for action in &diag.actions {
                        let apply_fn = action.apply.clone();
                        let diag_range = diag.range.clone();
                        let view_fix = view.clone();
                        btns = btns.child(
                            div()
                                .px(px(7.0))
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .bg(btn_bg)
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(sev_color)
                                .cursor(CursorStyle::PointingHand)
                                .on_mouse_down(MouseButton::Left, move |_ev, _window, cx| {
                                    view_fix.update(cx, |v, cx| {
                                        let cur_state = v.state().clone();
                                        let safe_range =
                                            clamp_range_to_doc(cur_state.doc(), diag_range.clone());
                                        if let Some(spec) = (apply_fn)(&cur_state, safe_range) {
                                            let _ = v.dispatch(spec, cx);
                                        }
                                    });
                                })
                                .child(action.name.clone()),
                        );
                    }
                    row = row.child(btns);
                }

                list = list.child(row);
            }
        }

        div()
            .flex()
            .flex_col()
            .w_full()
            .bg(bg)
            .border_t_1()
            .border_color(border)
            .text_color(fg)
            .child(header)
            .child(list)
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------
// Commands, Keymap & All-in-One `lint()` Bundle
// ---------------------------------------------------------------------------

/// Jumps to the next diagnostic after the cursor (wrapping around).
pub fn next_diagnostic(
    view: &mut EditorView,
    _window: &mut Window,
    cx: &mut Context<EditorView>,
) -> bool {
    let Some(spec) = next_diagnostic_spec(view.state()) else {
        return false;
    };
    let _ = view.dispatch(spec, cx);
    true
}

/// Jumps to the previous diagnostic before the cursor (wrapping around).
pub fn previous_diagnostic(
    view: &mut EditorView,
    _window: &mut Window,
    cx: &mut Context<EditorView>,
) -> bool {
    let Some(spec) = previous_diagnostic_spec(view.state()) else {
        return false;
    };
    let _ = view.dispatch(spec, cx);
    true
}

/// Opens the docked bottom diagnostics panel.
pub fn open_lint_panel(
    view: &mut EditorView,
    _window: &mut Window,
    cx: &mut Context<EditorView>,
) -> bool {
    let _ = view.dispatch(TransactionSpec::new().effect(OpenLintPanel), cx);
    true
}

/// Closes the docked bottom diagnostics panel.
pub fn close_lint_panel(
    view: &mut EditorView,
    _window: &mut Window,
    cx: &mut Context<EditorView>,
) -> bool {
    if !view
        .state()
        .try_field::<LintField>()
        .is_some_and(|s| s.panel_open)
    {
        return false;
    }
    let _ = view.dispatch(TransactionSpec::new().effect(CloseLintPanel), cx);
    true
}

/// Toggles the docked bottom diagnostics panel.
pub fn toggle_lint_panel(
    view: &mut EditorView,
    _window: &mut Window,
    cx: &mut Context<EditorView>,
) -> bool {
    let _ = view.dispatch(TransactionSpec::new().effect(ToggleLintPanel), cx);
    true
}

/// Standard diagnostics keyboard shortcuts (matching CodeMirror 6):
/// - `Mod-Shift-m`: Toggle bottom Diagnostics Panel
/// - `F8` / `Alt-F8`: Jump to next diagnostic
/// - `Shift-F8`: Jump to previous diagnostic
pub fn lint_keymap() -> Extension {
    keymap([
        KeyBinding::new("Mod-Shift-m", toggle_lint_panel),
        KeyBinding::new("F8", next_diagnostic),
        KeyBinding::new("Alt-F8", next_diagnostic),
        KeyBinding::new("Shift-F8", previous_diagnostic),
    ])
}

/// Default quiet period used by debounced background linters (`300ms`).
pub const DEFAULT_ASYNC_LINT_DELAY: Duration = Duration::from_millis(300);

static NEXT_ASYNC_LINTER_ID: AtomicU64 = AtomicU64::new(1);

struct AsyncLinterPlugin {
    plugin_id: u64,
    source: Arc<dyn LintSource>,
    delay: Duration,
    pending_task: Option<Task<()>>,
}

impl AsyncLinterPlugin {
    fn new(
        plugin_id: u64,
        source: Arc<dyn LintSource>,
        delay: Duration,
        state: &EditorState,
        cx: &mut Context<EditorView>,
    ) -> Self {
        let mut plugin = Self {
            plugin_id,
            source,
            delay,
            pending_task: None,
        };
        plugin.schedule(state, Duration::ZERO, cx);
        plugin
    }

    fn schedule(&mut self, state: &EditorState, delay: Duration, cx: &mut Context<EditorView>) {
        let source = Arc::clone(&self.source);
        let plugin_id = self.plugin_id;
        let doc = state.doc().clone();
        let target_vid = doc.version_id();

        // Replacing `pending_task` immediately cancels any in-flight debounce timer from
        // earlier keystrokes so rapid typing spawns zero background lint work.
        self.pending_task = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let still_current = this
                .read_with(cx, |view, _| view.state().doc().version_id() == target_vid)
                .unwrap_or(false);
            if !still_current {
                return;
            }
            let diagnostics = cx
                .background_executor()
                .spawn(async move { source.lint(&doc) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.state().doc().version_id() == target_vid {
                    let _ = view.dispatch(
                        TransactionSpec::new().effect(SetAsyncDiagnostics {
                            plugin_id,
                            diagnostics,
                        }),
                        cx,
                    );
                }
            });
        }));
    }
}

impl ViewPlugin for AsyncLinterPlugin {
    fn update(&mut self, update: &ViewUpdate, _viewport: Viewport, cx: &mut Context<EditorView>) {
        let force = update
            .transaction
            .effects_of::<ForceLint>()
            .next()
            .is_some();
        if force {
            self.schedule(&update.state, Duration::ZERO, cx);
        } else if update.transaction.doc_changed() {
            self.schedule(&update.state, self.delay, cx);
        }
    }
}

/// Registers a debounced, background-thread [`LintSource`] powered by a [`ViewPlugin`].
///
/// Unlike synchronous [`linter`](crate::linter), edits never block the UI thread:
/// - Runs immediately on mount and on [`ForceLint`].
/// - On document edits, cancels any pending timer, waits `delay`, runs `source.lint(&doc)`
///   on GPUI's background executor, and discards stale results if the document changed while
///   linting was in flight.
/// - Safe to combine with multiple `async_linter`s, synchronous `linter`s, external
///   [`SetDiagnostics`](crate::SetDiagnostics), and `Compartment` swaps.
pub fn async_linter(source: impl LintSource, delay: Duration) -> Extension {
    let plugin_id = NEXT_ASYNC_LINTER_ID.fetch_add(1, Ordering::Relaxed);
    let source: Arc<dyn LintSource> = Arc::new(source);
    (
        facet_of::<AsyncLinterIdsFacet>(plugin_id),
        view_plugin(move |state, cx| {
            AsyncLinterPlugin::new(plugin_id, Arc::clone(&source), delay, state, cx)
        }),
    )
        .into_extension()
}

/// Convenience wrapper for closure-based debounced background [`LintSource`]s.
pub fn async_linter_fn(
    delay: Duration,
    f: impl Fn(&Text) -> Vec<Diagnostic> + Send + Sync + 'static,
) -> Extension {
    async_linter(FnLintSource(f), delay)
}

/// Batteries-included linting bundle: [`lint_field`], [`lint_decorations`],
/// [`lint_tooltip`], [`lint_gutter`], and [`lint_keymap`].
///
/// Pair with [`async_linter`] / [`async_linter_fn`] (recommended for interactive UIs),
/// synchronous [`linter`](crate::linter) / [`linter_fn`](crate::linter_fn), or external
/// diagnostics pushed via [`SetDiagnostics`](crate::SetDiagnostics).
pub fn lint() -> Extension {
    (
        lint_field(),
        lint_decorations(),
        lint_tooltip(),
        lint_gutter(),
        lint_keymap(),
    )
        .into_extension()
}
