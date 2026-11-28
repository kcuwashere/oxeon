//! Sandboxed execution of compiled Oxeon modules, built on Wasmtime.
//!
//! This crate knows nothing about Bevy. It owns the sandbox policy:
//! - **Fuel**: each call gets a budget, so a runaway mod traps instead of
//!   freezing the host.
//! - **NaN canonicalization**: on by default, so float results are identical
//!   across machines (groundwork for a deterministic mode).
//! - **No ambient authority**: modules get no imports unless the host links
//!   them explicitly.

use wasmtime::{Config, Engine, Instance, Module, Store};

#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("failed to compile module: {0}")]
    Compile(wasmtime::Error),
    #[error("failed to instantiate module: {0}")]
    Instantiate(wasmtime::Error),
    #[error("module does not export `{0}` with the expected signature")]
    MissingExport(String),
    #[error("module trapped: {0}")]
    Trap(wasmtime::Error),
}

#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    /// Fuel given to a module instance when it is created.
    pub fuel_per_instance: u64,
    pub canonicalize_nans: bool,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            fuel_per_instance: 10_000_000,
            canonicalize_nans: true,
        }
    }
}

/// Shared compilation engine. Cheap to clone; create one per host.
#[derive(Clone)]
pub struct Runtime {
    engine: Engine,
    config: RuntimeConfig,
}

impl Runtime {
    pub fn new(config: RuntimeConfig) -> Result<Self, RuntimeError> {
        let mut wasm_config = Config::new();
        wasm_config
            .consume_fuel(true)
            .cranelift_nan_canonicalization(config.canonicalize_nans);
        let engine = Engine::new(&wasm_config).map_err(RuntimeError::Compile)?;
        Ok(Self { engine, config })
    }

    /// Compiles a WebAssembly binary (or WAT text) to native code.
    pub fn load(&self, wasm: &[u8]) -> Result<LoadedModule, RuntimeError> {
        let module = Module::new(&self.engine, wasm).map_err(RuntimeError::Compile)?;
        Ok(LoadedModule { module })
    }

    /// Creates an isolated instance with its own memory and fuel budget.
    pub fn instantiate(&self, module: &LoadedModule) -> Result<ModInstance, RuntimeError> {
        let mut store = Store::new(&self.engine, ());
        store
            .set_fuel(self.config.fuel_per_instance)
            .map_err(RuntimeError::Instantiate)?;
        let instance =
            Instance::new(&mut store, &module.module, &[]).map_err(RuntimeError::Instantiate)?;
        Ok(ModInstance { store, instance })
    }
}

pub struct LoadedModule {
    module: Module,
}

pub struct ModInstance {
    store: Store<()>,
    instance: Instance,
}

impl ModInstance {
    /// Calls an exported `fn() -> i32`. A stand-in for the real ABI, which
    /// will be defined through the Component Model.
    pub fn call_i32(&mut self, name: &str) -> Result<i32, RuntimeError> {
        let func = self
            .instance
            .get_typed_func::<(), i32>(&mut self.store, name)
            .map_err(|_| RuntimeError::MissingExport(name.to_owned()))?;
        func.call(&mut self.store, ()).map_err(RuntimeError::Trap)
    }

    pub fn remaining_fuel(&self) -> u64 {
        self.store.get_fuel().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = r#"(module (func (export "answer") (result i32) i32.const 42))"#;
    const SPIN: &str =
        r#"(module (func (export "spin") (result i32) (loop $l (br $l)) i32.const 0))"#;

    #[test]
    fn runs_an_export() {
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let module = rt.load(ANSWER.as_bytes()).unwrap();
        let mut instance = rt.instantiate(&module).unwrap();
        assert_eq!(instance.call_i32("answer").unwrap(), 42);
    }

    #[test]
    fn infinite_loop_runs_out_of_fuel() {
        let rt = Runtime::new(RuntimeConfig {
            fuel_per_instance: 10_000,
            ..Default::default()
        })
        .unwrap();
        let module = rt.load(SPIN.as_bytes()).unwrap();
        let mut instance = rt.instantiate(&module).unwrap();
        assert!(matches!(
            instance.call_i32("spin"),
            Err(RuntimeError::Trap(_))
        ));
        assert_eq!(instance.remaining_fuel(), 0);
    }

    #[test]
    fn missing_export_is_reported() {
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let module = rt.load(ANSWER.as_bytes()).unwrap();
        let mut instance = rt.instantiate(&module).unwrap();
        assert!(matches!(
            instance.call_i32("nope"),
            Err(RuntimeError::MissingExport(_))
        ));
    }
}
