//! Persistent [`LintField`] / [`LintState`], diagnostic effects ([`SetDiagnostics`],
//! [`ClearDiagnostics`], [`ForceLint`], [`OpenLintPanel`], [`CloseLintPanel`],
//! [`ToggleLintPanel`]), and pure navigation specs.

use std::cmp::Reverse;
use std::ops::Range;
use std::sync::Arc;

use damirror_state::{
    Assoc, EditorSelection, EditorState, Extension, IntoExtension, StateField, StateFieldExt, Text,
    Transaction, TransactionSpec, UserEvent,
};
use damirror_view::{Panel, PanelFacet};

use crate::diagnostic::{Diagnostic, DiagnosticCounts, LintSourceFacet, Severity};
use crate::ui::LintPanel;

// ---------------------------------------------------------------------------
// StateEffects
// ---------------------------------------------------------------------------

/// Replaces all pushed (external / async / LSP) diagnostics in [`LintField`].
#[derive(Clone, Debug)]
pub struct SetDiagnostics(pub Vec<Diagnostic>);

/// Clears all pushed diagnostics (pull-based [`LintSource`](crate::LintSource)s still run).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClearDiagnostics;

/// Forces all registered [`LintSource`](crate::LintSource)s to re-run immediately.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForceLint;

/// Opens the docked bottom diagnostics panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenLintPanel;

/// Closes the docked bottom diagnostics panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CloseLintPanel;

/// Toggles the docked bottom diagnostics panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToggleLintPanel;

// ---------------------------------------------------------------------------
// LintState & LintField
// ---------------------------------------------------------------------------

/// Persistent diagnostic state stored inside [`EditorState`] via [`LintField`].
#[derive(Clone, Debug, Default)]
pub struct LintState {
    pushed: Vec<Diagnostic>,
    pulled: Vec<Diagnostic>,
    merged: Vec<Diagnostic>,
    /// Running maximum `range.end` across `merged[0..=i]` for `O(log D + k)` range queries.
    prefix_max_end: Vec<usize>,
    pub panel_open: bool,
}

