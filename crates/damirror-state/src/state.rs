//! Immutable [`EditorState`] snapshot and transaction execution pipeline.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::Arc;

use crate::builtin::{FilterResult, ReadOnly, TransactionExtender, TransactionFilter};
use crate::change::{ChangeError, ChangeSet};
use crate::extension::{
    Compartment, CompartmentReconfigure, Configuration, Extension, IntoExtension, ReconfigureAll,
};
use crate::facet::Facet;
use crate::field::{FieldId, StateField, StateFieldKey};
use crate::selection::{EditorSelection, SelectionRange};
use crate::text::Text;
use crate::transaction::{Annotation, StateEffect, Transaction, TransactionSpec};

/// An immutable, cheaply cloneable snapshot of editor document, selection,
/// plugin [`StateField`] values, and resolved [`Facet`] outputs.
#[derive(Clone)]
pub struct EditorState {
    doc: Text,
    selection: EditorSelection,
    pub(crate) fields: Arc<HashMap<FieldId, Arc<dyn Any + Send + Sync>>>,
    facets: Arc<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
    config: Arc<Configuration>,
}

fn clamp_selection_to_doc(selection: EditorSelection, doc: &Text) -> EditorSelection {
    let doc_len = doc.len_bytes();
    // Fast path (99% of edits): single cursor already in bounds and on a valid UTF-8 boundary.
    if selection.ranges().len() == 1 {
        let r = selection.main();
        if r.anchor <= doc_len && r.head <= doc_len {
            let valid = if r.is_empty() {
                doc.is_char_boundary(r.head)
            } else {
                doc.is_char_boundary(r.anchor) && doc.is_char_boundary(r.head)
            };
            if valid {
                return selection;
            }
        }
    }

    let clamped = selection.clamp(doc_len);
    let needs_snap = clamped.ranges().iter().any(|r| {
        if r.is_empty() {
            !doc.is_char_boundary(r.head)
        } else {
            !doc.is_char_boundary(r.anchor) || !doc.is_char_boundary(r.head)
        }
    });
    if !needs_snap {
        return clamped;
    }
    let main_idx = clamped.main_index();
    let snapped: Vec<SelectionRange> = clamped
        .ranges()
        .iter()
        .map(|r| {
            let a = doc.floor_char_boundary(r.anchor);
            let h = if r.is_empty() {
                a
            } else {
                doc.floor_char_boundary(r.head)
            };
            SelectionRange::range(a, h).with_affinity(r.affinity)
        })
        .collect();
    EditorSelection::create(snapped, main_idx)
}

impl EditorState {
    /// Creates a new `EditorState` with cursor at byte offset `0`.
    pub fn create(doc: impl Into<Text>, extensions: impl IntoExtension) -> Self {
        Self::create_with_selection(doc, EditorSelection::cursor(0), extensions)
    }

    /// Creates a new `EditorState` with an explicit initial selection (clamped to `doc`).
    pub fn create_with_selection(
        doc: impl Into<Text>,
        selection: EditorSelection,
        extensions: impl IntoExtension,
    ) -> Self {
        let doc = doc.into();
        let selection = clamp_selection_to_doc(selection, &doc);
        let config = Arc::new(Configuration::resolve(
            extensions.into_extension(),
            HashMap::new(),
        ));

        // 1. Evaluate static facets first so `StateField::create` can read static config.
        let mut current_facets = Arc::new(config.evaluate_facets(&HashMap::new(), true));

        // 2. Initialize StateFields in topological order, refreshing dynamic facets
        // whenever a field that provides dynamic facet inputs finishes initializing.
        let mut field_map: HashMap<FieldId, Arc<dyn Any + Send + Sync>> =
            HashMap::with_capacity(config.fields.len());

        let mut has_pending_dynamic = !config.dynamic_provider_fields.is_empty();
        for field_desc in &config.fields {
            let partial_state = Self {
                doc: doc.clone(),
                selection: selection.clone(),
                fields: Arc::new(field_map.clone()),
                facets: Arc::clone(&current_facets),
                config: Arc::clone(&config),
            };
            let value = (field_desc.create_fn)(&partial_state);
            field_map.insert(field_desc.field_id, value);
            if config
                .dynamic_provider_fields
                .contains(&field_desc.field_id)
            {
                current_facets =
                    Arc::new(config.evaluate_dynamic_facets(&current_facets, &field_map));
                has_pending_dynamic = false;
            }
        }

        // 3. Ensure final facets reflect all initialized fields (only if no dynamic field updated them).
        let final_facets = if !has_pending_dynamic {
            current_facets
        } else {
            Arc::new(config.evaluate_dynamic_facets(&current_facets, &field_map))
        };

        Self {
            doc,
            selection,
            fields: Arc::new(field_map),
            facets: final_facets,
            config,
        }
    }

