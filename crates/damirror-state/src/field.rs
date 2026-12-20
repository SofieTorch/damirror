//! Typed persistent plugin state stored inside [`EditorState`].
//!
//! Supports both:
//! - Compile-time singleton fields implementing [`StateField`] (accessed via
//!   `state.field::<MyField>()`)
//! - Runtime-keyed multi-instance fields created via [`StateFieldKey::new`] (accessed via
//!   `state.field_by_key(key)`), allowing multiple independent instances of the same value
//!   type `T` to coexist in one [`EditorState`].

use std::any::{Any, TypeId};
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::extension::{Extension, IntoExtension};
use crate::facet::{ErasedFacetProvider, Facet, combine_erased};
use crate::state::EditorState;
use crate::transaction::Transaction;

static NEXT_DYNAMIC_FIELD_ID: AtomicU64 = AtomicU64::new(1);

/// Internal identity key for a state field — either a compile-time [`TypeId`] (for
/// singleton [`StateField`]s) or a unique runtime `u64` (for [`StateFieldKey`]s).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum FieldId {
    Typed(TypeId),
    Dynamic(u64),
}

/// Defines a strongly-typed persistent state slot in [`EditorState`].
///
/// The implementing struct acts both as optional configuration (passed when
/// registering the extension) and as the compile-time type key used by
/// `state.field::<MyField>()`.
///
/// For plugins that need multiple independent instances of the same field type in a
/// single [`EditorState`], use [`StateFieldKey`] instead.
pub trait StateField: Send + Sync + 'static {
    /// Immutable value stored per [`EditorState`] snapshot.
    type Value: Clone + Send + Sync + 'static;

    /// Initializes the field value when an [`EditorState`] is created or when
    /// the field is newly added via [`Compartment`](crate::extension::Compartment) reconfiguration.
    fn create(&self, state: &EditorState) -> Self::Value;

    /// Computes the next value in response to a [`Transaction`].
    fn update(&self, value: Self::Value, tr: &Transaction) -> Self::Value;

    /// Zero-clone fast-path update hook: return `None` to keep the existing `Arc<Self::Value>`
    /// untouched (skipping both `Self::Value::clone()` and dynamic facet re-evaluation when
    /// nothing changed), or `Some(next)` to store a new value.
    fn update_ref(&self, value: &Self::Value, tr: &Transaction) -> Option<Self::Value> {
        Some(self.update(value.clone(), tr))
    }
}

type ErasedValue = Arc<dyn Any + Send + Sync>;
type FieldCreateFn = Arc<dyn Fn(&EditorState) -> ErasedValue + Send + Sync>;
type FieldUpdateFn = Arc<dyn Fn(&ErasedValue, &Transaction) -> ErasedValue + Send + Sync>;

/// Type-erased runtime descriptor for a [`StateField`] or [`StateFieldKey`].
#[derive(Clone)]
pub(crate) struct ErasedStateField {
    pub field_id: FieldId,
    pub type_name: &'static str,
    pub dependencies: Vec<FieldId>,
    pub providers: Vec<ErasedFacetProvider>,
    pub create_fn: FieldCreateFn,
    pub update_fn: FieldUpdateFn,
}

/// Builder wrapping a [`StateField`] implementation to attach dependencies and
/// dynamic [`Facet`] providers before converting into an [`Extension`].
pub struct StateFieldExt<F: StateField> {
    field: Arc<F>,
    dependencies: Vec<FieldId>,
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
        let dep_id = FieldId::Typed(TypeId::of::<Dep>());
        if !self.dependencies.contains(&dep_id) {
            self.dependencies.push(dep_id);
        }
        self
    }

    /// Declares that `F` reads a dynamic [`StateFieldKey`]'s updated value during
    /// `create`/`update`, guaranteeing `dep` is initialized and updated first.
    pub fn depends_on_key<DepT: Clone + Send + Sync + 'static>(
        mut self,
        dep: StateFieldKey<DepT>,
    ) -> Self {
        let dep_id = dep.field_id();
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
            field_id: FieldId::Typed(TypeId::of::<F>()),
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
            field_id: FieldId::Typed(TypeId::of::<F>()),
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
            field_id: FieldId::Typed(TypeId::of::<F>()),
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
            field_id: FieldId::Typed(TypeId::of::<F>()),
            type_name: std::any::type_name::<F>(),
            dependencies: self.dependencies,
            providers: self.providers,
            create_fn: Arc::new(move |state| {
                Arc::new(field_for_create.create(state)) as Arc<dyn Any + Send + Sync>
            }),
            update_fn: Arc::new(move |raw_prev, tr| {
                let prev = raw_prev
                    .as_ref()
                    .downcast_ref::<F::Value>()
                    .expect("StateField value TypeId mismatch");
                match field_for_update.update_ref(prev, tr) {
                    Some(next) => Arc::new(next) as ErasedValue,
                    None => Arc::clone(raw_prev),
                }
            }),
        }
    }
}

