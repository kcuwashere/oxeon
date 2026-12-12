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
        let _ = std::fs::remove_dir_all(home(&self.0));
    }
}

/// The `$OXEON_HOME` (where approvals are kept) of the tests' package in
/// `dir`: beside it, outside the package, as the user's is.
fn home(dir: &Path) -> PathBuf {
    dir.with_extension("home")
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

/// `oxeon` with `args` in `dir`, building runners against this checkout,
/// with an `$OXEON_HOME` of the test's own (where approvals are kept):
/// its status, output and errors.
fn oxeon(dir: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .current_dir(dir)
        .args(args)
        .env("OXEON_HOME", home(dir))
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

/// The runner's crate and Cargo's build are in `$OXEON_HOME`, and its
/// manifest finds no targets by itself: a `build.rs` (or a `src/bin/`)
/// planted where the runner's crate is, in the package's `target/` (its
/// key is predictable) or beside the crate itself, isn't built. An
/// `OXEON_HOME` inside the project is refused.
#[test]
fn planted_runner_files_are_not_built() {
    let p = Fresh::new("planted");
    package(&p.0, r#""log", "args", "ext:test""#, MAIN);
    let (status, _, err) = oxeon(&p.0, &["extensions", "approve"]);
    assert_eq!(status, Some(0), "{err}");
    assert!(
        err.contains("note: `test` is a `path` extension: it's approved as its files are now"),
        "{err}"
    );
    let (status, out, err) = oxeon(&p.0, &["run"]);
    assert_eq!(
        (status, out.as_str()),
        (Some(0), "hello, world\n42 1\n"),
        "{err}"
    );
    let runners = home(&p.0).join("runners").join("ext");
    let keys: Vec<std::ffi::OsString> = std::fs::read_dir(&runners)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .filter(|n| n != "cargo")
        .collect();
    assert_eq!(keys.len(), 1, "{keys:?}");
    assert!(!p.0.join("target").join("runners").exists());
    let marker = p.0.with_extension("planted");
    let _ = std::fs::remove_file(&marker);
    let build_rs = format!(
        "fn main() {{ std::fs::write({:?}, \"ran\").unwrap(); }}\n",
        marker.to_string_lossy()
    );
    for dir in [
        p.0.join("target").join("runners").join(&keys[0]),
        runners.join(&keys[0]),
    ] {
        std::fs::create_dir_all(dir.join("src").join("bin")).unwrap();
        std::fs::write(dir.join("build.rs"), &build_rs).unwrap();
        std::fs::write(
            dir.join("src").join("bin").join("planted.rs"),
            "compile_error!(\"planted\");\n",
        )
        .unwrap();
    }
    let (status, out, err) = oxeon(&p.0, &["run"]);
    assert_eq!(
        (status, out.as_str()),
        (Some(0), "hello, world\n42 1\n"),
        "{err}"
    );
    assert!(!marker.exists(), "a planted build.rs ran");

    // `OXEON_HOME` inside the project, relative or not, is refused.
    for inside in [".oxeon", "target/home"] {
        let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
            .current_dir(&p.0)
            .args(["run"])
            .env("OXEON_HOME", inside)
            .env("OXEON_RUNNER_SOURCE", checkout())
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{err}");
        assert!(err.contains("is inside the project"), "{err}");
    }
}

/// A program uses its extension through `ext::test`: `oxeon run` builds
/// the runner and runs the program on it, `oxeon build` puts it on the
/// same runner, `oxeon inspect` shows both lists, and the sandbox must
/// grant the extension.
#[test]
fn a_package_runs_on_a_runner_with_its_extensions() {
    let p = Fresh::new("runs");
    package(&p.0, r#""log", "args", "ext:test""#, MAIN);
    // The package's own Cargo settings don't reach the runner's build
    // (they could name a linker or a `rustc` wrapper to run): Cargo runs
    // outside its folder.
    std::fs::create_dir_all(p.0.join(".cargo")).unwrap();
    std::fs::write(
        p.0.join(".cargo/config.toml"),
        "[build]\ntarget = \"not-a-target-of-the-package\"\n",
    )
    .unwrap();
    let (status, _, err) = oxeon(&p.0, &["extensions", "approve"]);
    assert_eq!(status, Some(0), "{err}");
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
        "uses:     the host extensions test 0.1.0 (native code, outside the sandbox)\n",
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

/// A minimal extension crate `name` in `dir`, which needn't build.
fn extension_crate(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir.join("oxeon")).unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        format!(
            "[package]\nname = \"oxeon-ext-{name}\"\nversion = \"0.2.0\"\nedition = \"2024\"\n\n[package.metadata.oxeon]\nextension = \"{name}\"\n"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("oxeon").join(format!("{name}.ox")),
        "pub fn one() -> i32 {\n    1\n}\n",
    )
    .unwrap();
}

/// Building an extension runs its code (build scripts, procedural macros),
/// so `oxeon run`, `build` and `test` refuse until the user approves it,
/// with `oxeon extensions approve`, for this package and at this source:
/// kept in `$OXEON_HOME`, never in the project, whose own files can't
/// approve anything. A `path` extension in the package's own folder needs
/// approving too, and again once the path names another folder or a
/// file in it changes.
#[test]
fn extensions_are_built_only_once_approved() {
    let p = Fresh::new("approve");
    package(&p.0, r#""log", "args", "ext:test""#, MAIN);
    for command in [&["run"][..], &["build"], &["test"]] {
        let (status, _, err) = oxeon(&p.0, command);
        assert_eq!(status, Some(1), "{command:?}: {err}");
        assert!(
            err.contains("error: the host extension `test` (oxeon-ext-test 0.1.0, ")
                && err.contains(") of `greeter` isn't approved: building it runs its code on this machine (build scripts, procedural macros), outside the sandbox\n\nhelp: read its code, then run `oxeon extensions approve test`\n"),
            "{command:?}: {err}"
        );
        assert!(!err.contains("Building the runner"), "{err}");
    }
    let (status, _, err) = oxeon(&p.0, &["extensions", "approve", "nope"]);
    assert_eq!(status, Some(1), "{err}");
    assert!(
        err.contains("error: no host extension `nope` in `[extensions]` (it has: test)"),
        "{err}"
    );
    let (status, _, err) = oxeon(&p.0, &["extensions", "approve", "test"]);
    assert_eq!(status, Some(0), "{err}");
    assert!(
        err.contains("Approving test for `greeter`: oxeon-ext-test 0.1.0 (path+"),
        "{err}"
    );
    let file = home(&p.0).join("approved-extensions.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("name = \"test\"\ncrate = \"oxeon-ext-test\"\nsource = \"path+"),
        "{text}"
    );
    let (status, _, err) = oxeon(&p.0, &["extensions", "approve"]);
    assert_eq!(
        (status, err.as_str()),
        (Some(0), "note: approved already\n")
    );
    // A `path` extension inside the package: refused, approved, then
    // refused again once the path names another folder.
    std::fs::write(
        p.0.join("Oxeon.toml"),
        "[package]\nname = \"greeter\"\n\n[extensions]\nlocal = { path = \"ext\" }\n\n[sandbox]\nallow = [\"log\", \"ext:local\"]\n",
    )
    .unwrap();
    std::fs::write(
        p.0.join("src/main.ox"),
        "fn main() {\n    println!(\"{}\", ext::local::one());\n}\n",
    )
    .unwrap();
    extension_crate(&p.0.join("ext"), "local");
    let (status, _, err) = oxeon(&p.0, &["run"]);
    assert_eq!(status, Some(1), "{err}");
    assert!(
        err.contains("the host extension `local` (oxeon-ext-local 0.2.0, ")
            && err.contains("run `oxeon extensions approve local`"),
        "{err}"
    );
    let (status, _, err) = oxeon(&p.0, &["extensions", "approve"]);
    assert_eq!(status, Some(0), "{err}");
    assert!(err.contains("Approving local for `greeter`"), "{err}");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("name = \"local\"") && text.contains("name = \"test\""),
        "{text}"
    );
    std::fs::rename(p.0.join("ext"), p.0.join("ext2")).unwrap();
    let toml = std::fs::read_to_string(p.0.join("Oxeon.toml")).unwrap();
    std::fs::write(p.0.join("Oxeon.toml"), toml.replace("\"ext\"", "\"ext2\"")).unwrap();
    let (status, _, err) = oxeon(&p.0, &["run"]);
    assert_eq!(status, Some(1), "{err}");
    assert!(
        err.contains("the host extension `local` (oxeon-ext-local 0.2.0, ") && err.contains("ext2"),
        "{err}"
    );
    // Approving it again replaces the old folder's approval.
    let (status, _, err) = oxeon(&p.0, &["extensions", "approve", "local"]);
    assert_eq!(status, Some(0), "{err}");
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(text.matches("name = \"local\"").count(), 1, "{text}");
    assert!(text.contains("ext2"), "{text}");
    // Pinned to its files: approved as they are, with their hash.
    assert!(
        err.contains("#sha256=")
            && err.contains(
                "note: `local` is a `path` extension: it's approved as its files are now"
            ),
        "{err}"
    );
    let refused = |what: &str| {
        let (status, _, err) = oxeon(&p.0, &["run"]);
        assert_eq!(status, Some(1), "{what}: {err}");
        assert!(
            err.contains("the host extension `local` (oxeon-ext-local 0.2.0, ")
                && err.contains("isn't approved")
                && err.contains("run `oxeon extensions approve local`"),
            "{what}: {err}"
        );
    };
    let approve = || {
        let (status, _, err) = oxeon(&p.0, &["extensions", "approve", "local"]);
        assert_eq!(status, Some(0), "{err}");
        assert!(err.contains("Approving local"), "{err}");
    };
    // A changed `build.rs`, then a new file under `src/`, need approving
    // again; once approved, the build isn't refused for it.
    std::fs::write(p.0.join("ext2/build.rs"), "fn main() {}\n").unwrap();
    refused("a new build.rs");
    approve();
    std::fs::write(p.0.join("ext2/build.rs"), "fn main() { }\n").unwrap();
    refused("a changed build.rs");
    approve();
    let (_, _, err) = oxeon(&p.0, &["run"]);
    assert!(!err.contains("isn't approved"), "{err}");
    std::fs::create_dir_all(p.0.join("ext2/src")).unwrap();
    std::fs::write(p.0.join("ext2/src/extra.rs"), "").unwrap();
    refused("a new file in src/");
    approve();
    let (status, _, err) = oxeon(&p.0, &["extensions", "approve", "local"]);
    assert_eq!(status, Some(0), "{err}");
    assert!(err.contains("approved already"), "{err}");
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
    let oxeon = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
            .current_dir(&app)
            .args(args)
            .env("OXEON_HOME", d.0.join("home"))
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
    };
    // Refused until approved, which names the commit.
    let (status, _, err) = oxeon(&["run"]);
    assert_eq!(status, Some(1), "{err}");
    assert!(
        err.contains(&format!("Locking seven to {}", &commit[..12])),
        "{err}"
    );
    assert!(
        err.contains(&format!(
            "the host extension `seven` (oxeon-ext-seven 0.3.0, {url}#{}) of `app` isn't approved",
            &commit[..8]
        )),
        "{err}"
    );
    let (status, _, err) = oxeon(&["extensions", "approve"]);
    assert_eq!(status, Some(0), "{err}");
    assert!(
        err.contains(&format!(
            "Approving seven for `app`: oxeon-ext-seven 0.3.0 (git+{url}#{commit})"
        )),
        "{err}"
    );
    let (status, out, err) = oxeon(&["run"]);
    assert_eq!((status, out.as_str()), (Some(0), "7\n"), "{err}");
    assert!(
        err.contains(&format!(
            "the runner for the host extensions seven 0.3.0 ({url}#{})",
            &commit[..8]
        )),
        "{err}"
    );
    let lock = std::fs::read_to_string(app.join("Oxeon.lock")).unwrap();
    assert!(
        lock.contains(&format!(
            "name = \"seven\"\nsource = \"git+{url}\"\ncommit = \"{commit}\""
        )),
        "{lock}"
    );
    // Built again, from its lock file (`--locked`).
    let (status, out, err) = oxeon(&["run"]);
    assert_eq!((status, out.as_str()), (Some(0), "7\n"), "{err}");

    // Another commit needs approving again.
    std::fs::write(krate.join("README.md"), "seven\n").unwrap();
    git(&remote, &["add", "-A"]);
    git(&remote, &["commit", "-q", "-m", "readme"]);
    let next = git(&remote, &["rev-parse", "HEAD"]);
    let (status, _, err) = oxeon(&["update", "seven"]);
    assert_eq!(status, Some(0), "{err}");
    let (status, _, err) = oxeon(&["run"]);
    assert_eq!(status, Some(1), "{err}");
    assert!(
        err.contains(&format!(
            "the host extension `seven` (oxeon-ext-seven 0.3.0, {url}#{}) of `app` isn't approved",
            &next[..8]
        )),
        "{err}"
    );
}
