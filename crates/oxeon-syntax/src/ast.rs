//! Abstract syntax tree.
//!
//! The AST mirrors the Rust subset described in `docs/DESIGN.md`. Nodes are
//! added as the parser grows; only the top level is defined so far.

use oxeon_diagnostics::Span;

/// A parsed `.ox` file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SourceFile {
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub kind: ItemKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ItemKind {
    // Fn, Struct, Enum, Trait, Impl, Use, Mod, Const, Static, TypeAlias ...
}
