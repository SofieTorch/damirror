---
description: Plain, peer-to-peer Rust developer writing style for READMEs, docs, and PRs.
---

# Writing Style for Humans (PRs, READMEs, Docs)

Real developers read our PRs, READMEs, and documentation. Write like one engineer sharing something useful with another — clear, direct, and grounded.

## Core Principles

1. **Tell a clear story, not a symbol dump.**
   - Start with what something does and why it exists before naming types or functions.
   - Avoid cramming multiple backticked identifiers into parenthetical lists. Name a type only when the reader needs it to write or read code.
   - Keep paragraphs short and easy to scan.

2. **No marketing or sales tone.**
   - Avoid hype, pitch language, and cute headings (no "A Quick Taste", "unlocks superpowers", "rock-solid", "IDE-grade", "bridges that gap", or exclamation-heavy selling).
   - Use plain, conventional headings (`Getting Started`, `Examples`, `Architecture`, `Crates`, `Development`).
   - State facts calmly and honestly, including trade-offs and limitations.

3. **Write for Rust developers, not web developers.**
   - Never assume familiarity with CodeMirror 6, DOM APIs, or web editor terminology (`@codemirror/*` counterparts, etc.).
   - Explain ideas directly in Rust and GPUI terms. CodeMirror may be mentioned briefly as architectural inspiration where relevant, never as a prerequisite to understand a sentence.
   - Respect that the reader is still a developer: don't over-simplify or talk down to them, and show real code early.
