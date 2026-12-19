//! Built-in feature-gated Tree-sitter language presets (Rust, JSON, Python, Markdown).

#[cfg(any(
    feature = "rust",
    feature = "json",
    feature = "python",
    feature = "markdown"
))]
use damirror_state::Extension;

#[cfg(any(
    feature = "rust",
    feature = "json",
    feature = "python",
    feature = "markdown"
))]
use crate::{TreeSitterConfig, tree_sitter_language};

/// Returns the built-in [`TreeSitterConfig`] for Rust (powered by `tree-sitter-rust`).
#[cfg(feature = "rust")]
pub fn rust_config() -> TreeSitterConfig {
    TreeSitterConfig::new(
        tree_sitter_rust::LANGUAGE.into(),
        tree_sitter_rust::HIGHLIGHTS_QUERY,
    )
    .expect("bundled tree-sitter-rust highlights query is valid")
    .with_fold_node_kinds([
        "function_item",
        "struct_item",
        "enum_item",
        "impl_item",
        "trait_item",
        "mod_item",
        "macro_definition",
        "block",
        "match_block",
        "field_declaration_list",
        "enum_variant_list",
        "declaration_list",
        "use_list",
        "array_expression",
        "arguments",
        "parameters",
        "block_comment",
    ])
    .with_indent_node_kinds([
        "block",
        "match_block",
        "field_declaration_list",
        "enum_variant_list",
        "declaration_list",
        "use_list",
        "arguments",
        "parameters",
        "array_expression",
        "tuple_expression",
        "struct_expression",
        "token_tree",
    ])
}

/// Incremental Tree-sitter Rust extension (highlighting, syntax tree, folding, indentation).
#[cfg(feature = "rust")]
pub fn rust() -> Extension {
    tree_sitter_language(rust_config())
}

/// Returns the built-in [`TreeSitterConfig`] for JSON (powered by `tree-sitter-json`).
#[cfg(feature = "json")]
pub fn json_config() -> TreeSitterConfig {
    TreeSitterConfig::new(
        tree_sitter_json::LANGUAGE.into(),
        tree_sitter_json::HIGHLIGHTS_QUERY,
    )
    .expect("bundled tree-sitter-json highlights query is valid")
    .with_fold_node_kinds(["object", "array"])
    .with_indent_node_kinds(["object", "array"])
}

/// Incremental Tree-sitter JSON extension (highlighting, syntax tree, folding, indentation).
#[cfg(feature = "json")]
pub fn json() -> Extension {
    tree_sitter_language(json_config())
}

/// Returns the built-in [`TreeSitterConfig`] for Python (powered by `tree-sitter-python`).
#[cfg(feature = "python")]
pub fn python_config() -> TreeSitterConfig {
    TreeSitterConfig::new(
        tree_sitter_python::LANGUAGE.into(),
        tree_sitter_python::HIGHLIGHTS_QUERY,
    )
    .expect("bundled tree-sitter-python highlights query is valid")
    .with_fold_node_kinds([
        "function_definition",
        "class_definition",
        "decorated_definition",
        "if_statement",
        "for_statement",
        "while_statement",
        "try_statement",
        "with_statement",
        "match_statement",
        "list",
        "dictionary",
        "tuple",
        "set",
        "argument_list",
        "parameters",
    ])
    .with_indent_node_kinds([
        "block",
        "list",
        "dictionary",
        "tuple",
        "set",
        "argument_list",
        "parameters",
        "parenthesized_expression",
    ])
    .with_indent_triggers([':', '(', '[', '{'])
    .with_dedent_prefixes([")", "]", "}", "elif", "else", "except", "finally"])
}

/// Incremental Tree-sitter Python extension (highlighting, syntax tree, folding, indentation).
#[cfg(feature = "python")]
pub fn python() -> Extension {
    tree_sitter_language(python_config())
}

/// Returns the built-in [`TreeSitterConfig`] for Markdown (powered by `tree-sitter-md`,
/// combining both the block grammar and inline formatting injection).
#[cfg(feature = "markdown")]
pub fn markdown_config() -> TreeSitterConfig {
    TreeSitterConfig::new(
        tree_sitter_md::LANGUAGE.into(),
        tree_sitter_md::HIGHLIGHT_QUERY_BLOCK,
    )
    .expect("bundled tree-sitter-md block highlights query is valid")
    .with_inline_injection(
        "inline",
        tree_sitter_md::INLINE_LANGUAGE.into(),
        tree_sitter_md::HIGHLIGHT_QUERY_INLINE,
    )
    .expect("bundled tree-sitter-md inline highlights query is valid")
    .with_fold_node_kinds([
        "section",
        "fenced_code_block",
        "block_quote",
        "list",
        "html_block",
    ])
}

/// Incremental Tree-sitter Markdown extension (block + inline highlighting, syntax tree, folding).
#[cfg(feature = "markdown")]
pub fn markdown() -> Extension {
    tree_sitter_language(markdown_config())
}
