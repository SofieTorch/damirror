//! Typed [`StateEffect`]s, [`Annotation`]s, [`TransactionSpec`], and [`Transaction`].

use std::any::{Any, TypeId};
use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use crate::change::{ChangeSet, ChangeSpec};
use crate::extension::Configuration;
use crate::facet::Facet;
use crate::field::{FieldId, StateField, StateFieldKey};
use crate::selection::EditorSelection;
use crate::state::EditorState;
use crate::text::Text;

/// A strongly-typed effect message attached to a [`Transaction`].
///
/// Any `'static + Send + Sync` Rust struct can be wrapped in a `StateEffect`.
#[derive(Clone)]
pub struct StateEffect {
    type_id: TypeId,
    value: Arc<dyn Any + Send + Sync>,
}

impl StateEffect {
    /// Wraps `value` as a typed state effect.
    ///
    /// If `value` is already a `StateEffect` (for example from `compartment.reconfigure(...)`),
    /// it is returned directly rather than being double-wrapped.
    pub fn new<T: Send + Sync + 'static>(value: T) -> Self {
        if let Some(existing) = (&value as &dyn Any).downcast_ref::<StateEffect>() {
            return existing.clone();
        }
        Self {
            type_id: TypeId::of::<T>(),
            value: Arc::new(value),
        }
    }

    /// Returns `true` if this effect contains a value of type `T`.
    #[inline]
    pub fn is<T: 'static>(&self) -> bool {
        self.type_id == TypeId::of::<T>()
    }

    /// Downcasts the effect payload to `&T` if the type matches.
    #[inline]
    pub fn downcast_ref<T: 'static>(&self) -> Option<&T> {
        self.value.downcast_ref::<T>()
    }
}

/// A strongly-typed metadata annotation attached to a [`Transaction`].
#[derive(Clone)]
pub struct Annotation {
    pub(crate) type_id: TypeId,
    pub(crate) value: Arc<dyn Any + Send + Sync>,
}

impl Annotation {
    /// Wraps `value` as a typed transaction annotation.
    ///
    /// If `value` is already an `Annotation`, it is returned directly.
    pub fn new<T: Send + Sync + 'static>(value: T) -> Self {
        if let Some(existing) = (&value as &dyn Any).downcast_ref::<Annotation>() {
            return existing.clone();
        }
        Self {
            type_id: TypeId::of::<T>(),
            value: Arc::new(value),
        }
    }
}

/// Standard annotation tagging the user action that initiated a transaction
/// (e.g., `"input.type"`, `"delete.backward"`, `"undo"`, `"redo"`, `"select.pointer"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserEvent(pub Cow<'static, str>);

impl UserEvent {
    pub const fn new_static(event: &'static str) -> Self {
        Self(Cow::Borrowed(event))
    }

    pub const fn input_type() -> Self {
        Self::new_static("input.type")
    }

    pub const fn input_paste() -> Self {
        Self::new_static("input.paste")
    }

    pub const fn delete_backward() -> Self {
        Self::new_static("delete.backward")
    }

    pub const fn delete_forward() -> Self {
        Self::new_static("delete.forward")
    }

    pub const fn undo() -> Self {
        Self::new_static("undo")
    }

    pub const fn redo() -> Self {
        Self::new_static("redo")
    }

    pub const fn select() -> Self {
        Self::new_static("select")
    }
}

/// Standard annotation controlling whether a transaction should be recorded
/// by undo/redo history plugins (defaults to `true` when absent).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AddToHistory(pub bool);

/// Declarative description of a transaction to apply to an [`EditorState`].
#[derive(Clone)]
pub struct TransactionSpec {
    pub changes: Vec<ChangeSpec>,
    pub change_set: Option<ChangeSet>,
    pub selection: Option<EditorSelection>,
    pub effects: Vec<StateEffect>,
    pub annotations: Vec<Annotation>,
    /// Whether `TransactionFilter` facets should run on this transaction (default `true`).
    pub filter: bool,
    /// Hint to `EditorView` to scroll the main selection head into view after dispatch.
    pub scroll_into_view: bool,
}

impl Default for TransactionSpec {
    fn default() -> Self {
        Self::new()
    }
}

impl TransactionSpec {
    /// Creates an empty transaction specification with `filter = true`.
    pub fn new() -> Self {
        Self {
            changes: Vec::new(),
            change_set: None,
            selection: None,
            effects: Vec::new(),
            annotations: Vec::new(),
            filter: true,
            scroll_into_view: false,
        }
    }

