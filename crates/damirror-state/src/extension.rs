//! Composable [`Extension`] trees, runtime-reconfigurable [`Compartment`]s,
//! and the resolved configuration graph.

use std::any::{Any, TypeId};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::facet::{CombineFn, ErasedFacetInput, ErasedFacetProvider, Facet, Precedence};
use crate::field::{ErasedStateField, FieldId};
use crate::transaction::StateEffect;

static NEXT_COMPARTMENT_ID: AtomicU64 = AtomicU64::new(1);

/// A handle to a dynamically reconfigurable slot inside an editor's [`Extension`] tree.
///
/// Wrapping an extension in `compartment.of(ext)` allows swapping it later via a
/// transaction carrying `compartment.reconfigure(new_ext)` without recreating
/// `EditorView` or losing document/selection/history state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Compartment {
    id: u64,
}

impl Default for Compartment {
    fn default() -> Self {
        Self::new()
    }
}

impl Compartment {
    /// Creates a new globally unique compartment handle.
    pub fn new() -> Self {
        Self {
            id: NEXT_COMPARTMENT_ID.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// Returns this compartment's internal identifier.
    #[inline]
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Wraps `ext` in this compartment slot.
    pub fn of(&self, ext: impl IntoExtension) -> Extension {
        Extension(ExtensionInner::Compartment {
            id: self.id,
            inner: Arc::new(ext.into_extension()),
        })
    }

    /// Creates a [`StateEffect`] that replaces this compartment's active extension
    /// when dispatched in a transaction.
    pub fn reconfigure(&self, ext: impl IntoExtension) -> StateEffect {
        StateEffect::new(CompartmentReconfigure {
            id: self.id,
            extension: ext.into_extension(),
        })
    }
}

/// Internal effect payload produced by [`Compartment::reconfigure`].
#[derive(Clone)]
pub(crate) struct CompartmentReconfigure {
    pub id: u64,
    pub extension: Extension,
}

/// Effect payload that replaces the editor's entire root extension tree while
/// keeping document, selection, and surviving [`StateField`](crate::field::StateField) values.
#[derive(Clone)]
pub struct ReconfigureAll {
    pub extension: Extension,
}

impl ReconfigureAll {
    /// Creates a [`StateEffect`] that replaces all extensions on the editor.
    pub fn effect(ext: impl IntoExtension) -> StateEffect {
        StateEffect::new(Self {
            extension: ext.into_extension(),
        })
    }
}

/// A composable unit of editor configuration: facet inputs, state fields,
/// compartments, precedence wrappers, opaque view extensions, or nested groups.
#[derive(Clone)]
pub struct Extension(ExtensionInner);

#[derive(Clone)]
enum ExtensionInner {
    Empty,
    FacetInput(ErasedFacetInput),
    FacetProvider(ErasedFacetProvider),
    StateField(ErasedStateField),
    Compartment {
        id: u64,
        inner: Arc<Extension>,
    },
    Precedence {
        precedence: Precedence,
        inner: Arc<Extension>,
    },
    /// Opaque extension payload consumed by higher layers (such as `damirror-view`
    /// for `ViewPlugin` factories) without coupling `damirror-state` to GPUI.
    ViewData(Arc<dyn Any + Send + Sync>),
    Group(Arc<[Extension]>),
}

impl Default for Extension {
    fn default() -> Self {
        Self::empty()
    }
}

impl Extension {
    /// Empty no-op extension.
    pub fn empty() -> Self {
        Self(ExtensionInner::Empty)
    }

    /// Contributes a static value to facet `F`.
    pub fn facet<F: Facet>(value: F::Input) -> Self {
        Self(ExtensionInner::FacetInput(ErasedFacetInput::new::<F>(
            value,
        )))
    }

    /// Wraps this extension at an explicit [`Precedence`] tier.
    pub fn with_precedence(self, precedence: Precedence) -> Self {
        Self(ExtensionInner::Precedence {
            precedence,
            inner: Arc::new(self),
        })
    }

    /// Wraps an opaque payload for consumption by `damirror-view` or other host layers.
    pub fn view_data<T: Send + Sync + 'static>(data: T) -> Self {
        Self(ExtensionInner::ViewData(Arc::new(data)))
    }

    /// Combines multiple extensions into one.
    pub fn group(exts: impl IntoIterator<Item = Extension>) -> Self {
        Self(ExtensionInner::Group(
            exts.into_iter().collect::<Vec<_>>().into(),
        ))
    }

    pub(crate) fn from_facet_input(input: ErasedFacetInput) -> Self {
        Self(ExtensionInner::FacetInput(input))
    }

    pub(crate) fn from_facet_provider(provider: ErasedFacetProvider) -> Self {
        Self(ExtensionInner::FacetProvider(provider))
    }

    pub(crate) fn from_state_field(field: ErasedStateField) -> Self {
        Self(ExtensionInner::StateField(field))
    }
}

/// Trait allowing flexible extension arguments (single extensions, `Vec`, arrays, tuples).
pub trait IntoExtension {
    fn into_extension(self) -> Extension;
}

impl IntoExtension for Extension {
    #[inline]
    fn into_extension(self) -> Extension {
        self
    }
}

impl IntoExtension for () {
    #[inline]
    fn into_extension(self) -> Extension {
        Extension::empty()
    }
}

impl<T: IntoExtension> IntoExtension for Option<T> {
    fn into_extension(self) -> Extension {
        match self {
            Some(ext) => ext.into_extension(),
            None => Extension::empty(),
        }
    }
}

impl<T: IntoExtension> IntoExtension for Vec<T> {
    fn into_extension(self) -> Extension {
        Extension::group(self.into_iter().map(IntoExtension::into_extension))
    }
}

impl<T: IntoExtension, const N: usize> IntoExtension for [T; N] {
    fn into_extension(self) -> Extension {
        Extension::group(self.into_iter().map(IntoExtension::into_extension))
    }
}

macro_rules! impl_into_extension_tuple {
    ($($name:ident : $idx:tt),+) => {
        impl<$($name: IntoExtension),+> IntoExtension for ($($name,)+) {
            fn into_extension(self) -> Extension {
                Extension::group([$(self.$idx.into_extension()),+])
            }
        }
    };
}

impl_into_extension_tuple!(A: 0, B: 1);
impl_into_extension_tuple!(A: 0, B: 1, C: 2);
impl_into_extension_tuple!(A: 0, B: 1, C: 2, D: 3);
impl_into_extension_tuple!(A: 0, B: 1, C: 2, D: 3, E: 4);
impl_into_extension_tuple!(A: 0, B: 1, C: 2, D: 3, E: 4, F: 5);
impl_into_extension_tuple!(A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6);
impl_into_extension_tuple!(A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6, H: 7);
impl_into_extension_tuple!(A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6, H: 7, I: 8);
impl_into_extension_tuple!(A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6, H: 7, I: 8, J: 9);
impl_into_extension_tuple!(A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6, H: 7, I: 8, J: 9, K: 10);
impl_into_extension_tuple!(A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6, H: 7, I: 8, J: 9, K: 10, L: 11);
impl_into_extension_tuple!(A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6, H: 7, I: 8, J: 9, K: 10, L: 11, M: 12);
impl_into_extension_tuple!(A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6, H: 7, I: 8, J: 9, K: 10, L: 11, M: 12, N: 13);
impl_into_extension_tuple!(A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6, H: 7, I: 8, J: 9, K: 10, L: 11, M: 12, N: 13, O: 14);
impl_into_extension_tuple!(A: 0, B: 1, C: 2, D: 3, E: 4, F: 5, G: 6, H: 7, I: 8, J: 9, K: 10, L: 11, M: 12, N: 13, O: 14, P: 15);

/// A single source of inputs for a facet, ordered by `(precedence, order)`.
#[derive(Clone)]
pub(crate) enum FacetSourceKind {
    Static(Arc<dyn Any + Send + Sync>),
    Dynamic(ErasedFacetProvider),
}

#[derive(Clone)]
pub(crate) struct FacetSource {
    pub precedence: Precedence,
    pub order: usize,
    pub kind: FacetSourceKind,
}

#[derive(Clone)]
pub(crate) struct FacetPlan {
    pub combine: CombineFn,
    pub sources: Vec<FacetSource>,
    pub has_dynamic: bool,
}

/// Resolved, flattened extension configuration attached to an [`EditorState`](crate::state::EditorState).
#[derive(Clone)]
pub(crate) struct Configuration {
    pub root: Extension,
    /// Only explicitly applied `Compartment::reconfigure` overrides (never implicit defaults).
    pub overrides: HashMap<u64, Extension>,
    /// Resolved active extension for every compartment currently mounted in `root`.
    pub compartments: HashMap<u64, Extension>,
    /// StateFields sorted in topological dependency order.
    pub fields: Vec<ErasedStateField>,
    pub facets: HashMap<TypeId, FacetPlan>,
    /// Fields that dynamically contribute to at least one facet.
    pub dynamic_provider_fields: HashSet<FieldId>,
    pub view_data: Vec<Arc<dyn Any + Send + Sync>>,
}

impl Configuration {
    pub fn resolve(root: Extension, mut compartment_overrides: HashMap<u64, Extension>) -> Self {
        let mut collector = Collector {
            overrides: &compartment_overrides,
            active_compartments: HashMap::new(),
            visiting_compartments: Vec::new(),
            order: 0,
            fields_in_order: Vec::new(),
            seen_fields: HashSet::new(),
            facets: HashMap::new(),
            view_data: Vec::new(),
        };

        collector.visit(&root, Precedence::Default);

        let Collector {
            active_compartments,
            fields_in_order,
            mut facets,
            mut view_data,
            ..
        } = collector;

        // Prune overrides for compartments that are no longer mounted in the resolved tree.
        compartment_overrides.retain(|id, _| active_compartments.contains_key(id));

        // Sort all facet sources stably by `(precedence, order)` and record dynamic providers.
        let mut dynamic_provider_fields = HashSet::new();
        for plan in facets.values_mut() {
            plan.sources.sort_by_key(|s| (s.precedence, s.order));
            let mut has_dynamic = false;
            for s in &plan.sources {
                if let FacetSourceKind::Dynamic(p) = &s.kind {
                    dynamic_provider_fields.insert(p.field_id);
                    has_dynamic = true;
                }
            }
            plan.has_dynamic = has_dynamic;
        }

        // Sort view_data stably by `(precedence, order)`.
        view_data.sort_by_key(|(prec, ord, _)| (*prec, *ord));
        let view_data = view_data.into_iter().map(|(_, _, d)| d).collect();

        // Topologically sort StateFields based on explicit `dependencies`.
        let fields = topo_sort_fields(fields_in_order);

        Self {
            root,
            overrides: compartment_overrides,
            compartments: active_compartments,
            fields,
            facets,
            dynamic_provider_fields,
            view_data,
        }
    }

