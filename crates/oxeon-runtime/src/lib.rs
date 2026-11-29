//! Sandboxed execution of compiled Oxeon modules, built on Wasmtime.
//!
//! This crate knows nothing about Bevy. It owns the sandbox policy:
//! - **Fuel**: each call gets a budget, so a runaway mod traps instead of
//!   freezing the host.
//! - **NaN canonicalization**: on by default, so float results are identical
//!   across machines (groundwork for a deterministic mode).
//! - **No ambient authority**: modules get no imports unless the host links
//!   them explicitly.

use wasmtime::{Caller, Config, Engine, Instance, Linker, Module, Store, Val, ValType};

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
    #[error("memory access failed: {0}")]
    Memory(String),
}

#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    /// Fuel given to a module instance when it is created.
    pub fuel_per_instance: u64,
    pub canonicalize_nans: bool,
    /// The most linear memory one instance may use, in bytes. Growing past
    /// it traps the mod (it doesn't touch the game).
    pub max_memory_bytes: usize,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            fuel_per_instance: 10_000_000,
            canonicalize_nans: true,
            max_memory_bytes: 64 << 20,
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
        let state = HostState {
            limits: wasmtime::StoreLimitsBuilder::new()
                .memory_size(self.config.max_memory_bytes)
                .trap_on_grow_failure(true)
                .build(),
            ..HostState::default()
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(self.config.fuel_per_instance)
            .map_err(RuntimeError::Instantiate)?;
        let linker = host_functions(&self.engine).map_err(RuntimeError::Instantiate)?;
        let instance = linker
            .instantiate(&mut store, &module.module)
            .map_err(RuntimeError::Instantiate)?;
        Ok(ModInstance {
            store,
            instance,
            fuel: self.config.fuel_per_instance,
        })
    }
}

pub struct LoadedModule {
    module: Module,
}

pub struct ModInstance {
    store: Store<HostState>,
    instance: Instance,
    /// The fuel budget [`ModInstance::refuel`] restores.
    fuel: u64,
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

    /// Calls an exported function with numeric arguments.
    pub fn call(&mut self, name: &str, args: &[Value]) -> Result<Vec<Value>, RuntimeError> {
        let func = self
            .instance
            .get_func(&mut self.store, name)
            .ok_or_else(|| RuntimeError::MissingExport(name.to_owned()))?;
        let ty = func.ty(&self.store);
        let params: Vec<ValType> = ty.params().collect();
        let matches = params.len() == args.len()
            && params
                .iter()
                .zip(args)
                .all(|(p, a)| a.kind() == ValueKind::from_val_type(p));
        if !matches {
            return Err(RuntimeError::MissingExport(name.to_owned()));
        }
        let args: Vec<Val> = args.iter().map(|a| a.to_val()).collect();
        let mut results: Vec<Val> = ty.results().map(|_| Val::I32(0)).collect();
        func.call(&mut self.store, &args, &mut results)
            .map_err(RuntimeError::Trap)?;
        Ok(results.iter().filter_map(Value::from_val).collect())
    }

    /// The parameter kinds of an exported function.
    pub fn params(&mut self, name: &str) -> Option<Vec<ValueKind>> {
        let func = self.instance.get_func(&mut self.store, name)?;
        func.ty(&self.store)
            .params()
            .map(|p| ValueKind::from_val_type(&p))
            .collect()
    }

    /// Restores the full fuel budget, e.g. before each system call, so one
    /// call can't use up the budget of the next.
    pub fn refuel(&mut self) -> Result<(), RuntimeError> {
        self.store
            .set_fuel(self.fuel)
            .map_err(RuntimeError::Instantiate)
    }

    fn memory(&mut self) -> Result<wasmtime::Memory, RuntimeError> {
        self.instance
            .get_memory(&mut self.store, "memory")
            .ok_or_else(|| RuntimeError::Memory("the module doesn't export `memory`".to_owned()))
    }

    /// Writes into the module's exported memory, growing it if needed.
    pub fn write_memory(&mut self, offset: usize, bytes: &[u8]) -> Result<(), RuntimeError> {
        let memory = self.memory()?;
        let needed = (offset + bytes.len()).div_ceil(65536) as u64;
        let have = memory.size(&self.store);
        if needed > have {
            memory
                .grow(&mut self.store, needed - have)
                .map_err(|e| RuntimeError::Memory(e.to_string()))?;
        }
        memory
            .write(&mut self.store, offset, bytes)
            .map_err(|e| RuntimeError::Memory(e.to_string()))
    }

