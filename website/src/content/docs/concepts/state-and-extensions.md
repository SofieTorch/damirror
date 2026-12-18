---
title: State, Facets & Compartments
description: Learn the core building blocks of damirror-state — immutable snapshots, transactions, plugin state, composable configuration, and live reconfiguration.
---

`damirror-state` has **zero UI or GPUI dependencies**. Your document, cursors, undo history, syntax trees, and custom plugin data all live in pure Rust, which makes writing and unit-testing editor behavior fast and predictable.

## Immutable Snapshots & Transactions

Rather than mutating strings and cursors in place, `damirror` treats every editor state as an immutable snapshot (`EditorState`). To change anything — insert text, move a cursor, toggle a fold, or swap a theme — you describe the change in a `TransactionSpec` and apply it.

Applying a transaction produces a brand-new `EditorState` while leaving the previous one untouched. Because text is stored in a rope (`ropey`), cloning snapshots is cheap and edits only touch the modified region.

Every document edit is normalized into a `ChangeSet` over UTF-8 byte offsets. Representing edits as values makes three operations straightforward:
- **Invert an edit** against the previous document for Undo/Redo.
- **Compose consecutive edits** so contiguous typing groups into a single undo step.
- **Map positions across edits** so cursors, folded ranges, and async diagnostics stay aligned as the document changes.

## Talking to Plugins With `StateEffect`

Sometimes a transaction doesn't change text at all — maybe the user clicked "Flip Card" on a flashcard or pressed a shortcut to open the diagnostics panel.

You can attach **any** `'static + Send + Sync` Rust struct directly to a transaction as a typed effect — no central enum or macro registration needed:

```rust
use damirror::TransactionSpec;

pub struct ToggleFlashcardFlip(pub u64);

let spec = TransactionSpec::new().effect(ToggleFlashcardFlip(42));
```

Any plugin listening for that type picks it right off the transaction:

```rust
for ToggleFlashcardFlip(id) in tr.effects_of::<ToggleFlashcardFlip>() {
    // Flip card `id`
}
```

## Storing Plugin Data With `StateField`

When a plugin needs its own persistent state synchronized with the document (like a word count, undo stack, or list of folded blocks), define a `StateField`:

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

// Register it as an extension:
let ext = StateFieldExt::new(WordCountField);

// Read it anywhere in O(1):
let words: &usize = state.field::<WordCountField>();
```

If a plugin needs **multiple independent instances** of the same value type in one editor (for example, two reusable marker fields that both store `usize` or `Vec<Range<usize>>`), use a runtime-keyed `StateFieldKey<T>` instead:

```rust
use damirror::StateFieldKey;

let edits_a = StateFieldKey::<usize>::new();
let edits_b = StateFieldKey::<usize>::new();

let ext_a = edits_a.define(|_| 0, |n, tr| if tr.doc_changed() { n + 1 } else { n });
let ext_b = edits_b.define(|_| 100, |n, tr| if tr.selection_changed() { n + 1 } else { n });

// Read each independently:
// state.field_by_key(edits_a) and state.field_by_key(edits_b)
```

## Composing Settings With `Facet` & `Precedence`

In a plugin-heavy editor, different plugins often contribute to the same thing — multiple keymaps, multiple gutters, multiple decoration sources, or competing theme overrides.

Instead of fighting over one mutable config struct, plugins contribute values to a **Facet**. `damirror` gathers every active contribution in priority order (`Highest`, `High`, `Default`, `Low`, `Lowest`) and combines them into a single result:

- **Static values:** `tab_size(2)` or `theme_override(...).with_precedence(Precedence::High)`
- **Dynamic values derived from a `StateField`:**
  ```rust
  StateFieldExt::new(MyHighlightField)
      .provide::<DecorationsFacet>(|decs| decs.clone())
  ```
  Whenever `MyHighlightField` changes, the facet automatically recomputes.

## Swapping Features Live With `Compartment`

Need to toggle Dark/Light mode, switch syntax from Rust to Typst, or turn Read-Only mode on and off while the user is editing?

Wrap any extension in a `Compartment` when you create the editor, and reconfigure that slot later through a normal transaction — cursor position, scroll position, and undo history stay untouched:

```rust
use damirror::{Compartment, EditorTheme, ThemeOverride, TransactionSpec, theme_override};

let palette = Compartment::new();

// Initial setup:
let ext = palette.of(theme_override(ThemeOverride::colors_from(&EditorTheme::dark())));

// Later, when the user clicks "Light":
let swap = palette.reconfigure(theme_override(ThemeOverride::colors_from(&EditorTheme::light())));
view.dispatch(TransactionSpec::new().raw_effect(swap), cx);
```