    fn evaluate_plan(
        plan: &FacetPlan,
        field_values: &HashMap<FieldId, Arc<dyn Any + Send + Sync>>,
        fallback_fields: Option<&HashMap<FieldId, Arc<dyn Any + Send + Sync>>>,
        static_only: bool,
    ) -> Arc<dyn Any + Send + Sync> {
        let mut owned_inputs: Vec<Arc<dyn Any + Send + Sync>> = Vec::new();
        for source in &plan.sources {
            match &source.kind {
                FacetSourceKind::Static(val) => owned_inputs.push(Arc::clone(val)),
                FacetSourceKind::Dynamic(provider) => {
                    if !static_only
                        && let Some(field_val) = field_values
                            .get(&provider.field_id)
                            .or_else(|| fallback_fields.and_then(|fb| fb.get(&provider.field_id)))
                    {
                        owned_inputs.extend((provider.extract)(field_val.as_ref()));
                    }
                }
            }
        }
        let refs: Vec<&dyn Any> = owned_inputs
            .iter()
            .map(|a| a.as_ref() as &dyn Any)
            .collect();
        (plan.combine)(&refs)
    }

    /// Recomputes all facets using `field_values`.
    ///
    /// If `static_only` is `true`, dynamic `StateField` providers are skipped.
    pub fn evaluate_facets(
        &self,
        field_values: &HashMap<FieldId, Arc<dyn Any + Send + Sync>>,
        static_only: bool,
    ) -> HashMap<TypeId, Arc<dyn Any + Send + Sync>> {
        self.evaluate_facets_with_fallback(field_values, None, static_only)
    }