impl LintState {
    /// All active diagnostics (merged from pushed + pull sources), sorted by
    /// `(range.start, range.end, highest severity first)`.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.merged
    }

    /// Summary count of errors, warnings, infos, and hints.
    pub fn counts(&self) -> DiagnosticCounts {
        let mut counts = DiagnosticCounts::default();
        for d in &self.merged {
            match d.severity {
                Severity::Error => counts.errors += 1,
                Severity::Warning => counts.warnings += 1,
                Severity::Info => counts.infos += 1,
                Severity::Hint => counts.hints += 1,
            }
        }
        counts
    }

    /// Iterates over diagnostics whose span covers UTF-8 byte offset `pos`.
    pub fn diagnostics_at(&self, pos: usize) -> impl Iterator<Item = &Diagnostic> {
        let end_idx = self.merged.partition_point(|d| d.range.start <= pos);
        let start_idx = self.prefix_max_end[..end_idx].partition_point(|&m| m < pos);
        self.merged[start_idx..end_idx].iter().filter(move |d| {
            if d.range.start < d.range.end {
                pos >= d.range.start && pos <= d.range.end
            } else {
                pos == d.range.start
            }
        })
    }

    /// Returns the slice of diagnostics that may overlap `range` (for fast viewport rendering).
    pub(crate) fn candidates_in(&self, range: Range<usize>) -> &[Diagnostic] {
        let end_idx = self.merged.partition_point(|d| d.range.start <= range.end);
        let start_idx = self.prefix_max_end[..end_idx].partition_point(|&m| m < range.start);
        &self.merged[start_idx..end_idx]
    }

    /// Returns the highest [`Severity`] among all diagnostics intersecting `line_range`, if any.
    pub fn max_severity_in(&self, line_range: Range<usize>) -> Option<Severity> {
        let end_idx = self
            .merged
            .partition_point(|d| d.range.start <= line_range.end);
        let mut best: Option<Severity> = None;
        for i in (0..end_idx).rev() {
            if self.prefix_max_end[i] < line_range.start {
                break;
            }
            let d = &self.merged[i];
            let intersects = if d.range.start < d.range.end {
                d.range.start <= line_range.end && d.range.end > line_range.start
            } else {
                d.range.start >= line_range.start && d.range.start <= line_range.end
            };
            if intersects {
                best = Some(best.map_or(d.severity, |b| b.max(d.severity)));
            }
        }
        best
    }

    /// Returns the first diagnostic intersecting `line_range`, if any.
    pub fn first_diagnostic_in(&self, line_range: Range<usize>) -> Option<&Diagnostic> {
        let end_idx = self
            .merged
            .partition_point(|d| d.range.start <= line_range.end);
        let start_idx = self.prefix_max_end[..end_idx].partition_point(|&m| m < line_range.start);
        self.merged[start_idx..end_idx].iter().find(|d| {
            if d.range.start < d.range.end {
                d.range.start <= line_range.end && d.range.end > line_range.start
            } else {
                d.range.start >= line_range.start && d.range.start <= line_range.end
            }
        })
    }

    fn rebuild_merged(&mut self) {
        self.merged.clear();
        self.merged.reserve(self.pushed.len() + self.pulled.len());
        self.merged.extend(self.pushed.iter().cloned());
        self.merged.extend(self.pulled.iter().cloned());
        self.merged
            .sort_by_key(|d| (d.range.start, d.range.end, Reverse(d.severity)));
        self.prefix_max_end.clear();
        self.prefix_max_end.reserve(self.merged.len());
        let mut max_end = 0usize;
        for d in &self.merged {
            if d.range.end > max_end {
                max_end = d.range.end;
            }
            self.prefix_max_end.push(max_end);
        }
    }
}

/// [`StateField`] storing active diagnostics and panel visibility inside [`EditorState`].
pub struct LintField;

impl StateField for LintField {
    type Value = LintState;

    fn create(&self, state: &EditorState) -> LintState {
        let pulled = run_sources(state.facet::<LintSourceFacet>().as_ref(), state.doc());
        let mut ls = LintState {
            pushed: Vec::new(),
            pulled,
            merged: Vec::new(),
            prefix_max_end: Vec::new(),
            panel_open: false,
        };
        ls.rebuild_merged();
        ls
    }

    fn update(&self, mut value: LintState, tr: &Transaction) -> LintState {
        let doc = tr.new_doc();
        let mut dirty = false;

        // 1. Remap pushed diagnostics across document edits; prune spans that were
        // completely deleted (instead of leaving 0-width ghost squiggles on unrelated text).
        if tr.doc_changed() && !value.pushed.is_empty() {
            let desc = tr.changes().desc();
            let mut mapped = Vec::with_capacity(value.pushed.len());
            for mut diag in value.pushed {
                let was_non_empty = diag.range.start < diag.range.end;
                let start = doc.floor_char_boundary(desc.map_pos(diag.range.start, Assoc::After));
                let end = doc.floor_char_boundary(desc.map_pos(diag.range.end, Assoc::Before));
                if was_non_empty && start >= end {
                    continue;
                }
                diag.range = start..end.max(start);
                mapped.push(diag);
            }
            value.pushed = mapped;
            dirty = true;
        }

        // 2. Re-run synchronous LintSourceFacet providers on doc change, reconfiguration, or ForceLint.
        let force = tr.effects().iter().any(|e| e.is::<ForceLint>());
        if tr.doc_changed() || tr.reconfigured() || force {
            let sources = tr.facet::<LintSourceFacet>();
            value.pulled = run_sources(&sources, doc);
            dirty = true;
        }

        // 3. Apply state effects.
        for eff in tr.effects() {
            if let Some(SetDiagnostics(diags)) = eff.downcast_ref::<SetDiagnostics>() {
                value.pushed = diags
                    .iter()
                    .cloned()
                    .map(|d| clamp_diagnostic(doc, d))
                    .collect();
                dirty = true;
            } else if eff.is::<ClearDiagnostics>() {
                if !value.pushed.is_empty() {
                    value.pushed.clear();
                    dirty = true;
                }
            } else if eff.is::<OpenLintPanel>() {
                value.panel_open = true;
            } else if eff.is::<CloseLintPanel>() {
                value.panel_open = false;
            } else if eff.is::<ToggleLintPanel>() {
                value.panel_open = !value.panel_open;
            }
        }

        if dirty {
            value.rebuild_merged();
        }
        value
    }
}

