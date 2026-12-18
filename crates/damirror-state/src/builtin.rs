//! Built-in core facets (`TabSize`, `ReadOnly`, `AtomicRanges`, `TransactionFilter`,
//! `TransactionExtender`) and convenience extension constructors.

use std::sync::Arc;

use crate::extension::Extension;
use crate::facet::{Facet, facet_of};
use crate::range_set::RangeSet;
use crate::transaction::{Transaction, TransactionSpec};

/// Number of spaces per tab stop (first highest-precedence value wins, default `4`).
pub struct TabSize;

impl Facet for TabSize {
    type Input = usize;
    type Output = usize;

    fn combine(inputs: &[&usize]) -> usize {
        inputs.first().copied().copied().unwrap_or(4)
    }
}

/// Extension configuring [`TabSize`].
pub fn tab_size(size: usize) -> Extension {
    facet_of::<TabSize>(size)
}

/// Whether document edits are blocked (first highest-precedence value wins, default `false`).
pub struct ReadOnly;

impl Facet for ReadOnly {
    type Input = bool;
    type Output = bool;

    fn combine(inputs: &[&bool]) -> bool {
        inputs.first().copied().copied().unwrap_or(false)
    }
}

/// Extension configuring [`ReadOnly`]. When `ReadOnly` evaluates to `true`,
/// [`EditorState::update`](crate::state::EditorState::update) rejects any filtered
/// document-modifying transaction (even after `TransactionFilter::Replace` or
/// `TransactionExtender`s). Programmatic updates can still opt out via
/// `TransactionSpec::filter(false)`.
pub fn read_only(enabled: bool) -> Extension {
    facet_of::<ReadOnly>(enabled)
}

/// Ranges that cursor movement should skip atomically (e.g., hidden Markdown/Typst
/// syntax markers or inline replacement widgets).
pub struct AtomicRanges;

impl Facet for AtomicRanges {
    type Input = RangeSet<()>;
    type Output = Vec<RangeSet<()>>;

    fn combine(inputs: &[&RangeSet<()>]) -> Vec<RangeSet<()>> {
        inputs.iter().map(|s| (*s).clone()).collect()
    }
}

/// Decision returned by a [`TransactionFilter`].
#[derive(Clone)]
pub enum FilterResult {
    /// Proceed with the transaction unchanged.
    Allow,
    /// Cancel the transaction (produces a no-op transaction preserving `start_state`).
    Reject,
    /// Replace the transaction with an alternate [`TransactionSpec`]. Remaining
    /// filters continue running against the replacement unless the replacement
    /// sets `.filter(false)` (and [`ReadOnly`] is still enforced for filtered
    /// transactions).
    Replace(TransactionSpec),
}

pub type TransactionFilterFn = Arc<dyn Fn(&Transaction) -> FilterResult + Send + Sync>;

/// Facet allowing extensions to inspect, block, or rewrite incoming transactions.
pub struct TransactionFilter;

impl Facet for TransactionFilter {
    type Input = TransactionFilterFn;
    type Output = Vec<TransactionFilterFn>;

    fn combine(inputs: &[&TransactionFilterFn]) -> Vec<TransactionFilterFn> {
        inputs.iter().map(|f| Arc::clone(f)).collect()
    }
}

/// Registers a [`TransactionFilter`] closure.
pub fn transaction_filter(
    f: impl Fn(&Transaction) -> FilterResult + Send + Sync + 'static,
) -> Extension {
    facet_of::<TransactionFilter>(Arc::new(f))
}

pub type TransactionExtenderFn = Arc<dyn Fn(&Transaction) -> Option<TransactionSpec> + Send + Sync>;

/// Facet allowing extensions to append additional changes, effects, or annotations
/// to an incoming transaction (e.g., auto-closing brackets).
pub struct TransactionExtender;

impl Facet for TransactionExtender {
    type Input = TransactionExtenderFn;
    type Output = Vec<TransactionExtenderFn>;

    fn combine(inputs: &[&TransactionExtenderFn]) -> Vec<TransactionExtenderFn> {
        inputs.iter().map(|f| Arc::clone(f)).collect()
    }
}

/// Registers a [`TransactionExtender`] closure.
pub fn transaction_extender(
    f: impl Fn(&Transaction) -> Option<TransactionSpec> + Send + Sync + 'static,
) -> Extension {
    facet_of::<TransactionExtender>(Arc::new(f))
}