    pub fn evaluate_facets_with_fallback(
        &self,
        field_values: &HashMap<FieldId, Arc<dyn Any + Send + Sync>>,
        fallback_fields: Option<&HashMap<FieldId, Arc<dyn Any + Send + Sync>>>,
        static_only: bool,
    ) -> HashMap<TypeId, Arc<dyn Any + Send + Sync>> {
        let mut outputs = HashMap::with_capacity(self.facets.len());
        for (&facet_id, plan) in &self.facets {
            outputs.insert(
                facet_id,
                Self::evaluate_plan(plan, field_values, fallback_fields, static_only),
            );
        }
        outputs
    }

    /// Recomputes only facets that have dynamic `StateField` providers, reusing
    /// cached `Arc` outputs from `prev_facets` for all purely static facets.
    pub fn evaluate_dynamic_facets(
        &self,
        prev_facets: &HashMap<TypeId, Arc<dyn Any + Send + Sync>>,
        field_values: &HashMap<FieldId, Arc<dyn Any + Send + Sync>>,
    ) -> HashMap<TypeId, Arc<dyn Any + Send + Sync>> {
        let mut outputs = prev_facets.clone();
        for (&facet_id, plan) in &self.facets {
            if plan.has_dynamic {
                outputs.insert(
                    facet_id,
                    Self::evaluate_plan(plan, field_values, None, false),
                );
            }
        }
        outputs
    }

