//! Composable, precedence-ordered typed configuration facets (`Facet`, `Precedence`).

use std::any::{Any, TypeId};
use std::sync::Arc;

use crate::extension::Extension;
use crate::field::{FieldId, StateField};

/// Precedence tier controlling the order in which inputs are passed to [`Facet::combine`].
///
/// Higher precedence inputs appear earlier in the slice passed to `combine`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Precedence {
    Highest = 0,
    High = 1,
    #[default]
    Default = 2,
    Low = 3,
    Lowest = 4,
}

/// A strongly-typed extension point that combines inputs from multiple extensions
/// into a single derived output value.
///
/// # Example
/// ```ignore
/// pub struct TabSize;
/// impl Facet for TabSize {
///     type Input = usize;
///     type Output = usize;
///     fn combine(inputs: &[&usize]) -> usize {
///         inputs.first().copied().copied().unwrap_or(4)
///     }
/// }
/// ```
pub trait Facet: Send + Sync + 'static {
    /// Type contributed by each extension.
    type Input: Send + Sync + 'static;
    /// Combined type exposed by [`EditorState::facet`](crate::state::EditorState::facet).
    type Output: Send + Sync + 'static;

    /// Reduces all active inputs (ordered by `(Precedence, registration_order)`)
    /// into a single output value. Must also handle an empty slice for defaults.
    fn combine(inputs: &[&Self::Input]) -> Self::Output;
}

/// Type-erased facet vtable used internally by [`Configuration`](crate::extension::Configuration).
pub(crate) type CombineFn = fn(&[&dyn Any]) -> Arc<dyn Any + Send + Sync>;

pub(crate) fn combine_erased<F: Facet>(raw_inputs: &[&dyn Any]) -> Arc<dyn Any + Send + Sync> {
    let typed: Vec<&F::Input> = raw_inputs
        .iter()
        .map(|any| {
            any.downcast_ref::<F::Input>()
                .expect("facet input TypeId mismatch")
        })
        .collect();
    Arc::new(F::combine(&typed))
}

/// Type-erased static contribution to a [`Facet`].
#[derive(Clone)]
pub(crate) struct ErasedFacetInput {
    pub facet_id: TypeId,
    pub combine: CombineFn,
    pub value: Arc<dyn Any + Send + Sync>,
}

impl ErasedFacetInput {
    pub fn new<F: Facet>(value: F::Input) -> Self {
        Self {
            facet_id: TypeId::of::<F>(),
            combine: combine_erased::<F>,
            value: Arc::new(value),
        }
    }
}

pub(crate) type ErasedValue = Arc<dyn Any + Send + Sync>;
pub(crate) type FacetExtractFn = Arc<dyn Fn(&dyn Any) -> Vec<ErasedValue> + Send + Sync>;

/// Type-erased dynamic provider mapping a [`StateField`](crate::field::StateField) value
/// into zero, one, or many inputs for a target [`Facet`].
#[derive(Clone)]
pub(crate) struct ErasedFacetProvider {
    pub facet_id: TypeId,
    pub field_id: FieldId,
    pub combine: CombineFn,
    pub extract: FacetExtractFn,
}

/// Creates an [`Extension`] contributing a static `value` to facet `F`.
pub fn facet_of<F: Facet>(value: F::Input) -> Extension {
    Extension::from_facet_input(ErasedFacetInput::new::<F>(value))
}

/// Creates an [`Extension`] that derives a [`Facet`] input from an already-registered
/// [`StateField`] `F`, allowing one plugin to feed facets from another plugin's state.
pub fn facet_from_field<F: StateField, Target: Facet>(
    extract: impl Fn(&F::Value) -> Target::Input + Send + Sync + 'static,
) -> Extension {
    Extension::from_facet_provider(ErasedFacetProvider {
        facet_id: TypeId::of::<Target>(),
        field_id: FieldId::Typed(TypeId::of::<F>()),
        combine: combine_erased::<Target>,
        extract: Arc::new(move |raw| {
            let val = raw
                .downcast_ref::<F::Value>()
                .expect("StateField value TypeId mismatch");
            vec![Arc::new(extract(val)) as Arc<dyn Any + Send + Sync>]
        }),
    })
}

/// Like [`facet_from_field`], deriving zero or more inputs into `Target` from `F`.
pub fn facet_from_field_many<F: StateField, Target: Facet>(
    extract: impl Fn(&F::Value) -> Vec<Target::Input> + Send + Sync + 'static,
) -> Extension {
    Extension::from_facet_provider(ErasedFacetProvider {
        facet_id: TypeId::of::<Target>(),
        field_id: FieldId::Typed(TypeId::of::<F>()),
        combine: combine_erased::<Target>,
        extract: Arc::new(move |raw| {
            let val = raw
                .downcast_ref::<F::Value>()
                .expect("StateField value TypeId mismatch");
            extract(val)
                .into_iter()
                .map(|input| Arc::new(input) as Arc<dyn Any + Send + Sync>)
                .collect()
        }),
    })
}
