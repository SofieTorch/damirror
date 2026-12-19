---
description: Engineering review checklist for damirror APIs, plugin interactions, performance, and docs.
---

# Engineering Checklist for `damirror`

Apply these checks before finalizing any new feature, plugin, or API change.

## 1. Test Interactions, Not Just Happy Paths
Whenever adding or modifying a `Facet`, `StateField`, `TransactionFilter`, `TransactionExtender`, `ViewPlugin`, or `KeyBinding`, write tests covering how it interacts with the rest of the system:
- **`Compartment::reconfigure`:** Does swapping or removing the extension take effect on that exact transaction (using `tr.facet::<F>()`, never stale `tr.start_state().facet::<F>()`)?
- **`read_only(true)`:** Can a filter returning `Replace` or an extender accidentally mutate a read-only document?
- **Multiple competing plugins:** What happens when two plugins register filters, indent services, completion sources, or fields of the same value type (`StateFieldKey`)?
- **`ViewPlugin` vs. core movement:** Do cursor movement, selection, and deletion handle view-scoped decorations (e.g. `Decoration::Replace`) without trapping the cursor?
- **Post-edit vs. pre-edit state:** Inside a `TransactionExtender`, verify callbacks receive the post-edit document (`tr.new_doc()`) and new line offsets rather than stale pre-edit positions.

## 2. Design for Demanding External Callers
Before settling on a public trait or enum, check it against three real downstream callers that cannot edit `damirror`'s source:
- **Async LSP clients (`rust-analyzer`, `tinymist`):** Can results be pushed asynchronously via a `StateEffect` (like `SetDiagnostics`, `SetSyntax`, `SetCompletions`, `SetHoverTooltip`) and do ranges remap cleanly across edits while requests are in flight?
- **Incremental parsers (`tree-sitter`):** Does the hook expose `(old_doc, new_doc, changes, old_tree)` rather than forcing a full-document reparse on every keystroke?
- **Third-party plugin crates:** Avoid closed enums or single-instance `TypeId` bottlenecks where plugins need custom variants (`HighlightTag::Custom`) or multiple independent instances (`StateFieldKey<T>`).
- **Parser edge cases:** Test delimiter collisions in string parsers (e.g. `"-"`, `"Mod--"`, empty strings, multi-byte UTF-8, EOF).

## 3. Check Complexity on Hot Paths
Any code running per keystroke or per frame (`StateField::update`, `ViewPlugin::decorations`, `prepaint`, tree/token scans):
- Avoid nested linear scans over document length and token/span counts (`O(N * M)`). Use monotonic cursors, binary search, or incremental updates (`O(N)` / `O(log N)`).
- Pair hot-path algorithms with a large-input stress test (e.g. 100k+ characters or thousands of tokens/lines).

## 4. Keep Docs, Packaging & Boundaries Verified
- Published crates (`crates/*`, `plugins/*`) must have zero web/JS dependencies, compile for `wasm32-unknown-unknown`, and keep official plugins strictly on public APIs.
- Keep `README.md` Rust snippets compiling via `cargo test --doc -p damirror`.
- Use `./scripts/release.sh` for version bumps so `Cargo.toml`, lockfiles, and docs stay in sync.
