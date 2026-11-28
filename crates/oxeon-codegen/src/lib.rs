//! WebAssembly code generation.
//!
//! Pipeline position: **MIR → `.wasm`**. Wasmtime then compiles the module
//! to native code at load time. See `docs/ROADMAP.md`, milestone M3.

use wasm_encoder::Module;

/// Emits an empty but valid WebAssembly module. Placeholder until MIR
/// lowering exists; it lets the driver and runtime be wired end to end.
pub fn emit_empty_module() -> Vec<u8> {
    Module::new().finish()
}

#[cfg(test)]
mod tests {
    #[test]
    fn empty_module_validates() {
        let bytes = super::emit_empty_module();
        wasmparser::Validator::new()
            .validate_all(&bytes)
            .expect("valid module");
    }
}
