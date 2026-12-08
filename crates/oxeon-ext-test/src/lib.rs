//! A host extension for Oxeon's tests (docs/PROGRAMS.md, section 7):
//! numbers in and out, a counter kept per program, a function that fails,
//! text read from and written into the program's memory, and files read
//! and written in the program's sandbox. Its Oxeon
//! source is `oxeon/test.ox`; programs use it as `ext::test`.

use oxeon_host::{ExtFunction, Extension, Memory, Refused, Sandbox, State, Val};

/// The extension, as a runner gets it.
pub fn extension() -> Test {
    Test
}

/// The extension `test`.
pub struct Test;

/// Its state for a program: how many times `count` was called, and the
/// program's sandbox.
struct Counter(i64, Sandbox);

fn add(_: &mut State, _: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    Ok((args[0] as u32 as i32).wrapping_add(args[1] as u32 as i32) as u32 as u64)
}

fn count(state: &mut State, _: &mut dyn Memory, _: &[u64]) -> Result<u64, String> {
    let counter = state.downcast_mut::<Counter>().ok_or("not its state")?;
    counter.0 += 1;
    Ok(counter.0 as u64)
}

fn fail(_: &mut State, _: &mut dyn Memory, _: &[u64]) -> Result<u64, String> {
    Err("asked to".to_owned())
}

/// The status for a path the sandbox refused: `-3` outside it, `-4`
/// read-only, `-5` leaving its directory, `-6` through a link, `-7` not
/// directly in a granted directory.
fn refused(r: Refused) -> u64 {
    let n: i32 = match r {
        Refused::Outside => -3,
        Refused::ReadOnly => -4,
        Refused::Escapes => -5,
        Refused::Link => -6,
        Refused::NotTop => -7,
    };
    n as u32 as u64
}

/// The text of `(addr, len)` in the program's memory, if it's there.
fn text(memory: &mut dyn Memory, addr: u64, len: u64) -> Option<String> {
    String::from_utf8(memory.read(addr as u32, len as u32)?).ok()
}

/// `read_file(path, len, out, cap)`: the file the program's `path` names,
/// in its sandbox, written at `out` if it fits in `cap` bytes; its length,
/// `-1` for a range outside the program's memory, `-2` when it doesn't
/// fit, a refusal's status ([`refused`]), or `-8` when it can't be read.
fn read_file(state: &mut State, memory: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    let status = |n: i32| Ok(n as u32 as u64);
    let sandbox = &state.downcast_ref::<Counter>().ok_or("not its state")?.1;
    let Some(path) = text(memory, args[0], args[1]) else {
        return status(-1);
    };
    let place = match sandbox.resolve(&path, false) {
        Ok(p) => p,
        Err(r) => return Ok(refused(r)),
    };
    let Ok(bytes) = std::fs::read(place) else {
        return status(-8);
    };
    if bytes.len() > args[3] as usize {
        return status(-2);
    }
    if !memory.write(args[2] as u32, &bytes) {
        return status(-1);
    }
    Ok(bytes.len() as u64)
}

/// `write_file(path, len, data, data_len, top)`: writes the data into the
/// file the program's `path` names in its sandbox (with `top`, only one
/// directly in a granted directory: [`Sandbox::resolve_top`]); `0`, or a
/// status as [`read_file`]'s.
fn write_file(state: &mut State, memory: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    let status = |n: i32| Ok(n as u32 as u64);
    let sandbox = &state.downcast_ref::<Counter>().ok_or("not its state")?.1;
    let (Some(path), Some(data)) = (
        text(memory, args[0], args[1]),
        memory.read(args[2] as u32, args[3] as u32),
    ) else {
        return status(-1);
    };
    let place = if args[4] != 0 {
        sandbox.resolve_top(&path, true)
    } else {
        sandbox.resolve(&path, true)
    };
    let place = match place {
        Ok(p) => p,
        Err(r) => return Ok(refused(r)),
    };
    match std::fs::write(place, data) {
        Ok(()) => status(0),
        Err(_) => status(-8),
    }
}

/// `greet(name, len, out, cap)`: writes `hello, <name>` at `out`, if it
/// fits in `cap` bytes, and gives its length; `-1` for a range outside the
/// program's memory, `-2` when it doesn't fit.
fn greet(_: &mut State, memory: &mut dyn Memory, args: &[u64]) -> Result<u64, String> {
    let status = |n: i32| Ok(n as u32 as u64);
    let Some(name) = memory.read(args[0] as u32, args[1] as u32) else {
        return status(-1);
    };
    let text = [b"hello, ".as_slice(), &name].concat();
    if text.len() > args[3] as usize {
        return status(-2);
    }
    if !memory.write(args[2] as u32, &text) {
        return status(-1);
    }
    Ok(text.len() as u64)
}

impl Extension for Test {
    fn name(&self) -> &'static str {
        "test"
    }
    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }
    fn source(&self) -> &'static str {
        include_str!("../oxeon/test.ox")
    }
    fn functions(&self) -> &'static [ExtFunction] {
        const FUNCTIONS: &[ExtFunction] = &[
            ExtFunction {
                name: "add",
                params: &[Val::I32, Val::I32],
                results: &[Val::I32],
                call: add,
            },
            ExtFunction {
                name: "count",
                params: &[],
                results: &[Val::I64],
                call: count,
            },
            ExtFunction {
                name: "fail",
                params: &[],
                results: &[Val::I32],
                call: fail,
            },
            ExtFunction {
                name: "greet",
                params: &[Val::I32, Val::I32, Val::I32, Val::I32],
                results: &[Val::I32],
                call: greet,
            },
            ExtFunction {
                name: "read_file",
                params: &[Val::I32, Val::I32, Val::I32, Val::I32],
                results: &[Val::I32],
                call: read_file,
            },
            ExtFunction {
                name: "write_file",
                params: &[Val::I32, Val::I32, Val::I32, Val::I32, Val::I32],
                results: &[Val::I32],
                call: write_file,
            },
        ];
        FUNCTIONS
    }
    fn state(&self, sandbox: &Sandbox) -> State {
        Box::new(Counter(0, sandbox.clone()))
    }
}