    /// Returns the immutable document [`Text`].
    #[inline]
    pub fn doc(&self) -> &Text {
        &self.doc
    }

    /// Returns the current [`EditorSelection`].
    #[inline]
    pub fn selection(&self) -> &EditorSelection {
        &self.selection
    }

    /// Returns a reference to the value of registered [`StateField`] `F`.
    ///
    /// Panics if `F` is not present in this state's extensions. Use [`Self::try_field`]
    /// if the field is optional.
    pub fn field<F: StateField>(&self) -> &F::Value {
        self.try_field::<F>().unwrap_or_else(|| {
            panic!(
                "StateField `{}` is not registered in this EditorState",
                std::any::type_name::<F>()
            )
        })
    }

    /// Returns the value of [`StateField`] `F`, or `None` if not registered.
    pub fn try_field<F: StateField>(&self) -> Option<&F::Value> {
        self.fields
            .get(&FieldId::Typed(TypeId::of::<F>()))
            .and_then(|v| v.downcast_ref::<F::Value>())
    }

    /// Returns a reference to the value of the multi-instance [`StateFieldKey`] `key`.
    ///
    /// Panics if `key` is not registered in this state's extensions. Use
    /// [`Self::try_field_by_key`] if the field is optional.
    pub fn field_by_key<T: Clone + Send + Sync + 'static>(&self, key: StateFieldKey<T>) -> &T {
        self.try_field_by_key(key).unwrap_or_else(|| {
            panic!(
                "StateFieldKey<{}>(id={}) is not registered in this EditorState",
                std::any::type_name::<T>(),
                key.id()
            )
        })
    }

    /// Returns the value of [`StateFieldKey`] `key`, or `None` if not registered.
    pub fn try_field_by_key<T: Clone + Send + Sync + 'static>(
        &self,
        key: StateFieldKey<T>,
    ) -> Option<&T> {
        self.fields
            .get(&key.field_id())
            .and_then(|v| v.downcast_ref::<T>())
    }

    /// Returns the combined output of [`Facet`] `F`.
    ///
    /// If no active extension contributed to `F`, returns `Arc::new(F::combine(&[]))`.
    pub fn facet<F: Facet>(&self) -> Arc<F::Output> {
        if let Some(raw) = self.facets.get(&TypeId::of::<F>()) {
            // Re-wrap by cloning the `Arc` after downcasting via `Arc::downcast`.
            let cloned: Arc<dyn Any + Send + Sync> = Arc::clone(raw);
            cloned
                .downcast::<F::Output>()
                .expect("facet output TypeId mismatch")
        } else {
            Arc::new(F::combine(&[]))
        }
    }

    /// Returns a borrowed reference to a cached [`Facet`] output if at least one
    /// extension contributed to `F`.
    pub fn try_facet<F: Facet>(&self) -> Option<&F::Output> {
        self.facets
            .get(&TypeId::of::<F>())
            .and_then(|v| v.downcast_ref::<F::Output>())
    }

    /// Returns the currently active extension inside `compartment`, if present in this state.
    pub fn compartment_extension(&self, compartment: Compartment) -> Option<&Extension> {
        self.config.compartments.get(&compartment.id())
    }

    /// Iterates over opaque view extension payloads of type `T` in precedence order.
    ///
    /// Used by `damirror-view` to extract `ViewPlugin` factories and GPUI-specific extensions.
    pub fn view_data<T: 'static>(&self) -> impl Iterator<Item = &T> {
        self.config
            .view_data
            .iter()
            .filter_map(|any| any.downcast_ref::<T>())
    }

    /// Evaluates a [`TransactionSpec`] against this state, returning the resulting
    /// [`Transaction`] (which contains the new [`EditorState`]).
    pub fn update(&self, spec: TransactionSpec) -> Result<Transaction, ChangeError> {
        self.apply_spec(spec, true)
    }

    fn apply_spec(
        &self,
        spec: TransactionSpec,
        allow_filters: bool,
    ) -> Result<Transaction, ChangeError> {
        let filtering = allow_filters && spec.filter;
        let mut tr = self.build_draft(spec)?;

        // 1. Run TransactionFilter facets sequentially, chaining `Replace` results
        // into all remaining filters (never re-running earlier filters).
        if filtering {
            if let Some(filters) = self.try_facet::<TransactionFilter>() {
                for filter in filters.iter() {
                    match filter(&tr) {
                        FilterResult::Allow => {}
                        FilterResult::Reject => {
                            return Ok(self.noop_transaction());
                        }
                        FilterResult::Replace(replacement) => {
                            let continue_filtering = replacement.filter;
                            tr = self.build_draft(replacement)?;
                            if !continue_filtering {
                                break;
                            }
                        }
                    }
                }
            }

            if tr.doc_changed() && self.try_facet::<ReadOnly>().is_some_and(|ro| *ro) {
                return Ok(self.noop_transaction());
            }
        }

        // 2. Run TransactionExtender facets sequentially so later extenders see
        // the updated document, selection, and effects from earlier extenders.
        if let Some(extenders) = self.try_facet::<TransactionExtender>() {
            for extender in extenders.iter() {
                if let Some(extra) = extender(&tr) {
                    self.merge_extension_spec(&mut tr, extra)?;
                }
            }
        }

        // Enforce ReadOnly after extenders as well so no extender can mutate a
        // read-only document on a filtered transaction.
        if filtering && tr.doc_changed() && self.try_facet::<ReadOnly>().is_some_and(|ro| *ro) {
            return Ok(self.noop_transaction());
        }

        // 3. Check for root or compartment reconfiguration effects (zero clone on normal edits).
        let mut next_config = Arc::clone(&self.config);
        let has_reconf_effect = !tr.effects.is_empty()
            && tr
                .effects
                .iter()
                .any(|eff| eff.is::<ReconfigureAll>() || eff.is::<CompartmentReconfigure>());
        let mut reconfigured = false;

        if has_reconf_effect {
            let mut new_root = self.config.root.clone();
            let mut new_overrides = self.config.overrides.clone();

            for eff in tr.effects.iter() {
                if let Some(reconf_all) = eff.downcast_ref::<ReconfigureAll>() {
                    new_root = reconf_all.extension.clone();
                    new_overrides.clear();
                    reconfigured = true;
                } else if let Some(comp) = eff.downcast_ref::<CompartmentReconfigure>() {
                    new_overrides.insert(comp.id, comp.extension.clone());
                    reconfigured = true;
                }
            }

            if reconfigured {
                next_config = Arc::new(Configuration::resolve(new_root, new_overrides));
                tr.reconfigured = true;
                tr.next_config = Arc::clone(&next_config);
            }
        }

        // 4. Update StateFields in topological order.
        let mut bootstrap_facets: Option<Arc<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>> = None;
        let mut any_dynamic_field_changed = false;
        tr.partial_fields.reserve(next_config.fields.len());

        for field_desc in &next_config.fields {
            let next_val = if let Some(prev_val) = self.fields.get(&field_desc.field_id) {
                let updated = (field_desc.update_fn)(prev_val, &tr);
                if !Arc::ptr_eq(prev_val, &updated)
                    && next_config
                        .dynamic_provider_fields
                        .contains(&field_desc.field_id)
                {
                    any_dynamic_field_changed = true;
                }
                updated
            } else {
                // Brand-new field introduced by reconfiguration: expose surviving fields
                // as fallback so `create()` sees existing state & dynamic facets cleanly.
                let base_facets = bootstrap_facets.get_or_insert_with(|| {
                    Arc::new(next_config.evaluate_facets_with_fallback(
                        &tr.partial_fields,
                        Some(&self.fields),
                        false,
                    ))
                });
                let mut boot_fields = tr.partial_fields.clone();
                for (&fid, val) in self.fields.iter() {
                    if next_config.fields.iter().any(|f| f.field_id == fid) {
                        boot_fields.entry(fid).or_insert_with(|| Arc::clone(val));
                    }
                }
                let bootstrap = Self {
                    doc: tr.new_doc.clone(),
                    selection: tr.new_selection.clone(),
                    fields: Arc::new(boot_fields),
                    facets: Arc::clone(base_facets),
                    config: Arc::clone(&next_config),
                };
                if next_config
                    .dynamic_provider_fields
                    .contains(&field_desc.field_id)
                {
                    any_dynamic_field_changed = true;
                }
                (field_desc.create_fn)(&bootstrap)
            };
            tr.partial_fields.insert(field_desc.field_id, next_val);
            if bootstrap_facets.is_some()
                && next_config
                    .dynamic_provider_fields
                    .contains(&field_desc.field_id)
            {
                bootstrap_facets = None;
            }
        }

        // 5. Recompute facets & finalize resulting EditorState.
        let next_facets = if reconfigured {
            Arc::new(next_config.evaluate_facets(&tr.partial_fields, false))
        } else if !any_dynamic_field_changed || next_config.dynamic_provider_fields.is_empty() {
            Arc::clone(&self.facets)
        } else {
            Arc::new(next_config.evaluate_dynamic_facets(&self.facets, &tr.partial_fields))
        };
        let next_fields = Arc::new(std::mem::take(&mut tr.partial_fields));

        let new_state = Self {
            doc: tr.new_doc.clone(),
            selection: tr.new_selection.clone(),
            fields: next_fields,
            facets: next_facets,
            config: next_config,
        };

        tr.new_state = Some(new_state);
        Ok(tr)
    }

    fn build_draft(&self, spec: TransactionSpec) -> Result<Transaction, ChangeError> {
        let changes = match (spec.change_set, spec.changes.is_empty()) {
            (Some(cs), true) => {
                if cs.len_before() != self.doc.len_bytes() {
                    return Err(ChangeError::LengthMismatch {
                        expected: self.doc.len_bytes(),
                        actual: cs.len_before(),
                    });
                }
                cs
            }
            (Some(cs), false) => {
                let extra = ChangeSet::from_specs(cs.len_after(), spec.changes)?;
                cs.compose(&extra)?
            }
            (None, true) => ChangeSet::empty(self.doc.len_bytes()),
            (None, false) => ChangeSet::from_specs(self.doc.len_bytes(), spec.changes)?,
        };

        let new_doc = changes.apply(&self.doc)?;
        let new_selection = match spec.selection {
            Some(sel) => clamp_selection_to_doc(sel, &new_doc),
            None => clamp_selection_to_doc(self.selection.map(&changes.desc()), &new_doc),
        };

        let annotations = build_annotation_map(spec.annotations);

        Ok(Transaction {
            start_state: self.clone(),
            changes,
            new_doc,
            new_selection,
            effects: spec.effects.into(),
            annotations: Arc::new(annotations),
            reconfigured: false,
            scroll_into_view: spec.scroll_into_view,
            partial_fields: HashMap::new(),
            next_config: Arc::clone(&self.config),
            new_state: None,
        })
    }

    fn merge_extension_spec(
        &self,
        tr: &mut Transaction,
        extra: TransactionSpec,
    ) -> Result<(), ChangeError> {
        let extra_cs = match (extra.change_set, extra.changes.is_empty()) {
            (Some(cs), true) => Some(cs),
            (Some(cs), false) => {
                let more = ChangeSet::from_specs(cs.len_after(), extra.changes)?;
                Some(cs.compose(&more)?)
            }
            (None, true) => None,
            (None, false) => Some(ChangeSet::from_specs(
                tr.new_doc.len_bytes(),
                extra.changes,
            )?),
        };

        if let Some(ecs) = extra_cs {
            if ecs.len_before() != tr.new_doc.len_bytes() {
                return Err(ChangeError::LengthMismatch {
                    expected: tr.new_doc.len_bytes(),
                    actual: ecs.len_before(),
                });
            }
            if !ecs.is_empty() {
                tr.new_doc = ecs.apply(&tr.new_doc)?;
                let desc = ecs.desc();
                tr.changes = tr.changes.compose(&ecs)?;
                tr.new_selection = match extra.selection {
                    Some(sel) => clamp_selection_to_doc(sel, &tr.new_doc),
                    None => clamp_selection_to_doc(tr.new_selection.map(&desc), &tr.new_doc),
                };
            } else if let Some(sel) = extra.selection {
                tr.new_selection = clamp_selection_to_doc(sel, &tr.new_doc);
            }
        } else if let Some(sel) = extra.selection {
            tr.new_selection = clamp_selection_to_doc(sel, &tr.new_doc);
        }

        if !extra.effects.is_empty() {
            let mut combined: Vec<StateEffect> = tr.effects.iter().cloned().collect();
            combined.extend(extra.effects);
            tr.effects = combined.into();
        }

        if !extra.annotations.is_empty() {
            let mut combined = (*tr.annotations).clone();
            for ann in extra.annotations {
                combined.insert(ann.type_id, ann.value);
            }
            tr.annotations = Arc::new(combined);
        }

        tr.scroll_into_view |= extra.scroll_into_view;
        Ok(())
    }

    fn noop_transaction(&self) -> Transaction {
        Transaction {
            start_state: self.clone(),
            changes: ChangeSet::empty(self.doc.len_bytes()),
            new_doc: self.doc.clone(),
            new_selection: self.selection.clone(),
            effects: Arc::from([]),
            annotations: Arc::new(HashMap::new()),
            reconfigured: false,
            scroll_into_view: false,
            partial_fields: HashMap::new(),
            next_config: Arc::clone(&self.config),
            new_state: Some(self.clone()),
        }
    }
}

fn build_annotation_map(
    annotations: Vec<Annotation>,
) -> HashMap<TypeId, Arc<dyn Any + Send + Sync>> {
    let mut map = HashMap::with_capacity(annotations.len());
    for ann in annotations {
        map.insert(ann.type_id, ann.value);
    }
    map
}
