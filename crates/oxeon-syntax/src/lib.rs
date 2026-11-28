//! Lexer, parser and AST for Oxeon.
//!
//! Pipeline position: **source text → tokens → AST**.

pub mod ast;
pub mod lexer;
pub mod parser;

pub use lexer::{Token, TokenKind, lex};