fn clamp_diagnostic(doc: &Text, mut diag: Diagnostic) -> Diagnostic {
    let len = doc.len_bytes();
    let start = doc.floor_char_boundary(diag.range.start.min(len));
    let end = doc.floor_char_boundary(diag.range.end.min(len));
    diag.range = start..end.max(start);
    diag
}

fn run_sources(sources: &[Arc<dyn crate::diagnostic::LintSource>], doc: &Text) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for src in sources {
        for d in src.lint(doc) {
            out.push(clamp_diagnostic(doc, d));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Pure Headless Transaction Builders
// ---------------------------------------------------------------------------

/// Builds a [`TransactionSpec`] pushing external diagnostics (e.g. from an LSP server).
pub fn set_diagnostics_spec(diagnostics: impl IntoIterator<Item = Diagnostic>) -> TransactionSpec {
    TransactionSpec::new().effect(SetDiagnostics(diagnostics.into_iter().collect()))
}

/// Builds a [`TransactionSpec`] jumping to the next diagnostic after the main cursor
/// (wrapping around to the first diagnostic). Returns `None` if there are no diagnostics.
pub fn next_diagnostic_spec(state: &EditorState) -> Option<TransactionSpec> {
    let diags = state.try_field::<LintField>()?.diagnostics();
    if diags.is_empty() {
        return None;
    }
    let pos = state.selection().main().head;
    let target = diags
        .iter()
        .find(|d| d.range.start > pos)
        .unwrap_or(&diags[0]);
    Some(jump_to_diagnostic_spec(target))
}

/// Builds a [`TransactionSpec`] jumping to the previous diagnostic before the main cursor
/// (wrapping around to the last diagnostic). Returns `None` if there are no diagnostics.
pub fn previous_diagnostic_spec(state: &EditorState) -> Option<TransactionSpec> {
    let diags = state.try_field::<LintField>()?.diagnostics();
    if diags.is_empty() {
        return None;
    }
    let pos = state.selection().main().from();
    let target = diags
        .iter()
        .rev()
        .find(|d| d.range.start < pos)
        .unwrap_or_else(|| diags.last().expect("non-empty"));
    Some(jump_to_diagnostic_spec(target))
}

pub(crate) fn jump_to_diagnostic_spec(diag: &Diagnostic) -> TransactionSpec {
    let sel = if diag.range.start < diag.range.end {
        EditorSelection::single(diag.range.start, diag.range.end)
    } else {
        EditorSelection::cursor(diag.range.start)
    };
    TransactionSpec::new()
        .selection(sel)
        .user_event(UserEvent::select())
        .scroll_into_view(true)
}

/// Registers [`LintField`] along with its dynamic [`PanelFacet`] provider (for the docked
/// bottom diagnostics panel when open), without adding decorations, hover tooltips, gutter,
/// or keybindings.
pub fn lint_field() -> Extension {
    StateFieldExt::new(LintField)
        .provide_opt::<PanelFacet>(|lint_state| {
            if lint_state.panel_open {
                let p: Arc<dyn Panel> = Arc::new(LintPanel);
                Some(p)
            } else {
                None
            }
        })
        .into_extension()
}
