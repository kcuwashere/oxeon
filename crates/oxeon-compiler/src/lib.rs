//! The Oxeon compiler driver: runs the pipeline from source text to a
//! WebAssembly module and collects diagnostics from every stage.
//!
//! ```text
//! source ─lex→ tokens ─parse→ AST ─check→ typed HIR ─lower→ MIR ─codegen→ .wasm
//! ```
//!
//! Lexing, parsing, name resolution and a first slice of type checking are
//! implemented so far.

pub use oxeon_diagnostics::{Diagnostic, Severity, Span};
pub use oxeon_syntax::{Token, TokenKind};

/// File extension for Oxeon source files.
pub const SOURCE_EXTENSION: &str = "ox";

pub struct Compiled {
    pub wasm: Vec<u8>,
    pub warnings: Vec<Diagnostic>,
}

/// Compiles one source file to a WebAssembly module.
///
/// Today this lexes, parses and resolves names and, if that succeeds,
/// returns an empty placeholder module.
pub fn compile(source: &str) -> Result<Compiled, Vec<Diagnostic>> {
    let parsed = oxeon_syntax::parse(source);
    let mut diagnostics = parsed.diagnostics;
    // Resolve names only once the file parses; errors in a half-parsed file
    // would mostly be follow-on noise.
    if diagnostics.is_empty() {
        let resolution = oxeon_types::resolve(&parsed.file, source);
        diagnostics = resolution.diagnostics.clone();
        diagnostics.extend(oxeon_types::check(&parsed.file, &resolution).diagnostics);
    }
    let (errors, warnings): (Vec<_>, Vec<_>) = diagnostics
        .into_iter()
        .partition(|d| d.severity == Severity::Error);
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(Compiled {
        wasm: oxeon_codegen::emit_empty_module(),
        warnings,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn lex_errors_fail_compilation() {
        assert!(super::compile("fn main() {}").is_ok());
        assert!(super::compile("fn main() { ` }").is_err());
        assert!(super::compile("fn main() { let }").is_err());
        // Name resolution errors fail compilation too.
        assert!(super::compile("enum E { A }\nfn main() { E::B; }").is_err());
        // So do type errors.
        assert!(super::compile("fn main() { let x: bool = 1; }").is_err());
    }
}
