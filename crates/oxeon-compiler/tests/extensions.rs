//! Host extensions (docs/PROGRAMS.md, section 7): an extension's functions,
//! declared in its Oxeon source with `#[ext = "<name>"]`, called by a
//! program that uses it as `ext::<name>`, run by a runtime that has it, when
//! the program's sandbox grants it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use oxeon_compiler::sources::{self, Crate, Files};
use oxeon_host::{ExtFunction, Extension, Memory, State, Val};
use oxeon_runtime::{OsGrants, Runtime, RuntimeConfig};

/// A test extension: numbers in and out, a counter kept per program, and a
/// function that fails.
struct Test;

/// Its state: how many times `count` was called.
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

const SOURCE: &str = r#"
#[ext = "test"]
fn add(a: i32, b: i32) -> i32;
#[ext = "test"]
fn count() -> i64;
#[ext = "test"]
fn fail() -> i32;
#[ext = "test"]
fn greet(name: usize, len: usize, out: usize, cap: usize) -> i32;

/// `a + b`, by the host.
pub fn sum(a: i32, b: i32) -> i32 {
    add(a, b)
}

/// How many times it was called in this program.
pub fn next() -> i64 {
    count()
}

pub fn crash() -> i32 {
    fail()
}

/// `hello, <name>`, by the host, through the text's address and a buffer's.
pub fn hello(name: &str) -> String {
    let mut buf = vec![0u8; 32];
    let n = greet(name.as_ptr() as usize, name.len(), buf.as_mut_ptr() as usize, buf.len());
    buf.truncate(n.max(0) as usize);
    String::from_utf8(buf).unwrap()
}

/// What the host says to a name at `addr`.
pub fn hello_at(addr: usize) -> i32 {
    let mut buf = vec![0u8; 32];
    greet(addr, 4, buf.as_mut_ptr() as usize, buf.len())
}
"#;

impl Extension for Test {
    fn name(&self) -> &'static str {
        "test"
    }
    fn version(&self) -> &'static str {
        "0.1.0"
    }
    fn source(&self) -> &'static str {
        SOURCE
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

/// Files kept in memory.
struct InMemory(HashMap<PathBuf, String>);

impl Files for InMemory {
    fn read(&self, path: &Path) -> Option<String> {
        self.0.get(path).cloned()
    }
}

/// `main` compiled with the extension `ext` as the crate `ext`, as
/// `ext::<name>`.
fn compile(main: &str, ext: &dyn Extension) -> Vec<u8> {
    let files = InMemory(HashMap::from([
        (PathBuf::from("/app/src/main.ox"), main.to_owned()),
        (
            PathBuf::from("/ext/lib.ox"),
            format!("pub mod {} {{\n{}\n}}\n", ext.name(), ext.source()),
        ),
    ]));
    let mut app = Crate::new("app", "/app/src/main.ox");
    app.deps.push(("ext".to_owned(), 1));
    let program = sources::load(&[app, Crate::new("ext", "/ext/lib.ox")], &files);
    assert!(program.errors.is_empty(), "{:?}", program.errors);
    match oxeon_compiler::compile_program(&program, "") {
        Ok(c) => {
            let notes: Vec<&str> = c.warnings.iter().map(|w| w.message.as_str()).collect();
            assert!(notes.is_empty(), "{notes:#?}");
            c.wasm
        }
        Err(e) => panic!("{e:#?}"),
    }
}

fn runtime() -> Runtime {
    let mut rt = Runtime::new(RuntimeConfig::default()).unwrap();
    rt.add_extension(Arc::new(Test));
    rt
}

fn granted() -> OsGrants {
    OsGrants {
        extensions: vec!["test".to_owned()],
        ..OsGrants::default()
    }
}