impl<F: StateField> IntoExtension for StateFieldExt<F> {
    fn into_extension(self) -> Extension {
        Extension::from_state_field(self.into_erased())
    }
}

// ---------------------------------------------------------------------------
// Multi-instance runtime-keyed state fields (`StateFieldKey<T>`)
// ---------------------------------------------------------------------------

/// A unique runtime handle for a multi-instance state field storing `T` in [`EditorState`].
///
/// Mirrors CodeMirror 6's `StateField.define(...)`: each call to [`StateFieldKey::new`]
/// allocates a distinct slot ID so multiple independent fields sharing the same Rust value
/// type `T` can coexist in one [`EditorState`] without colliding.
pub struct StateFieldKey<T: Clone + Send + Sync + 'static> {
    id: u64,
    _marker: PhantomData<fn() -> T>,
}

impl<T: Clone + Send + Sync + 'static> Copy for StateFieldKey<T> {}

impl<T: Clone + Send + Sync + 'static> Clone for StateFieldKey<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: Clone + Send + Sync + 'static> std::fmt::Debug for StateFieldKey<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StateFieldKey")
            .field("id", &self.id)
            .field("type", &std::any::type_name::<T>())
            .finish()
    }
}

impl<T: Clone + Send + Sync + 'static> PartialEq for StateFieldKey<T> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl<T: Clone + Send + Sync + 'static> Eq for StateFieldKey<T> {}

impl<T: Clone + Send + Sync + 'static> Hash for StateFieldKey<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

impl<T: Clone + Send + Sync + 'static> Default for StateFieldKey<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Clone + Send + Sync + 'static> StateFieldKey<T> {
    /// Allocates a new globally unique state field slot for values of type `T`.
    pub fn new() -> Self {
        Self {
            id: NEXT_DYNAMIC_FIELD_ID.fetch_add(1, Ordering::Relaxed),
            _marker: PhantomData,
        }
    }

    /// Returns the numeric runtime identifier of this field key.
    #[inline]
    pub fn id(&self) -> u64 {
        self.id
    }

    #[inline]
    pub(crate) fn field_id(&self) -> FieldId {
        FieldId::Dynamic(self.id)
    }

    /// Defines the `create` and `update` lifecycle for this field slot, returning a
    /// [`DynamicFieldExt`] builder that can declare dependencies and facet providers.
    pub fn define(
        self,
        create: impl Fn(&EditorState) -> T + Send + Sync + 'static,
        update: impl Fn(T, &Transaction) -> T + Send + Sync + 'static,
    ) -> DynamicFieldExt<T> {
        DynamicFieldExt {
            key: self,
            create_fn: Arc::new(move |state| Arc::new(create(state)) as ErasedValue),
            update_fn: Arc::new(move |raw_prev, tr| {
                let prev = raw_prev
                    .as_ref()
                    .downcast_ref::<T>()
                    .expect("StateFieldKey value TypeId mismatch")
                    .clone();
                Arc::new(update(prev, tr)) as ErasedValue
            }),
            dependencies: Vec::new(),
            providers: Vec::new(),
            _marker: PhantomData,
        }
    }

    /// Creates an [`Extension`] deriving one input for facet `Target` from this field key
    /// (the dynamic-key counterpart to [`facet_from_field`](crate::facet::facet_from_field)).
    pub fn provide_facet<Target: Facet>(
        self,
        extract: impl Fn(&T) -> Target::Input + Send + Sync + 'static,
    ) -> Extension {
        Extension::from_facet_provider(ErasedFacetProvider {
            facet_id: TypeId::of::<Target>(),
            field_id: self.field_id(),
            combine: combine_erased::<Target>,
            extract: Arc::new(move |raw| {
                let val = raw
                    .downcast_ref::<T>()
                    .expect("StateFieldKey value TypeId mismatch");
                vec![Arc::new(extract(val)) as ErasedValue]
            }),
        })
    }