    /// Reads from the module's exported memory.
    pub fn read_memory(&mut self, offset: usize, len: usize) -> Result<Vec<u8>, RuntimeError> {
        let memory = self.memory()?;
        let mut bytes = vec![0; len];
        memory
            .read(&self.store, offset, &mut bytes)
            .map_err(|e| RuntimeError::Memory(e.to_string()))?;
        Ok(bytes)
    }

    /// The host calls made since the last time, oldest first. Provisional
    /// entity ids start again from zero after this.
    pub fn take_host_calls(&mut self) -> Vec<HostCall> {
        let state = self.store.data_mut();
        state.next_provisional = 0;
        std::mem::take(&mut state.calls)
    }

    /// Sets an exported mutable `i32` global; false if the module has none.
    pub fn set_global_i32(&mut self, name: &str, value: i32) -> bool {
        match self.instance.get_global(&mut self.store, name) {
            Some(global) => global.set(&mut self.store, Val::I32(value)).is_ok(),
            None => false,
        }
    }

    /// The value of an exported `i32` global, if the module has one.
    pub fn global_i32(&mut self, name: &str) -> Option<i32> {
        let global = self.instance.get_global(&mut self.store, name)?;
        global.get(&mut self.store).i32()
    }

    pub fn remaining_fuel(&self) -> u64 {
        self.store.get_fuel().unwrap_or(0)
    }
}

/// Entity ids handed out by `oxeon.spawn` have this bit set until the host
/// spawns the real entities.
pub const PROVISIONAL: u64 = 1 << 63;

/// Something a mod asked the host to do during a call. Recorded, not done:
/// the host applies them after the call returns, like Bevy's `Commands`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostCall {
    /// A new entity, known by this provisional id ([`PROVISIONAL`] set).
    Spawn(u64),
    /// Adds the component with index `component` (in the module's list),
    /// whose bytes were copied from the mod's memory.
    Insert {
        entity: u64,
        component: u32,
        bytes: Vec<u8>,
    },
    Despawn(u64),
    /// Sends a message of the type with index `ty` (in the module's list).
    Write {
        ty: u32,
        bytes: Vec<u8>,
    },
}

/// Per-instance host state.
#[derive(Default)]
pub struct HostState {
    calls: Vec<HostCall>,
    next_provisional: u64,
    limits: wasmtime::StoreLimits,
}

/// Copies `len` bytes at `ptr` out of the calling mod's memory.
fn copy_out(caller: &mut Caller<'_, HostState>, ptr: u32, len: u32) -> wasmtime::Result<Vec<u8>> {
    let memory = caller
        .get_export("memory")
        .and_then(|e| e.into_memory())
        .ok_or_else(|| wasmtime::Error::msg("the mod has no memory"))?;
    let (start, end) = (ptr as usize, ptr as usize + len as usize);
    Ok(memory
        .data(&*caller)
        .get(start..end)
        .ok_or_else(|| wasmtime::Error::msg("a value outside the mod's memory"))?
        .to_vec())
}

/// The `oxeon` module mods import from. Every function only records a
/// [`HostCall`], so the mod can't reach the game directly.
fn host_functions(engine: &Engine) -> wasmtime::Result<Linker<HostState>> {
    let mut linker = Linker::new(engine);
    linker.func_wrap(
        "oxeon",
        "spawn",
        |mut caller: Caller<'_, HostState>| -> u64 {
            let state = caller.data_mut();
            let id = PROVISIONAL | state.next_provisional;
            state.next_provisional += 1;
            state.calls.push(HostCall::Spawn(id));
            id
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "insert",
        |mut caller: Caller<'_, HostState>,
         entity: u64,
         component: u32,
         ptr: u32,
         len: u32|
         -> wasmtime::Result<()> {
            // Copy now: the mod may reuse that memory before the call ends.
            let memory = caller
                .get_export("memory")
                .and_then(|e| e.into_memory())
                .ok_or_else(|| wasmtime::Error::msg("the mod has no memory"))?;
            let (start, end) = (ptr as usize, ptr as usize + len as usize);
            let bytes = memory
                .data(&caller)
                .get(start..end)
                .ok_or_else(|| wasmtime::Error::msg("a component outside the mod's memory"))?
                .to_vec();
            caller.data_mut().calls.push(HostCall::Insert {
                entity,
                component,
                bytes,
            });
            Ok(())
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "write",
        |mut caller: Caller<'_, HostState>, ty: u32, ptr: u32, len: u32| -> wasmtime::Result<()> {
            let bytes = copy_out(&mut caller, ptr, len)?;
            caller.data_mut().calls.push(HostCall::Write { ty, bytes });
            Ok(())
        },
    )?;
    linker.func_wrap(
        "oxeon",
        "despawn",
        |mut caller: Caller<'_, HostState>, entity: u64| {
            caller.data_mut().calls.push(HostCall::Despawn(entity));
        },
    )?;
    Ok(linker)
}

