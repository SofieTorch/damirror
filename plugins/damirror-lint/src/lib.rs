//! Official diagnostics & linting plugin for `damirror` (`@codemirror/lint` counterpart).
//!
//! Built strictly on the public `damirror-state` and `damirror-view` extension APIs with
//! zero web dependencies and full `wasm32-unknown-unknown` compatibility:
//!
//! - **Diagnostic model**: [`Severity`], [`Diagnostic`], [`DiagnosticAction`], [`DiagnosticCounts`]
//! - **Pull & push pipelines**: synchronous [`LintSource`] / [`linter`] / [`linter_fn`] alongside
//!   external/async [`SetDiagnostics`] (mapped cleanly across edits via `ChangeDesc`)
//! - **View integration**: viewport-sliced wavy squiggles ([`lint_decorations`]), pointer-hover
//!   cards with clickable quick-fix actions ([`lint_tooltip`]), clickable severity gutter
//!   ([`lint_gutter`]), docked bottom diagnostics panel ([`OpenLintPanel`] / [`ToggleLintPanel`]),
//!   and standard shortcuts ([`lint_keymap`]: `Mod-Shift-m`, `F8`, `Shift-F8`)

pub mod diagnostic;
pub mod state;
pub mod ui;

pub use diagnostic::{
    Diagnostic, DiagnosticAction, DiagnosticActionFn, DiagnosticCounts, LintSource,
    LintSourceFacet, Severity, linter, linter_fn,
};
pub use state::{
    ClearDiagnostics, CloseLintPanel, ForceLint, LintField, LintState, OpenLintPanel,
    SetDiagnostics, ToggleLintPanel, lint_field, next_diagnostic_spec, previous_diagnostic_spec,
    set_diagnostics_spec,
};
pub use ui::{
    DEFAULT_ASYNC_LINT_DELAY, async_linter, async_linter_fn, close_lint_panel, lint,
    lint_decorations, lint_gutter, lint_keymap, lint_tooltip, next_diagnostic, open_lint_panel,
    previous_diagnostic, toggle_lint_panel,
};

#[cfg(test)]
mod tests {
    use super::*;
    use damirror_state::{EditorSelection, EditorState, Text, TransactionSpec};
    use damirror_view::PanelFacet;

    fn todo_linter(doc: &Text) -> Vec<Diagnostic> {
        let src = doc.to_string();
        let mut out = Vec::new();
        let mut start = 0;
        while let Some(rel) = src[start..].find("TODO") {
            let from = start + rel;
            let to = from + 4;
            out.push(
                Diagnostic::warning(from..to, "Unresolved TODO item")
                    .with_source("demo")
                    .with_action(DiagnosticAction::replace("Mark DONE", "DONE")),
            );
            start = to;
        }
        out
    }

    #[test]
    fn pull_linter_runs_on_create_updates_on_edits_and_supports_quick_fix() {
        let state =
            EditorState::create("fn a() { /* TODO */ }\n", (lint(), linter_fn(todo_linter)));

        let ls = state.field::<LintField>();
        assert_eq!(ls.diagnostics().len(), 1);
        assert_eq!(ls.counts().warnings, 1);
        assert_eq!(ls.counts().errors, 0);

        // Apply the quick-fix action from the diagnostic directly!
        let diag = &ls.diagnostics()[0];
        let fix_spec = (diag.actions[0].apply)(&state, diag.range.clone()).unwrap();
        let fixed = state.update(fix_spec).unwrap().into_state();

        assert_eq!(fixed.doc().to_string(), "fn a() { /* DONE */ }\n");
        assert!(fixed.field::<LintField>().diagnostics().is_empty());
    }

    #[test]
    fn pushed_diagnostics_map_across_edits_and_clamp_safely() {
        let state = EditorState::create("let x = 1;\nlet y = 2;\n", lint());

        // Push a diagnostic on `y` (bytes 15..16) + an out-of-bounds diagnostic to test clamping.
        let state = state
            .update(set_diagnostics_spec([
                Diagnostic::error(15..16, "Unused variable `y`").with_source("rustc"),
                Diagnostic::info(999..1200, "EOF info"),
            ]))
            .unwrap()
            .into_state();

        assert_eq!(state.field::<LintField>().diagnostics().len(), 2);
        assert_eq!(state.field::<LintField>().diagnostics()[0].range, 15..16);
        assert_eq!(
            state.field::<LintField>().diagnostics()[1].range,
            state.doc().len_bytes()..state.doc().len_bytes()
        );

        // Insert 6 bytes at start of document -> `y` shifts from 15..16 to 21..22!
        let shifted = state
            .update(TransactionSpec::new().insert(0, "// hi\n"))
            .unwrap()
            .into_state();
        assert_eq!(shifted.field::<LintField>().diagnostics()[0].range, 21..22);

        // ClearDiagnostics removes all pushed diagnostics cleanly.
        let cleared = shifted
            .update(TransactionSpec::new().effect(ClearDiagnostics))
            .unwrap()
            .into_state();
        assert!(cleared.field::<LintField>().diagnostics().is_empty());
    }

