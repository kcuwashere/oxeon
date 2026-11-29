//! Sandboxed execution of compiled Oxeon modules.
//!
//! This crate knows nothing about Bevy. It owns the sandbox policy:
//! - **Fuel**: each call gets a budget, so a runaway mod traps instead of
//!   freezing the host. Oxeon's code generation meters every module: it
//!   charges the exported `oxeon_fuel` global as it runs, in any engine.
//! - **A memory limit** per instance.
//! - **NaN canonicalization** (native only): float results are identical
//!   across machines.
//! - **No ambient authority**: modules get only the host functions below.
//!
//! Two backends, with the same API: Wasmtime natively, and the browser's own
//! WebAssembly engine on `wasm32`, where only metered modules with a
//! bounded memory are accepted.

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub use native::{LoadedModule, ModInstance, Runtime};

#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{LoadedModule, ModInstance, Runtime};

/// The exported `i64` global a metered module counts its fuel down in. It
/// traps when the count goes below zero.
pub const FUEL_GLOBAL: &str = "oxeon_fuel";

#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("failed to compile module: {0}")]
    Compile(String),
    #[error("failed to instantiate module: {0}")]
    Instantiate(String),
    #[error("module does not export `{0}` with the expected signature")]
    MissingExport(String),
    #[error("module trapped: {0}")]
    Trap(String),
    #[error("the mod ran out of fuel (it ran too long)")]
    OutOfFuel,
    #[error("memory access failed: {0}")]
    Memory(String),
}

#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    /// The fuel each call gets: roughly, how many instructions it may run.
    pub fuel_per_instance: u64,
    /// Native only: browsers don't canonicalize NaNs.
    pub canonicalize_nans: bool,
    /// The most linear memory one instance may use, in bytes. Growing past
    /// it traps the mod (it doesn't touch the game).
    pub max_memory_bytes: usize,
    /// Where mods' random numbers (`rand::random`) start; `None` seeds each
    /// instance differently. A fixed seed gives every instance the same
    /// numbers, for tests and replays.
    pub random_seed: Option<u64>,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            fuel_per_instance: 10_000_000,
            canonicalize_nans: true,
            max_memory_bytes: 64 << 20,
            random_seed: None,
        }
    }
}

/// The random bits a mod gets from `oxeon.random`: SplitMix64.
#[derive(Debug, Clone)]
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: Option<u64>) -> Rng {
        Rng(seed.unwrap_or_else(fresh_seed))
    }

    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// A seed that differs between instances and runs.
fn fresh_seed() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    #[cfg(not(target_arch = "wasm32"))]
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    #[cfg(target_arch = "wasm32")]
    let time = js_sys::Date::now().to_bits() ^ (js_sys::Math::random() * 9007199254740992.0) as u64;
    let mut rng = Rng(time ^ n.wrapping_mul(0xD1B5_4A32_D192_ED03));
    rng.next()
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
    /// Adds the mod's resource of the type with index `ty`, all zeros,
    /// unless it exists.
    InitResource {
        ty: u32,
    },
    /// Adds or replaces the mod's resource of the type with index `ty`.
    InsertResource {
        ty: u32,
        bytes: Vec<u8>,
    },
    /// Logs the message at index `site` (in the module's list), filled in
    /// with `args`: each a kind and a value's bits.
    Log {
        site: u32,
        args: Vec<(u32, u64)>,
    },
}

/// The most arguments one log message can have; more are dropped.
pub const MAX_LOG_ARGS: usize = 1024;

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

impl Value {
    pub fn kind(&self) -> ValueKind {
        match self {
            Value::I32(_) => ValueKind::I32,
            Value::I64(_) => ValueKind::I64,
            Value::F32(_) => ValueKind::F32,
            Value::F64(_) => ValueKind::F64,
        }
    }
}

#[cfg(test)]
mod tests {
    //! Run natively and, with `--target wasm32-unknown-unknown`, in a
    //! JavaScript engine (`wasm-bindgen-test`).
    use super::*;

    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    /// Text modules for the tests, with the fuel global every Oxeon
    /// module has.
    fn module(rt: &Runtime, body: &str) -> LoadedModule {
        let text = format!(
            "(module {body} (global $fuel (export \"oxeon_fuel\") (mut i64) (i64.const 0)))"
        );
        rt.load(&wat::parse_str(text).unwrap()).unwrap()
    }

    /// Charges one unit of fuel, as Oxeon's code generation does.
    const CHARGE: &str = "(global.set $fuel (i64.sub (global.get $fuel) (i64.const 1)))
        (if (i64.lt_s (global.get $fuel) (i64.const 0)) (then unreachable))";

