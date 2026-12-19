//! Incremental Tree-sitter language support for `damirror`.
//!
//! Built strictly on `damirror-state`, `damirror-view`, and `damirror-language`'s public
//! extension APIs. Keeps core `damirror` pure Rust and `wasm32`-ready while giving native
//! desktop apps incremental Tree-sitter parsing, syntax trees, query-driven highlighting,
//! syntax-aware folding, and syntax-aware indentation.
//!
//! # Using any Tree-sitter grammar
//!
//! ```no_run
//! use damirror_state::EditorState;
//! use damirror_tree_sitter::{TreeSitterConfig, tree_sitter_language};
//!
//! # fn example(lang: tree_sitter::Language, query: &str) {
//! let config = TreeSitterConfig::new(lang, query).unwrap();
//! let _state = EditorState::create("fn main() {}", tree_sitter_language(config));
//! # }
//! ```
//!
//! # Built-in language presets
//!
//! Enable any subset of feature flags (`rust`, `json`, `python`, `markdown`, or
//! `all-languages`) to use ready-made extensions such as `rust()`, `json()`, `python()`,
//! and `markdown()`.
//!
//! # Background / async parsing
//!
//! Use [`TreeSitterSession`] on a worker thread and push its [`damirror_language::ParseOutput`]
//! into an editor configured with [`damirror_language::async_language`] via
//! [`damirror_language::set_syntax_spec`].

pub mod config;
pub mod languages;
pub mod provider;
pub mod session;

pub use config::{CaptureMapper, InlineInjection, TreeSitterConfig, map_capture_name};
pub use provider::{
    TreeSitterFoldService, TreeSitterIndentService, TreeSitterProvider, tree_sitter_language,
};
pub use session::{TreeSitterSession, changeset_to_input_edits};
pub use tree_sitter::{Language, QueryError};

#[cfg(feature = "json")]
pub use languages::{json, json_config};
#[cfg(feature = "markdown")]
pub use languages::{markdown, markdown_config};
#[cfg(feature = "python")]
pub use languages::{python, python_config};
#[cfg(feature = "rust")]
pub use languages::{rust, rust_config};
