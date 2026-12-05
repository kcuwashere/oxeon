//! Lexer, parser and AST for Oxeon.
//!
//! Pipeline position: **source text → tokens → AST**.

pub mod ast;
pub mod desugar;
pub mod fmt;
pub mod format;
pub mod lexer;
pub mod lit;
mod parser;
pub mod visit;

pub use lexer::{Token, TokenKind, lex};
pub use parser::{Expansion, Parse, expand_macros, parse, parse_as_written};
