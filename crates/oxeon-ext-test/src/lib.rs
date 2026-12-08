//! A host extension for Oxeon's tests (docs/PROGRAMS.md, section 7):
//! numbers in and out, a counter kept per program, a function that fails,
//! and text read from and written into the program's memory. Its Oxeon
//! source is `oxeon/test.ox`; programs use it as `ext::test`.

use oxeon_host::{ExtFunction, Extension, Memory, State, Val};

/// The extension, as a runner gets it.
pub fn extension() -> Test {
    Test
}

/// The extension `test`.
pub struct Test;

/// Its state for a program: how many times `count` was called.
struct Counter(i64);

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
        ];
        FUNCTIONS
    }
    fn state(&self) -> State {
        Box::new(Counter(0))
    }
}
