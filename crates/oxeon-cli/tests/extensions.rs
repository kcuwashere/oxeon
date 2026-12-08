//! Host extensions in packages (docs/PROGRAMS.md, section 7, step 4):
//! `[extensions]`, `ext::<name>`, the `ext:<name>` grant, and the runner
//! `oxeon` builds with Cargo for a package's extensions, which `oxeon run`
//! and `oxeon build` put its program on. The extension is
//! `crates/oxeon-ext-test`, and runners are built against this checkout
//! (`OXEON_RUNNER_SOURCE`), with the `dev` profile, in a folder the test
//! runs share.

use std::path::{Path, PathBuf};
use std::process::Command;

struct Fresh(PathBuf);

impl Fresh {
    fn new(name: &str) -> Fresh {
        let dir = std::env::temp_dir().join(format!("oxeon-ext-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        Fresh(dir)
    }
}

impl Drop for Fresh {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// This checkout.
fn checkout() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The test extension's crate, as `Oxeon.toml` names it.
fn test_extension() -> String {
    let dir = checkout().join("crates/oxeon-ext-test");
    let dir = std::fs::canonicalize(dir).unwrap();
    toml_str(&dir.to_string_lossy())
}

fn toml_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\"))
}

/// A package `greeter` whose `[sandbox]` allows `allow`.
fn package(dir: &Path, allow: &str, main: &str) {
    std::fs::write(
        dir.join("Oxeon.toml"),
        format!(
            "[package]\nname = \"greeter\"\nversion = \"0.1.0\"\n\n[extensions]\ntest = {{ path = {} }}\n\n[sandbox]\nallow = [{allow}]\n",
            test_extension()
        ),
    )
    .unwrap();
    std::fs::write(dir.join("src/main.ox"), main).unwrap();
}

const MAIN: &str = r#"use ext::test;

fn main() {
    let name = std::env::args().nth(1).unwrap_or("world".to_string());
    println!("{}", test::hello(&name));
    println!("{} {}", test::sum(40, 2), test::next());
}
"#;

/// `oxeon` with `args` in `dir`, building runners against this checkout:
/// its status, output and errors.
fn oxeon(dir: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .current_dir(dir)
        .args(args)
        .env("OXEON_RUNNER_SOURCE", checkout())
        .env("OXEON_RUNNER_PROFILE", "dev")
        .env(
            "OXEON_RUNNER_TARGET_DIR",
            Path::new(env!("CARGO_TARGET_TMPDIR")).join("ext-runners"),
        )
        .output()
        .expect("oxeon runs");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// A program uses its extension through `ext::test`: `oxeon run` builds
/// the runner and runs the program on it, `oxeon build` puts it on the
/// same runner, `oxeon inspect` shows both lists, and the sandbox must
/// grant the extension.
#[test]
fn a_package_runs_on_a_runner_with_its_extensions() {
    let p = Fresh::new("runs");
    package(&p.0, r#""log", "args", "ext:test""#, MAIN);
    let (status, out, err) = oxeon(&p.0, &["run", "--", "Ada"]);
    assert_eq!(
        (status, out.as_str()),
        (Some(0), "hello, Ada\n42 1\n"),
        "{err}"
    );
    assert!(
        err.contains("Building the runner for the host extensions test 0.1.0"),
        "{err}"
    );

    let (status, _, err) = oxeon(&p.0, &["build"]);
    assert_eq!(status, Some(0), "{err}");
    let exe =
        p.0.join(format!("target/greeter{}", std::env::consts::EXE_SUFFIX));
    let out = Command::new(&exe).arg("Grace").output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "hello, Grace\n42 1\n",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (status, out, err) = oxeon(&p.0, &["inspect", &exe.to_string_lossy()]);
    assert_eq!(status, Some(0), "{err}");
    for line in [
        "with the host extensions test 0.1.0\n",
        "uses:     the host extensions test 0.1.0\n",
        "allow:  log, args, ext:test\n",
    ] {
        assert!(out.contains(line), "{line:?} in {out}");
    }

    // `oxeon test`: a test executable on the same runner, run as `cargo
    // test` runs a test binary, with the filter and the options.
    let tests = format!(
        "{MAIN}\n#[cfg(test)]\nmod tests {{\n    use ext::test;\n\n    #[test]\n    fn greets() {{\n        assert_eq!(test::hello(\"Ada\"), \"hello, Ada\");\n    }}\n\n    #[test]\n    fn counts() {{\n        assert_eq!(test::next(), 1);\n    }}\n\n    #[test]\n    #[should_panic(expected = \"hello, Grace\")]\n    fn panics() {{\n        panic!(\"{{}}\", test::hello(\"Grace\"));\n    }}\n\n    #[test]\n    #[ignore]\n    fn wrong() {{\n        assert_eq!(test::sum(1, 1), 3);\n    }}\n}}\n"
    );
    package(&p.0, r#""log", "args", "ext:test""#, &tests);
    let (status, out, err) = oxeon(&p.0, &["test"]);
    assert_eq!(status, Some(0), "{out}{err}");
    for line in [
        "running 4 tests\n",
        "test tests::counts ... ok\n",
        "test tests::panics - should panic ... ok\n",
        "test tests::greets ... ok\n",
        "test tests::wrong ... ignored\n",
        "test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out;",
    ] {
        assert!(out.contains(line), "{line:?} in {out}");
    }
    assert!(
        err.replace('\\', "/").contains("Running src/main.ox"),
        "{err}"
    );
    let (status, out, err) = oxeon(&p.0, &["test", "greets"]);
    assert_eq!(status, Some(0), "{err}");
    assert!(
        out.contains("test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out;"),
        "{out}"
    );
    let (status, out, err) = oxeon(&p.0, &["test", "--", "--ignored"]);
    assert_eq!(status, Some(101), "{err}");
    assert!(out.contains("test tests::wrong ... FAILED\n"), "{out}");
    assert!(out.contains("assertion `left == right` failed"), "{out}");
    let exe = p.0.join(format!(
        "target/test/greeter{}",
        std::env::consts::EXE_SUFFIX
    ));
    let (_, out, err) = oxeon(&p.0, &["inspect", &exe.to_string_lossy()]);
    assert!(
        out.replace('\\', "/")
            .contains("tests:    4 tests of src/main.ox (a test executable)\n"),
        "{out}{err}"
    );

    // Not granted: refused before it runs, by the runner.
    package(&p.0, r#""log", "args""#, MAIN);
    let (status, _, err) = oxeon(&p.0, &["run"]);
    assert_eq!(status, Some(101), "{err}");
    assert!(
        err.contains("`ext:test`, which it needs for the host extension `test`"),
        "{err}"
    );

    // `oxeon check` sees the extension's API, and needs no runner.
    package(
        &p.0,
        r#""log", "ext:test""#,
        "use ext::test;\n\nfn main() {\n    let _ = test::sum(\"1\", 2);\n}\n",
    );
    let (status, _, err) = oxeon(&p.0, &["check"]);
    assert_eq!(status, Some(1), "{err}");
    assert!(
        err.contains("mismatched types") && err.replace('\\', "/").contains("src/main.ox:4:"),
        "{err}"
    );
    assert!(!err.contains("Building the runner"), "{err}");
}

/// What's wrong is said before anything is built: a grant of an extension
/// the package doesn't name, an extension from crates.io, a crate that
/// isn't an extension, and a dependency's extensions.
#[test]
fn extensions_are_checked_before_building() {
    let p = Fresh::new("checked");
    package(&p.0, r#""log", "ext:test", "ext:nope""#, MAIN);
    let (status, _, err) = oxeon(&p.0, &["run"]);
    assert_eq!(status, Some(1), "{err}");
    assert!(
        err.contains(
            "`ext:nope` grants the host extension `nope`, which `[extensions]` doesn't name"
        ),
        "{err}"
    );
    assert!(!err.contains("Building the runner"), "{err}");

    std::fs::write(
        p.0.join("Oxeon.toml"),
        "[package]\nname = \"greeter\"\n\n[extensions]\ntest = \"0.1\"\n",
    )
    .unwrap();
    let (status, _, err) = oxeon(&p.0, &["check"]);
    assert_eq!(status, Some(1), "{err}");
    assert!(
        err.contains("extension `test`: extensions from crates.io aren't supported yet"),
        "{err}"
    );

    // A dependency's extensions: not yet.
    let lib = p.0.join("lib");
    std::fs::create_dir_all(lib.join("src")).unwrap();
    std::fs::write(
        lib.join("Oxeon.toml"),
        format!(
            "[package]\nname = \"lib\"\n\n[extensions]\ntest = {{ path = {} }}\n",
            test_extension()
        ),
    )
    .unwrap();
    std::fs::write(lib.join("src/lib.ox"), "pub fn f() {}\n").unwrap();
    std::fs::write(
        p.0.join("Oxeon.toml"),
        "[package]\nname = \"greeter\"\n\n[dependencies]\nlib = { path = \"lib\" }\n",
    )
    .unwrap();
    std::fs::write(p.0.join("src/main.ox"), "fn main() {\n    lib::f();\n}\n").unwrap();
    let (status, _, err) = oxeon(&p.0, &["check"]);
    assert_eq!(status, Some(1), "{err}");
    assert!(
        err.contains(
            "`lib` uses host extensions (`[extensions]`), which a dependency can't do yet"
        ),
        "{err}"
    );

    let host = std::fs::canonicalize(checkout().join("crates/oxeon-host")).unwrap();
    std::fs::write(
        p.0.join("Oxeon.toml"),
        format!(
            "[package]\nname = \"greeter\"\n\n[extensions]\nhost = {{ path = {} }}\n",
            toml_str(&host.to_string_lossy())
        ),
    )
    .unwrap();
    let (status, _, err) = oxeon(&p.0, &["check"]);
    assert_eq!(status, Some(1), "{err}");
    assert!(
        err.contains("`oxeon-host` isn't a host extension: its `Cargo.toml` has no `[package.metadata.oxeon] extension = \"host\"`"),
        "{err}"
    );
}

/// Runs `git ARGS` in `dir` (as a test's author), and what it printed.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// `path` as a `file://` URL.
fn file_url(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    if text.starts_with('/') {
        format!("file://{text}")
    } else {
        format!("file:///{text}")
    }
}

/// An extension of its own, `seven`, in a crate of a Cargo workspace.
const SEVEN_RS: &str = r#"use oxeon_host::{ExtFunction, Extension, Memory, State, Val};

pub fn extension() -> Seven {
    Seven
}

pub struct Seven;

fn seven(_: &mut State, _: &mut dyn Memory, _: &[u64]) -> Result<u64, String> {
    Ok(7)
}

impl Extension for Seven {
    fn name(&self) -> &'static str {
        "seven"
    }
    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }
    fn source(&self) -> &'static str {
        include_str!("../oxeon/seven.ox")
    }
    fn functions(&self) -> &'static [ExtFunction] {
        &[ExtFunction {
            name: "seven",
            params: &[],
            results: &[Val::I32],
            call: seven,
        }]
    }
    fn state(&self, _: &oxeon_host::Sandbox) -> State {
        Box::new(())
    }
}
"#;

/// An extension from git: found in its repository by its name, its
/// version from its workspace, locked in `Oxeon.lock`, and built from the
/// commit `oxeon` read.
#[test]
fn an_extension_from_git() {
    if Command::new("git").arg("--version").output().is_err() {
        eprintln!("note: git isn't installed: extensions from git aren't tested");
        return;
    }
    let d = Fresh::new("git");
    let remote = d.0.join("remote");
    let krate = remote.join("crates/seven");
    std::fs::create_dir_all(krate.join("src")).unwrap();
    std::fs::create_dir_all(krate.join("oxeon")).unwrap();
    std::fs::write(
        remote.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/*\"]\nresolver = \"3\"\n\n[workspace.package]\nversion = \"0.3.0\"\n",
    )
    .unwrap();
    let host = std::fs::canonicalize(checkout().join("crates/oxeon-host")).unwrap();
    std::fs::write(
        krate.join("Cargo.toml"),
        format!(
            "[package]\nname = \"oxeon-ext-seven\"\nversion.workspace = true\nedition = \"2024\"\n\n[package.metadata.oxeon]\nextension = \"seven\"\n\n[dependencies]\noxeon-host = {{ path = {} }}\n",
            toml_str(&host.to_string_lossy())
        ),
    )
    .unwrap();
    std::fs::write(krate.join("src/lib.rs"), SEVEN_RS).unwrap();
    std::fs::write(
        krate.join("oxeon/seven.ox"),
        "#[ext = \"seven\"]\nfn seven() -> i32;\n\npub fn number() -> i32 {\n    seven()\n}\n",
    )
    .unwrap();
    git(&remote, &["init", "-q", "-b", "main"]);
    git(&remote, &["add", "-A"]);
    git(&remote, &["commit", "-q", "-m", "seven"]);
    let commit = git(&remote, &["rev-parse", "HEAD"]);
    let url = file_url(&remote);

    let app = d.0.join("app");
    std::fs::create_dir_all(app.join("src")).unwrap();
    std::fs::write(
        app.join("Oxeon.toml"),
        format!(
            "[package]\nname = \"app\"\n\n[extensions]\nseven = {{ git = \"{url}\" }}\n\n[sandbox]\nallow = [\"log\", \"ext:seven\"]\n"
        ),
    )
    .unwrap();
    std::fs::write(
        app.join("src/main.ox"),
        "fn main() {\n    println!(\"{}\", ext::seven::number());\n}\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .current_dir(&app)
        .arg("run")
        .env("OXEON_HOME", d.0.join("home"))
        .env("OXEON_RUNNER_SOURCE", checkout())
        .env("OXEON_RUNNER_PROFILE", "dev")
        .env(
            "OXEON_RUNNER_TARGET_DIR",
            Path::new(env!("CARGO_TARGET_TMPDIR")).join("ext-runners"),
        )
        .output()
        .expect("oxeon runs");
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "7\n", "{err}");
    assert!(
        err.contains(&format!("Locking seven to {}", &commit[..12])),
        "{err}"
    );
    assert!(
        err.contains("the runner for the host extensions seven 0.3.0"),
        "{err}"
    );
    let lock = std::fs::read_to_string(app.join("Oxeon.lock")).unwrap();
    assert!(
        lock.contains(&format!(
            "name = \"seven\"\nsource = \"git+{url}\"\ncommit = \"{commit}\""
        )),
        "{lock}"
    );
}
