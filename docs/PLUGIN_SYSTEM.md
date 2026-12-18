# Plugin System & Host API Design

`damirror` translates CodeMirror 6’s composable extension model into strongly-typed, idiomatic Rust using `TypeId`-keyed storage and traits—giving third-party crate authors full compile-time type safety without global mutable registries.

---

## 1. Headless Core Primitives (`damirror-state`)

### 1.1 `Text` (Document Rope)
A thin, immutable wrapper around `ropey::Rope`:
- `O(1)` clone via structural sharing (`Arc` inside `ropey`).
- `O(log N)` insert/delete/slice and line lookups (`line_of_byte`, `byte_of_line`, `line_count`).
- Built-in UTF-8 byte ↔ UTF-16 code unit conversion (`byte_to_utf16`, `utf16_to_byte`) for GPUI’s platform IME (`EntityInputHandler`).
- Grapheme cluster stepping helpers (`next_grapheme`, `prev_grapheme`) using `unicode-segmentation`.

### 1.2 `ChangeSet` & `ChangeDesc`
Every document edit is a normalized sequence of retained and replaced spans:
- `ChangeSet::apply(&self, doc: &Text) -> Text`
- `ChangeSet::invert(&self, old_doc: &Text) -> ChangeSet` (powers Undo/Redo)
- `ChangeSet::compose(&self, other: &ChangeSet) -> ChangeSet`
- `ChangeDesc::map_pos(&self, pos: usize, assoc: Assoc) -> usize` (keeps cursors, decorations, diagnostics, and async results aligned across concurrent edits)

### 1.3 `EditorSelection` & `SelectionRange`
Supports both single cursor and multi-cursor from day 1:
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Affinity {
    Upstream,   // End of previous visual row at a soft-wrap boundary
    Downstream, // Start of next visual row at a soft-wrap boundary
}

#[derive(Clone, Copy, Debug)]
pub struct SelectionRange {
    pub anchor: usize,
    pub head: usize,
    pub affinity: Affinity,
    /// Content-local horizontal pixel goal preserved across consecutive vertical
    /// moves (mirrors CodeMirror 6's `SelectionRange.goalColumn`).
    pub goal_x: Option<f32>,
}
```
`EditorSelection` maintains a sorted, non-overlapping list of ranges plus a `main_index` identifying the primary cursor.

### 1.4 `RangeSet<T>`
Stores sorted `(Range<usize>, T)` entries (e.g., decorations, atomic ranges, gutter markers) with:
- Fast viewport slice iteration: `iter_between(from..to)`
- Automatic position mapping across transactions: `map(&ChangeDesc)`
- *Implementation note:* Start with a sorted `Vec` + binary search in Phase 1; upgrade internally to a chunked B-tree later without breaking the public API.

### 1.5 `StateEffect`
Any `'static + Send + Sync` Rust struct can be attached to a `Transaction` as a typed message—no macro or runtime ID registration required:
```rust
pub struct SetDiagnostics(pub Vec<Diagnostic>);

// Attach to transaction:
TransactionSpec::new().effect(SetDiagnostics(items));

// Inspect in StateField::update or ViewPlugin::update:
for SetDiagnostics(items) in tr.effects_of::<SetDiagnostics>() {
    // ...
}
```

### 1.6 `StateField`
Defines a strongly-typed persistent state slot stored inside `EditorState`:
```rust
pub trait StateField: Send + Sync + 'static {
    type Value: Clone + Send + Sync + 'static;

    fn create(&self, state: &EditorState) -> Self::Value;
    fn update(&self, value: Self::Value, tr: &Transaction) -> Self::Value;
}

// Type-safe access from anywhere:
let history: &HistoryState = state.field::<HistoryField>();
```
- Internally stored via `TypeId`-mapped slots (`FieldId -> usize` index assigned at configuration time for `O(1)` Vec lookup during runtime).
- Supports explicit dependency ordering (`depends_on`) so `EditorState::configure` updates fields in topological order.