/// Runs `main`, granted the extension: `Err` with the reason it failed.
fn run(rt: &Runtime, wasm: &[u8], grants: &OsGrants) -> Result<(), String> {
    let module = rt.load_program(wasm, grants).map_err(|e| e.to_string())?;
    let mut instance = rt
        .instantiate_program(&module, grants)
        .map_err(|e| e.to_string())?;
    instance
        .call("main", &[])
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// A program calls an extension's functions through its module: numbers
/// both ways, and a state kept for the program from call to call.
#[test]
fn a_program_calls_its_extension() {
    let wasm = compile(
        r#"use ext::test;

fn main() {
    assert_eq!(test::sum(40, 2), 42);
    assert_eq!(test::sum(-5, 3), -2);
    assert_eq!(test::next(), 1);
    assert_eq!(test::next(), 2);
    assert_eq!(test::next(), 3);
}
"#,
        &Test,
    );
    // The module imports them from the extension's module (`crash`'s
    // too: the extension's public functions are compiled).
    let imports: Vec<String> = wasmparser::Parser::new(0)
        .parse_all(&wasm)
        .filter_map(|p| match p {
            Ok(wasmparser::Payload::ImportSection(s)) => Some(s),
            _ => None,
        })
        .flat_map(|s| s.into_imports().flatten())
        .map(|i| format!("{}.{}", i.module, i.name))
        .filter(|i| i.starts_with("oxeon_ext_"))
        .collect();
    assert_eq!(
        imports,
        [
            "oxeon_ext_test.add",
            "oxeon_ext_test.count",
            "oxeon_ext_test.fail",
            "oxeon_ext_test.greet"
        ]
    );
    run(&runtime(), &wasm, &granted()).unwrap();
    // Each program run starts with a state of its own.
    run(&runtime(), &wasm, &granted()).unwrap();
}

/// Text both ways: the program gives the address of its text and of a
/// buffer (`as_ptr() as usize`), and the host reads the one and writes the
/// other, within the program's memory only.
#[test]
fn text_crosses_by_its_address() {
    let wasm = compile(
        r#"use ext::test;

fn main() {
    assert_eq!(test::hello("Ada"), "hello, Ada");
    assert_eq!(test::hello("Grace Hopper"), "hello, Grace Hopper");
    // Too long for the buffer: nothing written.
    assert_eq!(test::hello("a name longer than the buffer it goes into"), "");
    // Outside the program's memory: refused, not read.
    assert_eq!(test::hello_at(usize::MAX - 2), -1);
}
"#,
        &Test,
    );
    run(&runtime(), &wasm, &granted()).unwrap();
}

/// A program's threads share its extensions' state.
#[test]
fn threads_share_an_extension() {
    let wasm = compile(
        r#"use ext::test;

fn main() {
    assert_eq!(test::next(), 1);
    let t = std::thread::spawn(|| test::next());
    assert_eq!(t.join().unwrap(), 2);
    assert_eq!(test::next(), 3);
}
"#,
        &Test,
    );
    let grants = OsGrants {
        threads: 1,
        ..granted()
    };
    run(&runtime(), &wasm, &grants).unwrap();
}

/// The sandbox decides: without `ext:test` the program is refused before
/// it runs, a runner without the extension refuses it, an extension's
/// failure stops it with its message, and a mod can't use one.
#[test]
fn extensions_are_granted_and_checked() {
    let wasm = compile(
        "use ext::test;\n\nfn main() {\n    let _ = test::sum(1, 2);\n}\n",
        &Test,
    );
    let err = run(&runtime(), &wasm, &OsGrants::default()).unwrap_err();
    assert!(
        err.contains("`ext:test`, which it needs for the host extension `test`"),
        "{err}"
    );
    let without = Runtime::new(RuntimeConfig::default()).unwrap();
    let err = run(&without, &wasm, &granted()).unwrap_err();
    assert!(
        err.contains("the program uses the host extension `test`, which this runner doesn't have"),
        "{err}"
    );
    let err = runtime().load(&wasm).map(|_| ()).unwrap_err().to_string();
    assert!(
        err.contains("the mod uses the operating system (`oxeon_ext_test.add`)"),
        "{err}"
    );
    let crash = compile(
        "use ext::test;\n\nfn main() {\n    let _ = test::crash();\n}\n",
        &Test,
    );
    let err = run(&runtime(), &crash, &granted()).unwrap_err();
    assert!(
        err.contains("the host extension `test` failed: asked to"),
        "{err}"
    );
}

/// An extension's source whose declaration isn't its function's
/// signature (`add` taking one `i64`).
struct Mismatched;

impl Extension for Mismatched {
    fn name(&self) -> &'static str {
        "test"
    }
    fn version(&self) -> &'static str {
        "0.1.0"
    }
    fn source(&self) -> &'static str {
        "#[ext = \"test\"]\nfn add(a: i64) -> i32;\n\npub fn one() -> i32 {\n    add(1)\n}\n"
    }
    fn functions(&self) -> &'static [ExtFunction] {
        Test.functions()
    }
    fn state(&self) -> State {
        Test.state()
    }
}

/// A declaration whose signature isn't the extension's function's is
/// refused when the program starts (linking checks it), and two that
/// disagree in one program leave what calls them uncompiled.
#[test]
fn a_declaration_must_match_its_function() {
    let wasm = compile(
        "use ext::test;\n\nfn main() {\n    let _ = test::one();\n}\n",
        &Mismatched,
    );
    let err = run(&runtime(), &wasm, &granted()).unwrap_err();
    assert!(
        err.contains("incompatible import type for `oxeon_ext_test::add`"),
        "{err}"
    );
    let files = InMemory(HashMap::from([
        (
            PathBuf::from("/app/src/main.ox"),
            "#[ext = \"test\"]\nfn add(a: i64) -> i32;\n\nfn main() {\n    let _ = add(1);\n    let _ = ext::test::sum(1, 2);\n}\n".to_owned(),
        ),
        (
            PathBuf::from("/ext/lib.ox"),
            format!("pub mod test {{\n{SOURCE}\n}}\n"),
        ),
    ]));
    let mut app = Crate::new("app", "/app/src/main.ox");
    app.deps.push(("ext".to_owned(), 1));
    let program = sources::load(&[app, Crate::new("ext", "/ext/lib.ox")], &files);
    let compiled = oxeon_compiler::compile_program(&program, "").unwrap();
    let notes: Vec<&str> = compiled
        .warnings
        .iter()
        .map(|w| w.message.as_str())
        .collect();
    assert!(
        notes
            .iter()
            .any(|n| n.contains("with another signature than elsewhere")),
        "{notes:#?}"
    );
}

/// `#[ext]` names its extension, as its module's name has it.
#[test]
fn an_extension_function_names_its_extension() {
    let errors =
        match oxeon_compiler::compile("#[ext = \"Bad Name\"]\nfn f() -> i32;\nfn main() {}\n") {
            Ok(_) => panic!("compiled"),
            Err(e) => e,
        };
    assert!(
        errors.iter().any(|d| d
            .message
            .contains("an extension's function says whose it is")),
        "{errors:?}"
    );
}
