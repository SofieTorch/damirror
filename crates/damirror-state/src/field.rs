//! Typed persistent plugin state stored inside [`EditorState`].

use std::any::{Any, TypeId};
use std::sync::Arc;

use crate::extension::{Extension, IntoExtension};
use crate::facet::{ErasedFacetProvider, Facet, combine_erased};
use crate::state::EditorState;
use crate::transaction::Transaction;

/// Defines a strongly-typed persistent state slot in [`EditorState`].
///
/// The implementing struct acts both as optional configuration (passed when
/// registering the extension) and as the compile-time type key used by
/// `state.field::<MyField>()`.
pub trait StateField: Send + Sync + 'static {
    /// Immutable value stored per [`EditorState`] snapshot.
    type Value: Clone + Send + Sync + 'static;

    /// Initializes the field value when an [`EditorState`] is created or when
    /// the field is newly added via [`Compartment`](crate::extension::Compartment) reconfiguration.
    fn create(&self, state: &EditorState) -> Self::Value;

    /// Computes the next value in response to a [`Transaction`].
    fn update(&self, value: Self::Value, tr: &Transaction) -> Self::Value;
}

type ErasedValue = Arc<dyn Any + Send + Sync>;
type FieldCreateFn = Arc<dyn Fn(&EditorState) -> ErasedValue + Send + Sync>;
type FieldUpdateFn = Arc<dyn Fn(&dyn Any, &Transaction) -> ErasedValue + Send + Sync>;

/// Type-erased runtime descriptor for a [`StateField`].
#[derive(Clone)]
pub(crate) struct ErasedStateField {
    pub field_id: TypeId,
    pub type_name: &'static str,
    pub dependencies: Vec<TypeId>,
    pub providers: Vec<ErasedFacetProvider>,
    pub create_fn: FieldCreateFn,
    pub update_fn: FieldUpdateFn,
}

/// Builder wrapping a [`StateField`] implementation to attach dependencies and
/// dynamic [`Facet`] providers before converting into an [`Extension`].
pub struct StateFieldExt<F: StateField> {
    field: Arc<F>,
    dependencies: Vec<TypeId>,
    providers: Vec<ErasedFacetProvider>,
}

impl<F: StateField> StateFieldExt<F> {
    /// Wraps `field` so it can be registered as an [`Extension`].
    pub fn new(field: F) -> Self {
        Self {
            field: Arc::new(field),
            dependencies: Vec::new(),
            providers: Vec::new(),
        }
    }

    /// Declares that `F` reads `Dep`'s updated value during `create`/`update`,
    /// guaranteeing `Dep` is always initialized and updated before `F`.
    pub fn depends_on<Dep: StateField>(mut self) -> Self {
        let dep_id = TypeId::of::<Dep>();
        if !self.dependencies.contains(&dep_id) {
            self.dependencies.push(dep_id);
        }
        self
    }

    /// Dynamically contributes one input to facet `Target` derived from this field's value.
    pub fn provide<Target: Facet>(
        mut self,
        f: impl Fn(&F::Value) -> Target::Input + Send + Sync + 'static,
    ) -> Self {
        self.providers.push(ErasedFacetProvider {
            facet_id: TypeId::of::<Target>(),
            field_id: TypeId::of::<F>(),
            combine: combine_erased::<Target>,
            extract: Arc::new(move |raw| {
                let val = raw
                    .downcast_ref::<F::Value>()
                    .expect("StateField value TypeId mismatch");
                vec![Arc::new(f(val)) as Arc<dyn Any + Send + Sync>]
            }),
        });
        self
    }

    /// Dynamically contributes zero or one input to facet `Target` derived from this field's value.
    pub fn provide_opt<Target: Facet>(
        mut self,
        f: impl Fn(&F::Value) -> Option<Target::Input> + Send + Sync + 'static,
    ) -> Self {
        self.providers.push(ErasedFacetProvider {
            facet_id: TypeId::of::<Target>(),
            field_id: TypeId::of::<F>(),
            combine: combine_erased::<Target>,
            extract: Arc::new(move |raw| {
                let val = raw
                    .downcast_ref::<F::Value>()
                    .expect("StateField value TypeId mismatch");
                match f(val) {
                    Some(input) => vec![Arc::new(input) as Arc<dyn Any + Send + Sync>],
                    None => Vec::new(),
                }
            }),
        });
        self
    }

    /// Dynamically contributes any number of inputs to facet `Target` derived from this field's value.
    pub fn provide_many<Target: Facet>(
        mut self,
        f: impl Fn(&F::Value) -> Vec<Target::Input> + Send + Sync + 'static,
    ) -> Self {
        self.providers.push(ErasedFacetProvider {
            facet_id: TypeId::of::<Target>(),
            field_id: TypeId::of::<F>(),
            combine: combine_erased::<Target>,
            extract: Arc::new(move |raw| {
                let val = raw
                    .downcast_ref::<F::Value>()
                    .expect("StateField value TypeId mismatch");
                f(val)
                    .into_iter()
                    .map(|input| Arc::new(input) as Arc<dyn Any + Send + Sync>)
                    .collect()
            }),
        });
        self
    }

    pub(crate) fn into_erased(self) -> ErasedStateField {
        let field_for_create = Arc::clone(&self.field);
        let field_for_update = Arc::clone(&self.field);
        ErasedStateField {
            field_id: TypeId::of::<F>(),
            type_name: std::any::type_name::<F>(),
            dependencies: self.dependencies,
            providers: self.providers,
            create_fn: Arc::new(move |state| {
                Arc::new(field_for_create.create(state)) as Arc<dyn Any + Send + Sync>
            }),
            update_fn: Arc::new(move |raw_prev, tr| {
                let prev = raw_prev
                    .downcast_ref::<F::Value>()
                    .expect("StateField value TypeId mismatch")
                    .clone();
                Arc::new(field_for_update.update(prev, tr)) as Arc<dyn Any + Send + Sync>
            }),
        }
    }
}

impl<F: StateField> IntoExtension for StateFieldExt<F> {
    fn into_extension(self) -> Extension {
        Extension::from_state_field(self.into_erased())
    }
}