    #[test]
    fn runs_an_export() {
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let module = module(&rt, r#"(func (export "answer") (result i32) i32.const 42)"#);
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
        let module = module(
            &rt,
            &format!(
                r#"(func (export "spin") (result i32) (loop $l {CHARGE} (br $l)) i32.const 0)"#
            ),
        );
        let mut instance = rt.instantiate(&module).unwrap();
        assert!(matches!(
            instance.call_i32("spin"),
            Err(RuntimeError::OutOfFuel)
        ));
        assert_eq!(instance.remaining_fuel(), 0);
        // The next call gets a full budget again.
        instance.refuel().unwrap();
        assert_eq!(instance.remaining_fuel(), 10_000);
    }

    #[test]
    fn missing_export_is_reported() {
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let module = module(&rt, r#"(func (export "answer") (result i32) i32.const 42)"#);
        let mut instance = rt.instantiate(&module).unwrap();
        assert!(matches!(
            instance.call_i32("nope"),
            Err(RuntimeError::MissingExport(_))
        ));
    }

    #[test]
    fn typed_calls() {
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let module = module(
            &rt,
            r#"(func (export "mix") (param i64 f64) (result f64)
                local.get 1 local.get 0 f64.convert_i64_s f64.add)
               (func (export "wide") (param i64) (result i64) local.get 0 i64.const 1 i64.add)"#,
        );
        let mut instance = rt.instantiate(&module).unwrap();
        assert_eq!(
            instance.params("mix"),
            Some(vec![ValueKind::I64, ValueKind::F64])
        );
        let out = instance
            .call("mix", &[Value::I64(2), Value::F64(0.5)])
            .unwrap();
        assert_eq!(out, [Value::F64(2.5)]);
        // 64-bit integers keep all their bits (in JavaScript, as BigInts).
        assert_eq!(
            instance.call("wide", &[Value::I64(i64::MAX - 1)]).unwrap(),
            [Value::I64(i64::MAX)]
        );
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
        let module = module(&rt, r#"(memory (export "memory") 1 1024)"#);
        let mut instance = rt.instantiate(&module).unwrap();
        // Past the first 64 KiB page: grows the memory.
        instance.write_memory(70_000, &[1, 2, 3]).unwrap();
        assert_eq!(instance.read_memory(70_000, 3).unwrap(), [1, 2, 3]);
    }

    #[test]
    fn memory_is_limited() {
        let runtime = Runtime::new(RuntimeConfig {
            max_memory_bytes: 4 << 16,
            ..Default::default()
        })
        .unwrap();
        // Grows memory by one page per call, trapping when it can't (as
        // Oxeon's allocator does); the limit is four pages.
        let module = module(
            &runtime,
            r#"(memory (export "memory") 1 4)
               (func (export "grow") (result i32)
                 (if (i32.eq (memory.grow (i32.const 1)) (i32.const -1)) (then unreachable))
                 i32.const 0)"#,
        );
        let mut instance = runtime.instantiate(&module).unwrap();
        for _ in 0..3 {
            assert!(instance.call("grow", &[]).is_ok());
        }
        assert!(
            instance.call("grow", &[]).is_err(),
            "growing past the limit traps"
        );
    }

    #[test]
    fn host_calls_are_recorded() {
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let module = module(
            &rt,
            r#"(import "oxeon" "spawn" (func $spawn (result i64)))
               (import "oxeon" "insert" (func $insert (param i64 i32 i32 i32)))
               (memory (export "memory") 1 1)
               (data (i32.const 16) "\01\02\03")
               (func (export "run") (local $e i64)
                 (local.set $e (call $spawn))
                 (call $insert (local.get $e) (i32.const 7) (i32.const 16) (i32.const 3)))"#,
        );
        let mut instance = rt.instantiate(&module).unwrap();
        instance.call("run", &[]).unwrap();
        assert_eq!(
            instance.take_host_calls(),
            [
                HostCall::Spawn(PROVISIONAL),
                HostCall::Insert {
                    entity: PROVISIONAL,
                    component: 7,
                    bytes: vec![1, 2, 3],
                },
            ]
        );
    }

    /// The browser has no fuel of its own: a module that doesn't count its
    /// fuel could run forever, so it's refused.
    #[cfg(target_arch = "wasm32")]
    #[test]
    fn unmetered_modules_are_refused_in_the_browser() {
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let wasm = wat::parse_str(r#"(module (func (export "f")))"#).unwrap();
        assert!(matches!(rt.load(&wasm), Err(RuntimeError::Compile(_))));
        let unbounded = wat::parse_str(
            r#"(module (global (export "oxeon_fuel") (mut i64) (i64.const 0)) (memory 1))"#,
        )
        .unwrap();
        assert!(matches!(rt.load(&unbounded), Err(RuntimeError::Compile(_))));
    }
}
