//! Host extensions (docs/PROGRAMS.md, section 7): the functions of each one
//! a program is granted, added to its linker under the extension's module
//! (`oxeon_ext_<name>`). Each call locks the extension's state for the
//! program (its threads share it) and reaches the program's memory only
//! through checked ranges, for the length of the call.

use wasmtime::{Caller, Engine, FuncType, Linker, ValType};

use crate::native::HostState;

/// The program's memory, for one call of an extension's function.
struct CallerMemory<'c, 'h>(&'c mut Caller<'h, HostState>);

impl oxeon_host::Memory for CallerMemory<'_, '_> {
    fn read(&mut self, addr: u32, len: u32) -> Option<Vec<u8>> {
        crate::net::read_bytes(self.0, addr as i32, len as i32)
    }
    fn write(&mut self, addr: u32, bytes: &[u8]) -> bool {
        crate::net::write_bytes(self.0, addr as i32, bytes)
    }
}

fn val_type(v: &oxeon_host::Val) -> ValType {
    match v {
        oxeon_host::Val::I32 => ValType::I32,
        oxeon_host::Val::I64 => ValType::I64,
    }
}

/// Adds `extension`'s functions, whose state is the program's
/// `net.extensions[index]`.
pub(crate) fn add_to_linker(
    linker: &mut Linker<HostState>,
    engine: &Engine,
    index: usize,
    extension: &dyn oxeon_host::Extension,
) -> wasmtime::Result<()> {
    let module = oxeon_host::extension_module(extension.name());
    let name = extension.name();
    for f in extension.functions() {
        let ty = FuncType::new(
            engine,
            f.params.iter().map(val_type),
            f.results.iter().map(val_type),
        );
        let (call, results_ty) = (f.call, f.results);
        linker.func_new(&module, f.name, ty, move |mut caller, args, results| {
            let extensions = caller.data().net.extensions.clone();
            let Some((_, state)) = extensions.get(index) else {
                return Err(wasmtime::Error::msg(format!(
                    "the host extension `{name}` isn't available here"
                )));
            };
            let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
            let args: Vec<u64> = args
                .iter()
                .map(|a| match a {
                    wasmtime::Val::I32(x) => *x as u32 as u64,
                    wasmtime::Val::I64(x) => *x as u64,
                    _ => 0,
                })
                .collect();
            let result = call(&mut state, &mut CallerMemory(&mut caller), &args).map_err(|m| {
                wasmtime::Error::msg(format!("the host extension `{name}` failed: {m}"))
            })?;
            if let (Some(slot), Some(ty)) = (results.first_mut(), results_ty.first()) {
                *slot = match ty {
                    oxeon_host::Val::I32 => wasmtime::Val::I32(result as u32 as i32),
                    oxeon_host::Val::I64 => wasmtime::Val::I64(result as i64),
                };
            }
            Ok(())
        })?;
    }
    Ok(())
}