    /// Evaluates a single [`Facet`] on demand against `field_values` (with an optional
    /// fallback map for fields not yet updated during a transaction).
    pub fn evaluate_single_facet<F: Facet>(
        &self,
        field_values: &HashMap<FieldId, Arc<dyn Any + Send + Sync>>,
        fallback_fields: Option<&HashMap<FieldId, Arc<dyn Any + Send + Sync>>>,
    ) -> Arc<F::Output> {
        if let Some(plan) = self.facets.get(&TypeId::of::<F>()) {
            let combined = Self::evaluate_plan(plan, field_values, fallback_fields, false);
            combined
                .downcast::<F::Output>()
                .expect("facet output TypeId mismatch")
        } else {
            Arc::new(F::combine(&[]))
        }
    }
}

struct Collector<'a> {
    overrides: &'a HashMap<u64, Extension>,
    active_compartments: HashMap<u64, Extension>,
    visiting_compartments: Vec<u64>,
    order: usize,
    fields_in_order: Vec<ErasedStateField>,
    seen_fields: HashSet<FieldId>,
    facets: HashMap<TypeId, FacetPlan>,
    view_data: Vec<(Precedence, usize, Arc<dyn Any + Send + Sync>)>,
}

impl<'a> Collector<'a> {
    fn next_order(&mut self) -> usize {
        let o = self.order;
        self.order += 1;
        o
    }

