//! `oxeon test`: `#[test]` functions, each run in an instance of its own in
//! the sandbox and reported as `cargo test` reports them; `#[cfg(test)]`
//! items only in tests.

use std::path::{Path, PathBuf};
use std::process::Command;

struct Fresh(PathBuf);

impl Fresh {
    fn new(name: &str) -> Fresh {
        let dir = std::env::temp_dir().join(format!("oxeon-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Fresh(dir)
    }
}

impl Drop for Fresh {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// `oxeon` with `args` in `dir`: its status, output and errors.
fn oxeon(dir: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("oxeon runs");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The report without its timing (`finished in 0.01s`).
fn untimed(out: &str) -> String {
    out.lines()
        .map(|l| match l.find("; finished in ") {
            Some(at) => &l[..at],
            None => l,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

const FILE: &str = r#"pub fn add(a: i32, b: i32) -> i32 {
    a + b
}

fn main() {
    println!("{}", add(1, 2));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds() {
        println!("not shown: it passes");
        assert_eq!(add(2, 2), 4);
    }

    #[test]
    fn fails() {
        println!("shown: it fails");
        assert_eq!(add(2, 2), 5);
    }

    #[test]
    #[should_panic(expected = "boom")]
    fn panics() {
        panic!("boom here");
    }

    #[test]
    #[should_panic(expected = "other")]
    fn panics_wrong() {
        panic!("boom");
    }

    #[test]
    #[should_panic]
    fn does_not_panic() {}

    #[test]
    #[ignore = "slow"]
    fn slow() {
        loop {}
    }

    #[test]
    fn errs() -> Result<(), String> {
        Err(String::from("bad"))
    }

    #[test]
    fn oks() -> Result<(), String> {
        Ok(())
    }
}
"#;

/// Every kind of test, in a file: passing, failing (with what it printed),
/// `should_panic` with and without the message expected, ignored, and
/// returning `Result`. Any failure makes the status 101.
#[test]
fn a_files_tests() {
    let d = Fresh::new("file");
    write(&d.0.join("lib.ox"), FILE);
    let (code, out, err) = oxeon(&d.0, &["test", "lib.ox"]);
    assert_eq!(code, Some(101), "{err}");
    assert_eq!(
        untimed(&out),
        r#"
running 8 tests
test tests::adds ... ok
test tests::does_not_panic - should panic ... FAILED
test tests::errs ... FAILED
test tests::fails ... FAILED
test tests::oks ... ok
test tests::panics - should panic ... ok
test tests::panics_wrong - should panic ... FAILED
test tests::slow ... ignored, slow

failures:

---- tests::does_not_panic stdout ----
note: test did not panic as expected

---- tests::errs stdout ----
Error: "bad"

---- tests::fails stdout ----
shown: it fails
panicked at lib.ox:22:9: assertion `left == right` failed
  left: 4
 right: 5

---- tests::panics_wrong stdout ----
panicked at lib.ox:34:9: boom
note: panic did not contain expected string
      panic message: "boom"
 expected substring: "other"

failures:
    tests::does_not_panic
    tests::errs
    tests::fails
    tests::panics_wrong

test result: FAILED. 3 passed; 4 failed; 1 ignored; 0 measured; 0 filtered out
"#
    );
    assert!(err.contains("Running lib.ox"), "{err}");
    // A filter, and `--exact` (on the whole path).
    let (code, out, _) = oxeon(&d.0, &["test", "lib.ox", "oks"]);
    assert_eq!(code, Some(0));
    assert!(out.contains("test tests::oks ... ok"), "{out}");
    assert!(
        out.contains("1 passed; 0 failed; 0 ignored; 0 measured; 7 filtered out"),
        "{out}"
    );
    let (_, out, _) = oxeon(&d.0, &["test", "lib.ox", "tests::adds", "--exact"]);
    assert!(out.contains("running 1 test\n"), "{out}");
    // The ignored test, alone: each test has its own fuel.
    let (code, out, _) = oxeon(&d.0, &["test", "lib.ox", "--ignored", "--fuel", "100000"]);
    assert_eq!(code, Some(101));
    assert!(out.contains("test tests::slow ... FAILED"), "{out}");
    assert!(out.contains("fuel"), "{out}");
    // Outside tests, `cfg(test)` is left out.
    let (code, out, err) = oxeon(&d.0, &["run", "lib.ox"]);
    assert_eq!((code, out.as_str()), (Some(0), "3\n"), "{err}");
}

/// A workspace: a library's tests and a program's, with a dependency (whose
/// own tests don't run) and the package's sandbox; a filter and
/// `--include-ignored` apply to all of them; `-p` picks a package.
#[test]
fn a_workspaces_tests() {
    let d = Fresh::new("workspace");
    write(
        &d.0.join("Oxeon.toml"),
        "[workspace]\nmembers = [\"app\", \"shapes\"]\n",
    );
    write(
        &d.0.join("shapes/Oxeon.toml"),
        "[package]\nname = \"shapes\"\n",
    );
    write(
        &d.0.join("shapes/src/lib.ox"),
        "pub fn square(n: i32) -> i32 {\n    n * n\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn squares() {\n        assert_eq!(super::square(3), 9);\n    }\n\n    #[test]\n    #[ignore]\n    fn later() {}\n}\n",
    );
    write(
        &d.0.join("app/Oxeon.toml"),
        "[package]\nname = \"app\"\n\n[dependencies]\nshapes = { path = \"../shapes\" }\n\n[sandbox]\nfs = { read = [\"data\"] }\n",
    );
    write(&d.0.join("app/data/n.txt"), "4\n");
    write(
        &d.0.join("app/src/main.ox"),
        "use shapes::square;\n\nfn read_n() -> i32 {\n    std::fs::read_to_string(\"data/n.txt\").unwrap().trim().parse().unwrap()\n}\n\nfn main() {\n    println!(\"{}\", square(read_n()));\n}\n\n#[test]\nfn reads_its_data() {\n    assert_eq!(square(read_n()), 16);\n}\n\n#[test]\nfn outside_its_sandbox() {\n    assert!(std::fs::read_to_string(\"../shapes/Oxeon.toml\").is_err());\n}\n",
    );
    let (code, out, err) = oxeon(&d.0, &["test"]);
    assert_eq!(code, Some(0), "{out}{err}");
    let out = untimed(&out);
    assert!(
        out.contains(
            "running 2 tests\ntest outside_its_sandbox ... ok\ntest reads_its_data ... ok\n"
        ),
        "{out}"
    );
    assert!(
        out.contains(
            "running 2 tests\ntest tests::later ... ignored\ntest tests::squares ... ok\n"
        ),
        "{out}"
    );
    assert_eq!(out.matches("test result: ok.").count(), 2, "{out}");
    assert!(
        err.contains("Running app/src/main.ox") || err.contains("Running app\\src\\main.ox"),
        "{err}"
    );
    let (code, out, _) = oxeon(&d.0, &["test", "-p", "shapes", "--include-ignored"]);
    assert_eq!(code, Some(0));
    assert_eq!(out.matches("running").count(), 1, "{out}");
    assert!(out.contains("test tests::later ... ok"), "{out}");
    let (_, out, _) = oxeon(&d.0, &["test", "reads"]);
    assert!(
        out.contains("1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out"),
        "{out}"
    );
    assert!(
        out.contains("0 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out"),
        "{out}"
    );
}

/// `#[cfg(test)]` code is only compiled for tests: code there that
/// wouldn't compile doesn't stop `run` or `build` (`check` checks it, as
/// `cargo check --all-targets`), and a test that takes arguments is an
/// error.
#[test]
fn cfg_test_is_left_out_elsewhere() {
    let d = Fresh::new("cfg");
    write(&d.0.join("Oxeon.toml"), "[package]\nname = \"app\"\n");
    write(
        &d.0.join("src/main.ox"),
        "fn main() {\n    println!(\"hi\");\n}\n\n#[cfg(test)]\nfn helper() -> i32 {\n    not_defined()\n}\n\n#[test]\nfn t(x: i32) {}\n",
    );
    let (code, out, err) = oxeon(&d.0, &["run"]);
    assert_eq!((code, out.as_str()), (Some(0), "hi\n"), "{err}");
    // `check` checks the tests' code too, and `test` compiles it: each
    // finds both mistakes (a bad test doesn't hide the other).
    for command in ["check", "test"] {
        let (code, _, err) = oxeon(&d.0, &[command]);
        assert_eq!(code, Some(1), "{command}: {err}");
        assert!(
            err.contains("functions used as tests can't have any arguments")
                && err.contains("not_defined"),
            "{command}: {err}"
        );
    }
    // Fixed, the test's code is compiled: what's wrong there is found.
    write(
        &d.0.join("src/main.ox"),
        "fn main() {}\n\n#[cfg(test)]\nfn helper() -> i32 {\n    not_defined()\n}\n\n#[test]\nfn t() {}\n",
    );
    let (code, _, err) = oxeon(&d.0, &["test"]);
    assert_eq!(code, Some(1));
    assert!(err.contains("not_defined"), "{err}");
}

/// A package's program is tested with its library as a dependency, as
/// Cargo builds it: without the library's `#[cfg(test)]` items. A library
/// test that doesn't compile is noted once, for the library's own tests,
/// not again under the dependency's inner name.
#[test]
fn a_librarys_tests_are_noted_once() {
    let d = Fresh::new("noted-once");
    write(
        &d.0.join("Oxeon.toml"),
        "[package]\nname = \"twice\"\nversion = \"0.1.0\"\n",
    );
    write(
        &d.0.join("src/lib.ox"),
        "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds() {\n        assert_eq!(super::add(1, 2), 3);\n    }\n\n    #[test]\n    fn not_compiled() {\n        let v: Vec<i32> = vec![1];\n        assert!(std::panic::catch_unwind(|| v.len()).is_ok());\n        let big = [0u8; 3_000_000_000];\n        assert_eq!(big.len(), 3_000_000_000);\n    }\n}\n",
    );
    write(
        &d.0.join("src/main.ox"),
        "fn main() {\n    println!(\"{}\", twice::add(1, 2));\n}\n\n#[test]\nfn runs() {\n    assert_eq!(twice::add(2, 2), 4);\n}\n",
    );
    let (_, out, err) = oxeon(&d.0, &["test"]);
    assert_eq!(
        err.matches("isn't compiled to WebAssembly yet").count(),
        1,
        "{err}"
    );
    assert!(!err.contains("__oxeon"), "{err}");
    assert!(out.contains("test tests::adds ... ok"), "{out}");
    assert!(out.contains("test runs ... ok"), "{out}");
}

/// `oxeon check` checks the `#[cfg(test)]` code and the tests too, as
/// `cargo check --all-targets` would: a file's, and a package's. A test
/// that can't be one doesn't hide the other errors.
#[test]
fn check_checks_the_tests() {
    let d = Fresh::new("check-tests");
    let src = "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\nfn main() {\n    println!(\"{}\", add(1, 2));\n}\n\n#[test]\nfn takes_one(x: i32) {\n    assert_eq!(add(x, 1), 2);\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn wrong() {\n        let s: String = super::add(1, 2);\n    }\n}\n";
    write(&d.0.join("file.ox"), src);
    let (code, _, err) = oxeon(&d.0, &["check", "file.ox"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("functions used as tests can't have any arguments"),
        "{err}"
    );
    assert!(
        err.contains("mismatched types: expected `String`, found `i32`"),
        "{err}"
    );
    let pkg = d.0.join("pkg");
    write(
        &pkg.join("Oxeon.toml"),
        "[package]\nname = \"pkg\"\nversion = \"0.1.0\"\n",
    );
    write(&pkg.join("src/main.ox"), src);
    let (code, _, err) = oxeon(&pkg, &["check"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("mismatched types: expected `String`, found `i32`"),
        "{err}"
    );
    // Without the tests' mistakes, it's fine.
    write(
        &pkg.join("src/main.ox"),
        "fn main() {}\n\n#[test]\nfn fine() {}\n",
    );
    let (code, _, err) = oxeon(&pkg, &["check"]);
    assert_eq!(code, Some(0), "{err}");
}
