---
title: State, Facets & Compartments
description: Master damirror-state's immutable transactions, typed StateFields, Precedence-ordered Facets, and live Compartments.
---

`damirror-state` has **zero GPUI dependencies** — you can write and unit-test complex state plugins in pure Rust in milliseconds.

## Immutable Documents & `ChangeSet`

Every edit is represented as a normalized `ChangeSet` over UTF-8 byte offsets:
- `ChangeSet::apply(&self, doc: &Text) -> Result<Text, ChangeError>`
- `ChangeSet::invert(&self, old_doc: &Text) -> ChangeSet` *(powers Undo/Redo)*
- `ChangeSet::compose(&self, next: &ChangeSet) -> Result<ChangeSet, ChangeError>` *(powers typing coalescing)*
- `ChangeDesc::map_pos(&self, pos: usize, assoc: Assoc) -> usize` *(keeps cursors, decorations, and async diagnostics aligned)*

## `StateEffect`: Typed Messages on Transactions

Any `'static + Send + Sync` Rust struct can be attached to a transaction — no global registry or macros required:

```rust
use damirror::{TransactionSpec};

pub struct ToggleFlashcardFlip(pub u64);

let spec = TransactionSpec::new().effect(ToggleFlashcardFlip(42));
```

Inside any `StateField::update` or `ViewPlugin::update`:

```rust
for ToggleFlashcardFlip(id) in tr.effects_of::<ToggleFlashcardFlip>() {
    // handle typed effect
}
```

## `StateField`: Persistent Plugin State

A `StateField` owns a strongly-typed slot inside `EditorState`:

```rust
use damirror::{EditorState, StateField, StateFieldExt, Transaction};

struct WordCountField;

impl StateField for WordCountField {
    type Value = usize;

    fn create(&self, state: &EditorState) -> usize {
        state.doc().to_string().split_whitespace().count()
    }

    fn update(&self, value: usize, tr: &Transaction) -> usize {
        if tr.doc_changed() {
            tr.new_doc().to_string().split_whitespace().count()
        } else {
            value
        }
    }
}

// Register as an Extension:
let ext = StateFieldExt::new(WordCountField);

// Read anywhere with O(1) lookup:
let count: &usize = state.field::<WordCountField>();
```

## `Facet` & `Precedence`

Plugins never fight over a single mutable config struct. Any number of extensions contribute inputs to a `Facet`, ordered by `Precedence` (`Highest`, `High`, `Default`, `Low`, `Lowest`), and the facet reduces all inputs into one derived `Output`:

- **Static contribution:** `facet_of::<TabSize>(2)` or `theme_override(...).with_precedence(Precedence::High)`
- **Dynamic provider from a `StateField`:**
  ```rust
  StateFieldExt::new(MyHighlightField)
      .provide::<DecorationsFacet>(|decs| decs.clone())
  ```
  Whenever `MyHighlightField` updates, `DecorationsFacet` automatically recomputes!

## `Compartment`: Live Runtime Reconfiguration

Wrap any extension in a `Compartment` to swap it at runtime without recreating `EditorView` or losing undo history:

```rust
use damirror::{Compartment, EditorTheme, ThemeOverride, TransactionSpec, theme_override};

let palette = Compartment::new();

// Initial setup:
let ext = palette.of(theme_override(ThemeOverride::colors_from(&EditorTheme::dark())));

// Later at runtime (e.g. Dark -> Light button click):
let eff = palette.reconfigure(theme_override(ThemeOverride::colors_from(&EditorTheme::light())));
view.dispatch(TransactionSpec::new().raw_effect(eff), cx);
```