    fn visit(&mut self, ext: &Extension, prec: Precedence) {
        match &ext.0 {
            ExtensionInner::Empty => {}
            ExtensionInner::FacetInput(input) => {
                let order = self.next_order();
                let plan = self
                    .facets
                    .entry(input.facet_id)
                    .or_insert_with(|| FacetPlan {
                        combine: input.combine,
                        sources: Vec::new(),
                        has_dynamic: false,
                    });
                plan.sources.push(FacetSource {
                    precedence: prec,
                    order,
                    kind: FacetSourceKind::Static(Arc::clone(&input.value)),
                });
            }
            ExtensionInner::FacetProvider(provider) => {
                let order = self.next_order();
                let plan = self
                    .facets
                    .entry(provider.facet_id)
                    .or_insert_with(|| FacetPlan {
                        combine: provider.combine,
                        sources: Vec::new(),
                        has_dynamic: false,
                    });
                plan.sources.push(FacetSource {
                    precedence: prec,
                    order,
                    kind: FacetSourceKind::Dynamic(provider.clone()),
                });
            }
            ExtensionInner::StateField(field) => {
                if self.seen_fields.insert(field.field_id) {
                    self.fields_in_order.push(field.clone());
                    for provider in &field.providers {
                        let order = self.next_order();
                        let plan =
                            self.facets
                                .entry(provider.facet_id)
                                .or_insert_with(|| FacetPlan {
                                    combine: provider.combine,
                                    sources: Vec::new(),
                                    has_dynamic: false,
                                });
                        plan.sources.push(FacetSource {
                            precedence: prec,
                            order,
                            kind: FacetSourceKind::Dynamic(provider.clone()),
                        });
                    }
                }
            }
            ExtensionInner::Compartment { id, inner } => {
                // Guard against self-referential or mutually cyclic compartment overrides
                // (e.g. `comp.reconfigure(comp.of(...))`) so reconfiguration never aborts
                // with a stack overflow.
                if self.visiting_compartments.contains(id) {
                    return;
                }
                let effective = self
                    .overrides
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| (**inner).clone());
                self.active_compartments.insert(*id, effective.clone());
                self.visiting_compartments.push(*id);
                self.visit(&effective, prec);
                self.visiting_compartments.pop();
            }
            ExtensionInner::Precedence { precedence, inner } => {
                self.visit(inner, *precedence);
            }
            ExtensionInner::ViewData(data) => {
                let order = self.next_order();
                self.view_data.push((prec, order, Arc::clone(data)));
            }
            ExtensionInner::Group(items) => {
                for item in items.iter() {
                    self.visit(item, prec);
                }
            }
        }
    }
}

fn topo_sort_fields(fields: Vec<ErasedStateField>) -> Vec<ErasedStateField> {
    if fields.is_empty() {
        return fields;
    }

    let index_by_id: HashMap<FieldId, usize> = fields
        .iter()
        .enumerate()
        .map(|(i, f)| (f.field_id, i))
        .collect();

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mark {
        Unvisited,
        Visiting,
        Visited,
    }

    let mut marks = vec![Mark::Unvisited; fields.len()];
    let mut order = Vec::with_capacity(fields.len());

    fn dfs(
        idx: usize,
        fields: &[ErasedStateField],
        index_by_id: &HashMap<FieldId, usize>,
        marks: &mut [Mark],
        order: &mut Vec<usize>,
    ) {
        match marks[idx] {
            Mark::Visited => return,
            Mark::Visiting => {
                panic!(
                    "cyclic StateField dependency detected involving `{}`",
                    fields[idx].type_name
                );
            }
            Mark::Unvisited => {}
        }
        marks[idx] = Mark::Visiting;
        for dep_id in &fields[idx].dependencies {
            if let Some(&dep_idx) = index_by_id.get(dep_id) {
                dfs(dep_idx, fields, index_by_id, marks, order);
            }
        }
        marks[idx] = Mark::Visited;
        order.push(idx);
    }

    for i in 0..fields.len() {
        dfs(i, &fields, &index_by_id, &mut marks, &mut order);
    }

    let mut slots: Vec<Option<ErasedStateField>> = fields.into_iter().map(Some).collect();
    order
        .into_iter()
        .map(|idx| slots[idx].take().expect("each field visited once"))
        .collect()
}