    #[test]
    fn diagnostic_navigation_wraps_forward_and_backward_and_panel_toggles() {
        let state = EditorState::create_with_selection(
            "TODO first\nTODO second\n",
            EditorSelection::cursor(0),
            (lint(), linter_fn(todo_linter)),
        );

        // Next from 0 jumps to second TODO (11..15) since first starts at 0 (not > 0).
        let s1 = state
            .update(next_diagnostic_spec(&state).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(s1.selection().main().as_range(), 11..15);

        // Next from 15 wraps back around to first TODO (0..4).
        let s2 = s1
            .update(next_diagnostic_spec(&s1).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(s2.selection().main().as_range(), 0..4);

        // Previous from 4 wraps backward to first (0..4), and from 0 wraps to second (11..15).
        let s_at_0 = s2
            .update(TransactionSpec::new().cursor(0))
            .unwrap()
            .into_state();
        let s_prev = s_at_0
            .update(previous_diagnostic_spec(&s_at_0).unwrap())
            .unwrap()
            .into_state();
        assert_eq!(s_prev.selection().main().as_range(), 11..15);

        // ToggleLintPanel dynamically activates/deactivates PanelFacet!
        assert!(s_prev.facet::<PanelFacet>().is_empty());
        let opened = s_prev
            .update(TransactionSpec::new().effect(ToggleLintPanel))
            .unwrap()
            .into_state();
        assert!(opened.field::<LintField>().panel_open);
        assert_eq!(opened.facet::<PanelFacet>().len(), 1);

        let closed = opened
            .update(TransactionSpec::new().effect(CloseLintPanel))
            .unwrap()
            .into_state();
        assert!(!closed.field::<LintField>().panel_open);
        assert!(closed.facet::<PanelFacet>().is_empty());
    }

    #[test]
    fn compartment_swap_runs_new_linter_immediately_without_stale_results() {
        use damirror_state::{Compartment, Extension};

        let slot = Compartment::new();
        let linter_a = linter_fn(|doc| {
            doc.to_string()
                .find("ALPHA")
                .map(|i| vec![Diagnostic::warning(i..i + 5, "from A")])
                .unwrap_or_default()
        });
        let linter_b = linter_fn(|doc| {
            doc.to_string()
                .find("BETA")
                .map(|i| vec![Diagnostic::error(i..i + 4, "from B")])
                .unwrap_or_default()
        });

        let state = EditorState::create("ALPHA BETA", (lint(), slot.of(linter_a)));
        assert_eq!(state.field::<LintField>().diagnostics().len(), 1);
        assert_eq!(
            state.field::<LintField>().diagnostics()[0].message,
            "from A"
        );

        // Swapping to linter_b via Compartment must immediately replace A's diagnostics with B's!
        let swapped = state
            .update(TransactionSpec::new().raw_effect(slot.reconfigure(linter_b)))
            .unwrap()
            .into_state();
        assert_eq!(swapped.field::<LintField>().diagnostics().len(), 1);
        assert_eq!(
            swapped.field::<LintField>().diagnostics()[0].message,
            "from B"
        );

        // Removing the linter altogether via Compartment must immediately clear pulled diagnostics!
        let cleared = swapped
            .update(TransactionSpec::new().raw_effect(slot.reconfigure(Extension::empty())))
            .unwrap()
            .into_state();
        assert!(cleared.field::<LintField>().diagnostics().is_empty());
    }

    #[test]
    fn async_diagnostics_isolate_sources_remap_across_edits_and_prune_on_compartment_removal() {
        use crate::state::{AsyncLinterIdsFacet, SetAsyncDiagnostics};
        use damirror_state::{Compartment, Extension, facet_of};

        let slot = Compartment::new();
        let state = EditorState::create(
            "alpha beta gamma",
            (
                lint(),
                facet_of::<AsyncLinterIdsFacet>(10u64),
                slot.of(facet_of::<AsyncLinterIdsFacet>(20u64)),
            ),
        );

        // Push global LSP diagnostics + two distinct async plugin streams.
        let state = state
            .update(
                TransactionSpec::new()
                    .effect(SetDiagnostics(vec![Diagnostic::info(0..5, "lsp alpha")]))
                    .effect(SetAsyncDiagnostics {
                        plugin_id: 10,
                        diagnostics: vec![Diagnostic::warning(6..10, "async 10 beta")],
                    })
                    .effect(SetAsyncDiagnostics {
                        plugin_id: 20,
                        diagnostics: vec![Diagnostic::error(11..16, "async 20 gamma")],
                    }),
            )
            .unwrap()
            .into_state();
        assert_eq!(state.field::<LintField>().diagnostics().len(), 3);

        // Replacing `beta` (6..10) immediately prunes plugin 10's diagnostic while remapping
        // plugin 20's diagnostic (`gamma` shifts +2 bytes from 11..16 to 13..18).
        let edited = state
            .update(TransactionSpec::new().replace(6..10, "BETA!!"))
            .unwrap()
            .into_state();
        let diags = edited.field::<LintField>().diagnostics();
        assert_eq!(diags.len(), 2);
        assert_eq!(diags[0].message, "lsp alpha");
        assert_eq!(diags[1].message, "async 20 gamma");
        assert_eq!(diags[1].range, 13..18);

        // Removing plugin 20 via Compartment immediately prunes its diagnostics without
        // disturbing external pushed `SetDiagnostics`.
        let removed = edited
            .update(TransactionSpec::new().raw_effect(slot.reconfigure(Extension::empty())))
            .unwrap()
            .into_state();
        let diags = removed.field::<LintField>().diagnostics();
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].message, "lsp alpha");
    }
}