### 1.7 `Facet` (The Core Composability Primitive)
Plugins never overwrite a shared config struct. Instead, any number of extensions contribute typed inputs to a `Facet`, ordered by **Precedence** (`Highest`, `High`, `Default`, `Low`, `Lowest`), and the facet reduces all inputs into a single derived `Output`:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Precedence {
    Highest = 0,
    High = 1,
    Default = 2,
    Low = 3,
    Lowest = 4,
}

pub trait Facet: Send + Sync + 'static {
    type Input: Send + Sync + 'static;
    type Output: Send + Sync + 'static;

    fn combine(inputs: &[&Self::Input]) -> Self::Output;
}
```

Two ways to feed a `Facet`:
1. **Static contribution:** `FacetExt::of::<TabSize>(4)`
2. **Dynamic provider (from a `StateField`):** A `StateField` registers a provider closure `|field_val: &F::Value| -> TargetFacet::Input`. Whenever that field changes, the facet output recomputes automatically.

#### Core Built-In Facets
- **In `damirror-state`:**
  - `TransactionFilter` — intercept, reject, or modify transactions (e.g., read-only mode, single-line input)
  - `TransactionExtender` — append extra changes/effects to a transaction (e.g., auto-close brackets)
  - `TabSize`, `ReadOnly`
  - `AtomicRanges` — `RangeSet<()>` ranges that cursor movement skips atomically
- **In `damirror-view`:**
  - `DecorationsFacet` — collects `RangeSet<Decoration>` from all state fields and view plugins
  - `KeymapFacet` — ordered keybindings (`KeyBinding::new("Mod-z", |view, window, cx| -> bool)`)
  - `GutterFacet` — pluggable left gutter columns (`Gutter` trait + built-in `line_numbers()`)
  - `ThemeFacet` — merges layered partial `ThemeOverride`s by `Precedence` into `EditorTheme`
  - `LineWrapping` — soft-wrapping toggle (default `true`)
  - `TripleClickBehaviorFacet` — `VisualLine` (default) vs `LogicalLine`
  - `UpdateListenerFacet` — callbacks invoked after every dispatched `ViewUpdate`
  - `PanelFacet` & `TooltipFacet` — top/bottom docked panels (`panel(...)`) & offset-anchored floating GPUI overlays (`tooltip(...)`)
- **In `damirror-commands`:**
  - `default_keymap()` — standard navigation, deletion, clipboard, and visual-line shortcuts (at `Precedence::Low`)
  - `history()` — coalescing Undo/Redo (`HistoryField` + `Mod-z` / `Mod-Shift-z` via `KeymapFacet`)

### 1.8 `Extension` & `Compartment`
An `Extension` is a composable tree (supporting `IntoExtension` for single items, `Vec<Extension>`, tuples, and helper functions):
```rust
pub enum Extension {
    FacetInput(ErasedFacetInput),
    StateField(ErasedStateField),
    Compartment(CompartmentId, Box<Extension>),
    Precedence(Precedence, Box<Extension>),
    Group(Vec<Extension>),
    ViewExtension(Box<dyn Any + Send + Sync>), // consumed by damirror-view
}
```
A **`Compartment`** wraps an extension slot with a unique `CompartmentId` so the host app can swap extensions dynamically at runtime—e.g., changing language grammar, toggling dark/light theme, or enabling/disabling live preview—via a `StateEffect` without recreating `EditorView` or losing undo history:
```rust
let theme_slot = Compartment::new();
let state = EditorState::create(doc, vec![theme_slot.of(dark_theme())]);

// Later at runtime:
view.dispatch(
    TransactionSpec::new().effect(theme_slot.reconfigure(light_theme())),
    cx,
);
```

---

## 2. GPUI View Extensions (`damirror-view`)

### 2.1 `Decoration` & `Widget`
Plugins customize rendering purely through four decoration variants:
```rust
pub enum Decoration {
    /// Inline text style override (color, weight, italic, underline, bg pill, font_size).
    Mark(MarkStyle),

