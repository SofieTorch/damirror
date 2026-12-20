//! Headless immutable editor state, transactions, facets, and extension engine for `damirror`.
//!
//! This crate has zero UI / GPUI dependencies so core editing logic, commands,
//! history, and syntax plugins can be tested and reused headlessly.

pub mod builtin;
pub mod change;
pub mod extension;
pub mod facet;
pub mod field;
pub mod range_set;
pub mod selection;
pub mod state;
pub mod text;
pub mod transaction;

pub use builtin::{
    AtomicRanges, FilterResult, ReadOnly, TabSize, TransactionExtender, TransactionFilter,
    read_only, tab_size, transaction_extender, transaction_filter,
};
pub use change::{
    Assoc, ChangeDesc, ChangeDescTable, ChangeError, ChangeOp, ChangeSet, ChangeSpec, MapMode,
};
pub use extension::{Compartment, Extension, IntoExtension, ReconfigureAll};
pub use facet::{Facet, Precedence, facet_from_field, facet_from_field_many, facet_of};
pub use field::{DynamicFieldExt, StateField, StateFieldExt, StateFieldKey};
pub use range_set::{RangeEntry, RangeSet, RangeSetBuilder};
pub use selection::{Affinity, EditorSelection, SelectionRange};
pub use state::EditorState;
pub use text::{LineInfo, Text};
pub use transaction::{
    AddToHistory, Annotation, StateEffect, Transaction, TransactionSpec, UserEvent,
};