/// A WebAssembly value passed to or returned from a mod.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    I32,
    I64,
    F32,
    F64,
}

impl ValueKind {
    fn from_val_type(ty: &ValType) -> Option<Self> {
        Some(match ty {
            ValType::I32 => ValueKind::I32,
            ValType::I64 => ValueKind::I64,
            ValType::F32 => ValueKind::F32,
            ValType::F64 => ValueKind::F64,
            _ => return None,
        })
    }
}

impl Value {
    pub fn kind(&self) -> Option<ValueKind> {
        Some(match self {
            Value::I32(_) => ValueKind::I32,
            Value::I64(_) => ValueKind::I64,
            Value::F32(_) => ValueKind::F32,
            Value::F64(_) => ValueKind::F64,
        })
    }

    fn to_val(self) -> Val {
        match self {
            Value::I32(v) => Val::I32(v),
            Value::I64(v) => Val::I64(v),
            Value::F32(v) => Val::F32(v.to_bits()),
            Value::F64(v) => Val::F64(v.to_bits()),
        }
    }

    fn from_val(v: &Val) -> Option<Self> {
        Some(match v {
            Val::I32(v) => Value::I32(*v),
            Val::I64(v) => Value::I64(*v),
            Val::F32(bits) => Value::F32(f32::from_bits(*bits)),
            Val::F64(bits) => Value::F64(f64::from_bits(*bits)),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn memory_is_limited() {
        let runtime = Runtime::new(RuntimeConfig {
            max_memory_bytes: 4 << 16,
            ..Default::default()
        })
        .unwrap();
        // Grows memory by one page per call; the limit is four pages.
        let module = runtime
            .load(
                br#"(module (memory (export "memory") 1)
                (func (export "grow") (result i32) (memory.grow (i32.const 1))))"#,
            )
            .unwrap();
        let mut instance = runtime.instantiate(&module).unwrap();
        for _ in 0..3 {
            assert!(instance.call("grow", &[]).is_ok());
        }
        assert!(
            instance.call("grow", &[]).is_err(),
            "growing past the limit traps"
        );
    }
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

    #[test]
    fn typed_calls() {
        const ADD: &str = r#"(module (func (export "mix") (param i64 f64) (result f64)
            local.get 1 local.get 0 f64.convert_i64_s f64.add))"#;
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let module = rt.load(ADD.as_bytes()).unwrap();
        let mut instance = rt.instantiate(&module).unwrap();
        assert_eq!(
            instance.params("mix"),
            Some(vec![ValueKind::I64, ValueKind::F64])
        );
        let out = instance
            .call("mix", &[Value::I64(2), Value::F64(0.5)])
            .unwrap();
        assert_eq!(out, [Value::F64(2.5)]);
        // Wrong argument types are refused rather than passed through.
        assert!(
            instance
                .call("mix", &[Value::I32(2), Value::F64(0.5)])
                .is_err()
        );
    }

    #[test]
    fn memory_grows_and_round_trips() {
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let module = rt
            .load(br#"(module (memory (export "memory") 1))"#)
            .unwrap();
        let mut instance = rt.instantiate(&module).unwrap();
        // Past the first 64 KiB page: grows the memory.
        instance.write_memory(70_000, &[1, 2, 3]).unwrap();
        assert_eq!(instance.read_memory(70_000, 3).unwrap(), [1, 2, 3]);
    }
}