    /// Appends a [`ChangeSpec`].
    pub fn change(mut self, spec: ChangeSpec) -> Self {
        self.changes.push(spec);
        self
    }

    /// Appends multiple [`ChangeSpec`]s.
    pub fn changes(mut self, specs: impl IntoIterator<Item = ChangeSpec>) -> Self {
        self.changes.extend(specs);
        self
    }

    /// Sets a pre-built [`ChangeSet`] (e.g., from history undo/redo).
    pub fn change_set(mut self, cs: ChangeSet) -> Self {
        self.change_set = Some(cs);
        self
    }

    /// Replaces `range` with `insert`.
    pub fn replace(self, range: Range<usize>, insert: impl Into<Arc<str>>) -> Self {
        self.change(ChangeSpec::replace(range, insert))
    }

    /// Inserts `insert` at `pos`.
    pub fn insert(self, pos: usize, insert: impl Into<Arc<str>>) -> Self {
        self.change(ChangeSpec::insert(pos, insert))
    }

    /// Deletes `range`.
    pub fn delete(self, range: Range<usize>) -> Self {
        self.change(ChangeSpec::delete(range))
    }

    /// Explicitly sets the resulting selection.
    pub fn selection(mut self, selection: EditorSelection) -> Self {
        self.selection = Some(selection);
        self
    }

    /// Explicitly sets the resulting selection to a single collapsed cursor at `pos`.
    pub fn cursor(mut self, pos: usize) -> Self {
        self.selection = Some(EditorSelection::cursor(pos));
        self
    }

    /// Attaches a strongly-typed effect payload.
    pub fn effect<T: Send + Sync + 'static>(mut self, value: T) -> Self {
        self.effects.push(StateEffect::new(value));
        self
    }

    /// Attaches an already-constructed [`StateEffect`] (such as `compartment.reconfigure(...)`).
    pub fn raw_effect(mut self, effect: StateEffect) -> Self {
        self.effects.push(effect);
        self
    }

    /// Appends multiple [`StateEffect`]s.
    pub fn effects(mut self, effects: impl IntoIterator<Item = StateEffect>) -> Self {
        self.effects.extend(effects);
        self
    }

    /// Attaches a strongly-typed annotation.
    pub fn annotation<T: Send + Sync + 'static>(mut self, value: T) -> Self {
        self.annotations.push(Annotation::new(value));
        self
    }

    /// Attaches a [`UserEvent`] annotation.
    pub fn user_event(self, event: UserEvent) -> Self {
        self.annotation(event)
    }

    /// Attaches an [`AddToHistory`] annotation.
    pub fn add_to_history(self, add: bool) -> Self {
        self.annotation(AddToHistory(add))
    }

    /// Controls whether `TransactionFilter`s run on this transaction.
    pub fn filter(mut self, filter: bool) -> Self {
        self.filter = filter;
        self
    }

    /// Requests the view to scroll the cursor into view after applying this transaction.
    pub fn scroll_into_view(mut self, scroll: bool) -> Self {
        self.scroll_into_view = scroll;
        self
    }
}

/// An evaluated state transition produced by [`EditorState::update`].
#[derive(Clone)]
pub struct Transaction {
    pub(crate) start_state: EditorState,
    pub(crate) changes: ChangeSet,
    pub(crate) new_doc: Text,
    pub(crate) new_selection: EditorSelection,
    pub(crate) effects: Arc<[StateEffect]>,
    pub(crate) annotations: Arc<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
    pub(crate) reconfigured: bool,
    pub(crate) scroll_into_view: bool,
    pub(crate) partial_fields: HashMap<FieldId, Arc<dyn Any + Send + Sync>>,
    pub(crate) next_config: Arc<Configuration>,
    pub(crate) new_state: Option<EditorState>,
}

impl Transaction {
    /// State before this transaction was applied.
    #[inline]
    pub fn start_state(&self) -> &EditorState {
        &self.start_state
    }

    /// Resulting [`EditorState`] after this transaction completed.
    ///
    /// Panics if called from inside [`StateField::update`] before all fields have finished;
    /// inside `StateField::update`, use `new_doc()`, `new_selection()`, and `new_field::<Dep>()`.
    #[inline]
    pub fn state(&self) -> &EditorState {
        self.new_state
            .as_ref()
            .expect("Transaction::state() is only available after EditorState::update completes")
    }