    /// Whole-line / block container styling (base font_size, line_height, padding, bg, left border).
    Line(LineStyle),

    /// Injects an interactive GPUI AnyElement at a point without consuming text.
    /// `block: true` places it as a block row above/below a line; `block: false` places it inline.
    Widget {
        widget: Arc<dyn Widget>,
        side: i32,
        block: bool,
    },

    /// Hides a text range, optionally displaying a Widget in its place.
    /// Used for folding, hiding Markdown/Typst syntax markers, or replacing a block with a UI card.
    Replace {
        widget: Option<Arc<dyn Widget>>,
        inclusive: bool,
        block: bool,
    },
}
```

The `Widget` trait produces a real GPUI `AnyElement` (which may wrap a stateful `Entity<MyWidgetView>` such as an interactive Flashcard):
```rust
pub trait Widget: Send + Sync + 'static {
    /// Equality key so EditorView can preserve/reuse widget state across frames
    /// without tearing down interactive GPUI entities unnecessarily.
    fn eq_key(&self) -> u64;

    /// Estimated height hint (for block widgets before first measurement in HeightMap).
    fn estimated_height(&self) -> Option<Pixels> { None }

    /// Build the GPUI element to lay out and paint.
    fn to_element(
        &self,
        state: &EditorState,
        view: &Entity<EditorView>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement;
}
```

### 2.2 `ViewPlugin`
For stateful, viewport-aware, or async GPUI plugins (visible-range-only live preview, active-line highlight, debounced linting, autocomplete popups):
```rust
pub trait ViewPlugin: 'static {
    fn update(
        &mut self,
        update: &ViewUpdate,
        viewport: Viewport,
        cx: &mut Context<EditorView>,
    ) {}

    fn on_viewport_change(
        &mut self,
        state: &EditorState,
        viewport: Viewport,
        cx: &mut Context<EditorView>,
    ) {}

    /// Optional view-scoped decorations queried during `EditorElement::prepaint`.
    fn decorations(
        &self,
        state: &EditorState,
        viewport: Viewport,
        is_focused: bool,
    ) -> Option<RangeSet<Decoration>> { None }
}
```
Plugins register via `view_plugin(|state, cx| MyPlugin::new(state, cx))` (stored internally via `Extension::view_data` so `damirror-state` stays GPUI-free) and are reconciled dynamically when `Compartment::reconfigure` runs.

---

## 3. Host Application API (GPUI Ergonomics + CodeMirror Semantics)

`EditorView` is a GPUI `Entity<EditorView>` mirroring CodeMirror’s `EditorView`, paired with a thin `Styled` wrapper (`Editor`) for declarative GPUI layouts:

```rust
// 1. Construct once in parent view (like `new EditorView({ state })`):
let state = EditorState::create(
    "= Typst Notes\n...",
    vec![
        history(),
        line_numbers(),
        typst_live_preview(),
        flashcard_plugin(),
    ],
);
let editor: Entity<EditorView> = cx.new(|cx| EditorView::new(state, window, cx));

// 2. Dispatch transactions or read immutable state (CM6 style):
editor.update(cx, |view, cx| {
    view.dispatch(
        TransactionSpec::new()
            .replace(0..0, "// header\n")
            .effect(ToggleFlashcards(true)),
        cx,
    );
});
let text = editor.read(cx).state().doc();

// 3. Subscribe natively via GPUI EventEmitter (optional, alongside UpdateListener facet):
cx.subscribe(&editor, |this, _editor, event: &EditorEvent, cx| {
    if let EditorEvent::Update(update) = event {
        if update.doc_changed() {
            this.schedule_autosave(cx);
        }
    }
});

// 4. Mount inside GPUI Render::render:
// Either `self.editor.clone()` directly (since `EditorView: Render`),
// or via the `Editor` wrapper for GPUI Tailwind-style container styling:
Editor::new(&self.editor)
    .size_full()
    .bg(rgb(0x1e1e2e))
    .p_4()
```
