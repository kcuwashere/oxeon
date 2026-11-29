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

pub use oxeon_codegen::FunctionInfo;

pub struct Compiled {
    pub wasm: Vec<u8>,
    /// Warnings, and notes about functions that aren't compiled yet.
    pub warnings: Vec<Diagnostic>,
    /// The functions the module exports.
    pub functions: Vec<FunctionInfo>,
}

/// Compiles one source file to a WebAssembly module.
///
/// Lexes, parses, resolves names, type-checks and generates code. Functions
/// that code generation doesn't support yet are left out, with a note.
pub fn compile(source: &str) -> Result<Compiled, Vec<Diagnostic>> {
    let parsed = oxeon_syntax::parse(source);
    let diagnostics = parsed.diagnostics;
    // Resolve names only once the file parses; errors in a half-parsed file
    // would mostly be follow-on noise.
    if !diagnostics.is_empty() {
        return Err(diagnostics
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .collect());
    }
    let resolution = oxeon_types::resolve(&parsed.file, source);
    let types = oxeon_types::check(&parsed.file, &resolution);
    let mut diagnostics = resolution.diagnostics.clone();
    diagnostics.extend(types.diagnostics.iter().cloned());
    let (errors, mut warnings): (Vec<_>, Vec<_>) = diagnostics
        .into_iter()
        .partition(|d| d.severity == Severity::Error);
    if !errors.is_empty() {
        return Err(errors);
    }
    let output = oxeon_codegen::generate(&parsed.file, &resolution, &types);
    warnings.extend(output.notes);
    warnings.sort_by_key(|d| d.span.start);
    Ok(Compiled {
        wasm: output.wasm,
        warnings,
        functions: output.functions,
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

    #[test]
    fn compiles_supported_functions() {
        let compiled =
            super::compile("fn square(x: i32) -> i32 { x * x }\nfn later(_v: Vec<u8>) {}").unwrap();
        let names: Vec<&str> = compiled.functions.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["square"]);
        assert_eq!(compiled.functions[0].params, ["i32"]);
        assert_eq!(
            compiled.warnings.len(),
            1,
            "a note explains why `later` is skipped"
        );
    }
}