    /// Consumes the transaction and returns the resulting [`EditorState`].
    #[inline]
    pub fn into_state(self) -> EditorState {
        self.new_state.expect(
            "Transaction::into_state() is only available after EditorState::update completes",
        )
    }

    /// Document changes performed by this transaction.
    #[inline]
    pub fn changes(&self) -> &ChangeSet {
        &self.changes
    }

    /// Returns `true` if the document text changed.
    #[inline]
    pub fn doc_changed(&self) -> bool {
        !self.changes.is_empty()
    }

    /// Returns `true` if the selection differs from `start_state`.
    #[inline]
    pub fn selection_changed(&self) -> bool {
        self.new_selection != *self.start_state.selection()
    }

    /// Document text after applying `changes`.
    #[inline]
    pub fn new_doc(&self) -> &Text {
        &self.new_doc
    }

    /// Selection after applying this transaction.
    #[inline]
    pub fn new_selection(&self) -> &EditorSelection {
        &self.new_selection
    }

    /// All [`StateEffect`]s attached to this transaction.
    #[inline]
    pub fn effects(&self) -> &[StateEffect] {
        &self.effects
    }

    /// Iterates over all attached effects of concrete type `T`.
    pub fn effects_of<T: 'static>(&self) -> impl Iterator<Item = &T> {
        self.effects.iter().filter_map(|e| e.downcast_ref::<T>())
    }

    /// Returns the annotation of type `T`, if present.
    pub fn annotation<T: 'static>(&self) -> Option<&T> {
        self.annotations
            .get(&TypeId::of::<T>())
            .and_then(|v| v.downcast_ref::<T>())
    }

    /// Matches CodeMirror 6's `tr.isUserEvent("input")` prefix check:
    /// returns `true` if `UserEvent` equals `prefix` or starts with `"{prefix}."`.
    pub fn is_user_event(&self, prefix: &str) -> bool {
        let Some(UserEvent(ev)) = self.annotation::<UserEvent>() else {
            return false;
        };
        ev == prefix || (ev.starts_with(prefix) && ev.as_bytes().get(prefix.len()) == Some(&b'.'))
    }

    /// Returns `true` if a compartment or root reconfiguration occurred.
    #[inline]
    pub fn reconfigured(&self) -> bool {
        self.reconfigured
    }

    /// Returns `true` if the view should scroll the cursor into view.
    #[inline]
    pub fn scroll_into_view(&self) -> bool {
        self.scroll_into_view
    }

    /// Reads the combined output of [`Facet`] `F` for this transaction.
    ///
    /// Unlike `tr.start_state().facet::<F>()`, this reflects both reconfigured
    /// [`Compartment`](crate::Compartment) static inputs and dynamic [`StateField`]
    /// facet providers whose dependency fields have already been updated in this
    /// transaction.
    pub fn facet<F: Facet>(&self) -> Arc<F::Output> {
        if let Some(state) = &self.new_state {
            return state.facet::<F>();
        }
        let has_dynamic = self
            .next_config
            .facets
            .get(&TypeId::of::<F>())
            .is_some_and(|p| p.has_dynamic);
        if !self.reconfigured && !has_dynamic {
            return self.start_state.facet::<F>();
        }
        self.next_config
            .evaluate_single_facet::<F>(&self.partial_fields, Some(&self.start_state.fields))
    }

    /// Reads the newly updated value of [`StateField`] `F`.
    ///
    /// Works both inside [`StateField::update`] (for fields declared via `depends_on::<F>()`)
    /// and after [`EditorState::update`] finishes.
    pub fn new_field<F: StateField>(&self) -> Option<&F::Value> {
        if let Some(state) = &self.new_state {
            return state.try_field::<F>();
        }
        self.partial_fields
            .get(&FieldId::Typed(TypeId::of::<F>()))
            .and_then(|v| v.downcast_ref::<F::Value>())
    }

    /// Reads the newly updated value of a multi-instance [`StateFieldKey`].
    ///
    /// Works both inside field `update` callbacks (when declared via `depends_on_key`)
    /// and after [`EditorState::update`] finishes.
    pub fn new_field_by_key<T: Clone + Send + Sync + 'static>(
        &self,
        key: StateFieldKey<T>,
    ) -> Option<&T> {
        if let Some(state) = &self.new_state {
            return state.try_field_by_key(key);
        }
        self.partial_fields
            .get(&key.field_id())
            .and_then(|v| v.downcast_ref::<T>())
    }
}