    /// Like [`Self::provide_facet`], deriving zero or more inputs into `Target`.
    pub fn provide_facet_many<Target: Facet>(
        self,
        extract: impl Fn(&T) -> Vec<Target::Input> + Send + Sync + 'static,
    ) -> Extension {
        Extension::from_facet_provider(ErasedFacetProvider {
            facet_id: TypeId::of::<Target>(),
            field_id: self.field_id(),
            combine: combine_erased::<Target>,
            extract: Arc::new(move |raw| {
                let val = raw
                    .downcast_ref::<T>()
                    .expect("StateFieldKey value TypeId mismatch");
                extract(val)
                    .into_iter()
                    .map(|input| Arc::new(input) as ErasedValue)
                    .collect()
            }),
        })
    }
}

/// Extension builder produced by [`StateFieldKey::define`].
pub struct DynamicFieldExt<T: Clone + Send + Sync + 'static> {
    key: StateFieldKey<T>,
    create_fn: FieldCreateFn,
    update_fn: FieldUpdateFn,
    dependencies: Vec<FieldId>,
    providers: Vec<ErasedFacetProvider>,
    _marker: PhantomData<fn() -> T>,
}

impl<T: Clone + Send + Sync + 'static> DynamicFieldExt<T> {
    /// Declares a topological dependency on a singleton [`StateField`] `Dep`.
    pub fn depends_on<Dep: StateField>(mut self) -> Self {
        let dep_id = FieldId::Typed(TypeId::of::<Dep>());
        if !self.dependencies.contains(&dep_id) {
            self.dependencies.push(dep_id);
        }
        self
    }

    /// Declares a topological dependency on another [`StateFieldKey`].
    pub fn depends_on_key<DepT: Clone + Send + Sync + 'static>(
        mut self,
        dep: StateFieldKey<DepT>,
    ) -> Self {
        let dep_id = dep.field_id();
        if !self.dependencies.contains(&dep_id) {
            self.dependencies.push(dep_id);
        }
        self
    }

    /// Dynamically contributes one input to facet `Target` derived from this field's value.
    pub fn provide<Target: Facet>(
        mut self,
        f: impl Fn(&T) -> Target::Input + Send + Sync + 'static,
    ) -> Self {
        self.providers.push(ErasedFacetProvider {
            facet_id: TypeId::of::<Target>(),
            field_id: self.key.field_id(),
            combine: combine_erased::<Target>,
            extract: Arc::new(move |raw| {
                let val = raw
                    .downcast_ref::<T>()
                    .expect("StateFieldKey value TypeId mismatch");
                vec![Arc::new(f(val)) as ErasedValue]
            }),
        });
        self
    }

    /// Dynamically contributes zero or one input to facet `Target` derived from this field's value.
    pub fn provide_opt<Target: Facet>(
        mut self,
        f: impl Fn(&T) -> Option<Target::Input> + Send + Sync + 'static,
    ) -> Self {
        self.providers.push(ErasedFacetProvider {
            facet_id: TypeId::of::<Target>(),
            field_id: self.key.field_id(),
            combine: combine_erased::<Target>,
            extract: Arc::new(move |raw| {
                let val = raw
                    .downcast_ref::<T>()
                    .expect("StateFieldKey value TypeId mismatch");
                match f(val) {
                    Some(input) => vec![Arc::new(input) as ErasedValue],
                    None => Vec::new(),
                }
            }),
        });
        self
    }

    /// Dynamically contributes any number of inputs to facet `Target` derived from this field's value.
    pub fn provide_many<Target: Facet>(
        mut self,
        f: impl Fn(&T) -> Vec<Target::Input> + Send + Sync + 'static,
    ) -> Self {
        self.providers.push(ErasedFacetProvider {
            facet_id: TypeId::of::<Target>(),
            field_id: self.key.field_id(),
            combine: combine_erased::<Target>,
            extract: Arc::new(move |raw| {
                let val = raw
                    .downcast_ref::<T>()
                    .expect("StateFieldKey value TypeId mismatch");
                f(val)
                    .into_iter()
                    .map(|input| Arc::new(input) as ErasedValue)
                    .collect()
            }),
        });
        self
    }

    pub(crate) fn into_erased(self) -> ErasedStateField {
        ErasedStateField {
            field_id: self.key.field_id(),
            type_name: std::any::type_name::<T>(),
            dependencies: self.dependencies,
            providers: self.providers,
            create_fn: self.create_fn,
            update_fn: self.update_fn,
        }
    }
}

impl<T: Clone + Send + Sync + 'static> IntoExtension for DynamicFieldExt<T> {
    fn into_extension(self) -> Extension {
        Extension::from_state_field(self.into_erased())
    }
}
