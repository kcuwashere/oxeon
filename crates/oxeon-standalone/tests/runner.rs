//! The runner: a program written onto it with its code compiled ahead of
//! time runs; code that doesn't fit is refused with a clear error, as is a
//! runner without a program. (`oxeon-cli`'s `tests/executables.rs` checks
//! it runs programs exactly as a copy of `oxeon` does.)

use std::path::{Path, PathBuf};
use std::process::Command;

use oxeon_runtime::{Runtime, RuntimeConfig};
use oxeon_standalone::{Payload, ProgramGrants};

const RUNNER: &str = env!("CARGO_BIN_EXE_oxeon-standalone");

/// `src` as a payload, its code compiled ahead of time.
fn payload(src: &str) -> Payload {
    let compiled = oxeon_compiler::compile(src).unwrap_or_else(|e| panic!("{e:#?}"));
    let config = RuntimeConfig::default();
    let code = Runtime::new(config.clone())
        .unwrap()
        .precompile(&compiled.wasm)
        .unwrap();
    Payload {
        bundle: Vec::new(),
        extensions: Vec::new(),
        tests: None,
        game: None,
        built_by: env!("CARGO_PKG_VERSION").to_owned(),
        platform: oxeon_standalone::platform(),
        name: "prog".to_owned(),
        wasm: compiled.wasm,
        code,
        config,
        log_sites: compiled.log_sites,
        grants: ProgramGrants {
            os: vec!["args".to_owned()],
            ..ProgramGrants::default()
        },
        frames: None,
    }
}

fn out_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "oxeon-standalone-{name}-{}{}",
        std::process::id(),
        std::env::consts::EXE_SUFFIX
    ))
}

fn run(exe: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(exe).args(args).output().expect("it runs");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

const PROGRAM: &str = r#"
fn main() {
    let args: Vec<String> = std::env::args().collect();
    println!("{} {:?}", args[0], &args[1..]);
}
"#;

#[test]
fn a_program_on_the_runner_runs() {
    let exe = out_path("runs");
    oxeon_standalone::write(&exe, Path::new(RUNNER), &payload(PROGRAM)).unwrap();
    assert_eq!(
        run(&exe, &["x", "y"]),
        (Some(0), "prog [\"x\", \"y\"]\n".to_owned(), String::new())
    );
    // Written onto a built program, it replaces that one's payload.
    let again = out_path("again");
    oxeon_standalone::write(&again, &exe, &payload(PROGRAM)).unwrap();
    assert_eq!(
        std::fs::metadata(&again).unwrap().len(),
        std::fs::metadata(&exe).unwrap().len()
    );
    std::fs::remove_file(exe).unwrap();
    std::fs::remove_file(again).unwrap();
}

/// Code that isn't Wasmtime's, or is for another platform, isn't run: the
/// runner has no compiler to fall back on.
#[test]
fn code_that_doesnt_fit_is_refused() {
    let exe = out_path("damaged");
    let mut p = payload(PROGRAM);
    p.code = b"not compiled code".to_vec();
    oxeon_standalone::write(&exe, Path::new(RUNNER), &p).unwrap();
    let (code, out, err) = run(&exe, &[]);
    assert_eq!(code, Some(101), "{err}");
    assert!(out.is_empty(), "{out}");
    assert!(
        err.starts_with("prog: its compiled code doesn't run here (")
            && err.contains("build it again with `oxeon build`"),
        "{err}"
    );
    std::fs::remove_file(exe).unwrap();
}

/// By itself, the runner says what it is (the marker `oxeon build` reads).
#[test]
fn a_runner_without_a_program() {
    let (code, out, err) = run(Path::new(RUNNER), &[]);
    assert_eq!(code, Some(2));
    assert!(out.is_empty());
    assert!(err.starts_with(oxeon_standalone::MARKER), "{err}");
    let bytes = std::fs::read(RUNNER).unwrap();
    assert_eq!(
        oxeon_standalone::runner_marker(&bytes),
        Some(oxeon_standalone::RunnerMarker {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            format: oxeon_standalone::VERSION,
            platform: Some(oxeon_standalone::platform()),
        })
    );
}
