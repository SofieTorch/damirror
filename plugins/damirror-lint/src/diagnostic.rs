//! Core diagnostic types ([`Severity`], [`Diagnostic`], [`DiagnosticAction`],
//! [`DiagnosticCounts`]) and pull-based [`LintSource`] / [`LintSourceFacet`].

use std::ops::Range;
use std::sync::Arc;

use damirror_state::{EditorState, Extension, Facet, Text, TransactionSpec, UserEvent, facet_of};
use gpui::SharedString;

/// Severity level of a [`Diagnostic`], ordered from lowest (`Hint`) to highest (`Error`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Hint,
    Info,
    Warning,
    Error,
}

impl Severity {
    /// Short human-readable label (`"Error"`, `"Warning"`, `"Info"`, `"Hint"`).
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hint => "Hint",
            Self::Info => "Info",
            Self::Warning => "Warning",
            Self::Error => "Error",
        }
    }

    /// Compact glyph used in gutter markers, tooltips, and the diagnostics panel.
    pub const fn icon(self) -> &'static str {
        match self {
            Self::Hint => "◆",
            Self::Info => "○",
            Self::Warning => "▲",
            Self::Error => "●",
        }
    }
}

/// Callback producing an optional [`TransactionSpec`] to apply a quick fix for a diagnostic
/// currently spanning `range` in `state`.
pub type DiagnosticActionFn =
    Arc<dyn Fn(&EditorState, Range<usize>) -> Option<TransactionSpec> + Send + Sync>;

/// An interactive quick-fix action attached to a [`Diagnostic`] (rendered as a clickable button
/// in hover tooltips and the diagnostics panel).
#[derive(Clone)]
pub struct DiagnosticAction {
    pub name: SharedString,
    pub apply: DiagnosticActionFn,
}

impl std::fmt::Debug for DiagnosticAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiagnosticAction")
            .field("name", &self.name)
            .finish()
    }
}

impl DiagnosticAction {
    /// Creates a custom quick-fix action.
    pub fn new(
        name: impl Into<SharedString>,
        apply: impl Fn(&EditorState, Range<usize>) -> Option<TransactionSpec> + Send + Sync + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            apply: Arc::new(apply),
        }
    }

    /// Convenience quick fix that replaces the diagnostic's byte range with `replacement`.
    pub fn replace(name: impl Into<SharedString>, replacement: impl Into<Arc<str>>) -> Self {
        let replacement: Arc<str> = replacement.into();
        Self::new(name, move |_state, range| {
            let end = range.start + replacement.len();
            Some(
                TransactionSpec::new()
                    .replace(range, Arc::clone(&replacement))
                    .cursor(end)
                    .user_event(UserEvent::new_static("input.quickfix"))
                    .scroll_into_view(true),
            )
        })
    }

    /// Convenience quick fix that deletes the diagnostic's byte range.
    pub fn delete(name: impl Into<SharedString>) -> Self {
        Self::replace(name, "")
    }
}

/// A single diagnostic anchored to a UTF-8 byte range in the document.
#[derive(Clone, Debug)]
pub struct Diagnostic {
    /// UTF-8 byte range highlighted by this diagnostic.
    pub range: Range<usize>,
    /// Severity tier (`Hint`, `Info`, `Warning`, `Error`).
    pub severity: Severity,
    /// Human-readable diagnostic message.
    pub message: SharedString,
    /// Optional origin tag (e.g., `"rustc"`, `"typst"`, `"clippy"`).
    pub source: Option<SharedString>,
    /// Zero or more clickable quick-fix actions.
    pub actions: Vec<DiagnosticAction>,
}

impl Diagnostic {
    /// Creates a diagnostic with explicit `severity`.
    pub fn new(range: Range<usize>, severity: Severity, message: impl Into<SharedString>) -> Self {
        Self {
            range,
            severity,
            message: message.into(),
            source: None,
            actions: Vec::new(),
        }
    }

    /// Creates an [`Severity::Error`] diagnostic.
    pub fn error(range: Range<usize>, message: impl Into<SharedString>) -> Self {
        Self::new(range, Severity::Error, message)
    }

    /// Creates a [`Severity::Warning`] diagnostic.
    pub fn warning(range: Range<usize>, message: impl Into<SharedString>) -> Self {
        Self::new(range, Severity::Warning, message)
    }

    /// Creates an [`Severity::Info`] diagnostic.
    pub fn info(range: Range<usize>, message: impl Into<SharedString>) -> Self {
        Self::new(range, Severity::Info, message)
    }

    /// Creates a [`Severity::Hint`] diagnostic.
    pub fn hint(range: Range<usize>, message: impl Into<SharedString>) -> Self {
        Self::new(range, Severity::Hint, message)
    }

    /// Attaches a source label (e.g., `"rustc"`, `"typst"`).
    pub fn with_source(mut self, source: impl Into<SharedString>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// Attaches a clickable quick-fix [`DiagnosticAction`].
    pub fn with_action(mut self, action: DiagnosticAction) -> Self {
        self.actions.push(action);
        self
    }
}

/// Summary counts of active diagnostics by [`Severity`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiagnosticCounts {
    pub errors: usize,
    pub warnings: usize,
    pub infos: usize,
    pub hints: usize,
}

impl DiagnosticCounts {
    /// Total number of diagnostics across all severity levels.
    pub const fn total(self) -> usize {
        self.errors + self.warnings + self.infos + self.hints
    }
}

/// Document-driven diagnostic producer (e.g., local syntax/style checker).
///
/// Pass a [`LintSource`] to [`async_linter`](crate::async_linter) /
/// [`async_linter_fn`](crate::async_linter_fn) for interactive editors (debounced and executed
/// off the UI thread so large files never stall typing), or to [`linter`] / [`linter_fn`] for
/// synchronous headless checks. For external servers (such as LSP / `rust-analyzer`), dispatch
/// [`SetDiagnostics`](crate::state::SetDiagnostics) effects directly.
pub trait LintSource: Send + Sync + 'static {
    fn lint(&self, doc: &Text) -> Vec<Diagnostic>;
}

pub(crate) struct FnLintSource<F>(pub(crate) F);

impl<F> LintSource for FnLintSource<F>
where
    F: Fn(&Text) -> Vec<Diagnostic> + Send + Sync + 'static,
{
    fn lint(&self, doc: &Text) -> Vec<Diagnostic> {
        (self.0)(doc)
    }
}

/// Facet collecting active [`LintSource`] providers in precedence order.
pub struct LintSourceFacet;

impl Facet for LintSourceFacet {
    type Input = Arc<dyn LintSource>;
    type Output = Vec<Arc<dyn LintSource>>;

    fn combine(inputs: &[&Arc<dyn LintSource>]) -> Vec<Arc<dyn LintSource>> {
        inputs.iter().map(|s| Arc::clone(s)).collect()
    }
}

/// Registers a [`LintSource`] provider into [`LintSourceFacet`].
pub fn linter(source: impl LintSource) -> Extension {
    facet_of::<LintSourceFacet>(Arc::new(source))
}

/// Convenience wrapper for closure-based [`LintSource`]s.
pub fn linter_fn(f: impl Fn(&Text) -> Vec<Diagnostic> + Send + Sync + 'static) -> Extension {
    linter(FnLintSource(f))
}
