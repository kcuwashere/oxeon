//! Packages and workspaces: `oxeon new`, `init`, and `check`, `build`,
//! `run` and `fmt` without a file.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A fresh, empty folder, removed when the test is done (built
/// executables make each one large).
fn fresh(name: &str) -> Fresh {
    let dir = std::env::temp_dir().join(format!("oxeon-packages-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Fresh(dir)
}

struct Fresh(PathBuf);

impl std::ops::Deref for Fresh {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for Fresh {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `oxeon ARGS` in `dir`: success, stdout, stderr.
fn oxeon(dir: &Path, args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .current_dir(dir)
        .args(args)
        .env("NO_COLOR", "1")
        .output()
        .expect("oxeon runs");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn new_makes_a_package_that_runs() {
    let d = fresh("new");
    let (ok, _, err) = oxeon(&d, &["new", "hello-world"]);
    assert!(ok, "{err}");
    let pkg = d.join("hello-world");
    assert_eq!(
        std::fs::read_to_string(pkg.join("Oxeon.toml")).unwrap(),
        "[package]\nname = \"hello-world\"\nversion = \"0.1.0\"\n\n[dependencies]\n"
    );
    assert!(pkg.join("src/main.ox").is_file());
    assert_eq!(
        std::fs::read_to_string(pkg.join(".gitignore")).unwrap(),
        "/target\n"
    );
    // From the package, or a folder inside it.
    let (ok, out, err) = oxeon(&pkg.join("src"), &["run"]);
    assert!(ok, "{err}");
    assert_eq!(out, "Hello, world!\n");
    let (ok, _, err) = oxeon(&pkg, &["build", "--wasm"]);
    assert!(ok, "{err}");
    assert!(pkg.join("target/hello-world.wasm").is_file());
    // A folder that exists isn't overwritten.
    let (ok, _, err) = oxeon(&d, &["new", "hello-world"]);
    assert!(!ok);
    assert!(err.contains("already exists"), "{err}");
    // Names are checked.
    let (ok, _, err) = oxeon(&d, &["new", "2d"]);
    assert!(!ok);
    assert!(err.contains("isn't a valid package name"), "{err}");
}

#[test]
fn init_keeps_existing_code() {
    let d = fresh("init");
    write(
        &d.join("src/main.ox"),
        "fn main() {\n    println!(\"mine\");\n}\n",
    );
    let (ok, _, err) = oxeon(&d, &["init", "--name", "mine"]);
    assert!(ok, "{err}");
    let (ok, out, err) = oxeon(&d, &["run"]);
    assert!(ok, "{err}");
    assert_eq!(out, "mine\n");
    let (ok, _, err) = oxeon(&d, &["init"]);
    assert!(!ok);
    assert!(err.contains("already has an `Oxeon.toml`"), "{err}");
}

/// A workspace: `app` (a program using `shapes`), `shapes` (a library with
/// a module), and `tool` (another program).
fn workspace(name: &str) -> Fresh {
    let d = fresh(name);
    write(
        &d.join("Oxeon.toml"),
        "[workspace]\nmembers = [\"crates/*\"]\n\n[sandbox]\nfuel = 100000\n",
    );
    write(
        &d.join("crates/app/Oxeon.toml"),
        "[package]\nname = \"app\"\n\n[dependencies]\nshapes = { path = \"../shapes\" }\n",
    );
    write(
        &d.join("crates/app/src/main.ox"),
        "use shapes::area;\n\nfn main() {\n    println!(\"{}\", area::square(4));\n}\n",
    );
    write(
        &d.join("crates/shapes/Oxeon.toml"),
        "[package]\nname = \"shapes\"\n",
    );
    write(&d.join("crates/shapes/src/lib.ox"), "pub mod area;\n");
    write(
        &d.join("crates/shapes/src/area.ox"),
        "pub fn square(side: i32) -> i32 {\n    side * side\n}\n",
    );
    write(
        &d.join("crates/tool/Oxeon.toml"),
        "[package]\nname = \"tool\"\n",
    );
    write(
        &d.join("crates/tool/src/main.ox"),
        "fn main() {\n    println!(\"tool\");\n}\n",
    );
    d
}

#[test]
fn workspaces() {
    let d = workspace("ws");
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(ok, "{err}");
    // Two programs: `run` needs `-p`, or a member's folder.
    let (ok, _, err) = oxeon(&d, &["run"]);
    assert!(!ok);
    assert!(err.contains("Choose one with `-p`: app, tool"), "{err}");
    let (ok, out, err) = oxeon(&d, &["run", "-p", "app"]);
    assert!(ok, "{err}");
    assert_eq!(out, "16\n");
    let (ok, out, err) = oxeon(&d.join("crates/tool"), &["run"]);
    assert!(ok, "{err}");
    assert_eq!(out, "tool\n");
    // One `target` folder, in the workspace.
    let (ok, _, err) = oxeon(&d, &["build", "--wasm"]);
    assert!(ok, "{err}");
    assert!(d.join("target/app.wasm").is_file());
    assert!(d.join("target/tool.wasm").is_file());
    // The workspace's `[sandbox]` applies to its members.
    let (ok, _, err) = oxeon(&d, &["run", "-p", "app", "--stats"]);
    assert!(ok, "{err}");
    assert!(err.contains("fuel: 100000;"), "{err}");
}

#[test]
fn a_library_with_errors_is_reported_once() {
    let d = workspace("errors");
    write(
        &d.join("crates/shapes/src/area.ox"),
        "pub fn square(side: i32) -> i32 {\n    side * sid\n}\n",
    );
    let (ok, _, err) = oxeon(&d, &["build", "--wasm"]);
    assert!(!ok);
    assert_eq!(err.matches("cannot find value `sid`").count(), 1, "{err}");
    let at = ["crates", "shapes", "src", "area.ox:2:12"].join(std::path::MAIN_SEPARATOR_STR);
    assert!(err.contains(&format!("--> {at}")), "{err}");
    assert!(err.contains("Skipping app (`shapes` has errors)"), "{err}");
    // `tool` doesn't use it.
    assert!(d.join("target/tool.wasm").is_file());
}

#[test]
fn fmt_formats_the_packages_files() {
    let d = workspace("fmt");
    write(
        &d.join("crates/shapes/src/area.ox"),
        "pub fn square(side:i32)->i32{side*side}\n",
    );
    let (ok, out, _) = oxeon(&d, &["fmt", "--check"]);
    assert!(!ok);
    // `crates/shapes/src/area.ox`, with the platform's separators.
    assert_eq!(
        Path::new(out.trim()),
        Path::new("crates/shapes/src/area.ox")
    );
    let (ok, _, err) = oxeon(&d, &["fmt"]);
    assert!(ok, "{err}");
    assert_eq!(
        std::fs::read_to_string(d.join("crates/shapes/src/area.ox")).unwrap(),
        "pub fn square(side: i32) -> i32 {\n    side * side\n}\n"
    );
}

#[test]
fn problems_with_the_manifest() {
    let d = fresh("manifest");
    write(
        &d.join("Oxeon.toml"),
        "[package]\nname = \"x\"\n[dependencies]\nfoo = \"1.0\"\n",
    );
    write(&d.join("src/main.ox"), "fn main() {}\n");
    let (ok, _, err) = oxeon(&d, &["build"]);
    assert!(!ok);
    assert!(
        err.contains(
            "Oxeon.toml: dependency `foo`: dependencies from a registry aren't supported yet"
        ),
        "{err}"
    );

    let d = fresh("none");
    let (ok, _, err) = oxeon(&d, &["build"]);
    assert!(!ok);
    assert!(err.contains("could not find `Oxeon.toml`"), "{err}");
}

#[test]
fn a_file_still_works_on_its_own() {
    let d = fresh("file");
    write(
        &d.join("prog.ox"),
        "mod util;\n\nfn main() {\n    util::hi();\n}\n",
    );
    write(
        &d.join("util.ox"),
        "pub fn hi() {\n    println!(\"hi\");\n}\n",
    );
    // `main` by default.
    let (ok, out, err) = oxeon(&d, &["run", "prog.ox"]);
    assert!(ok, "{err}");
    assert_eq!(out, "hi\n");
}

#[test]
fn build_makes_a_standalone_executable() {
    let d = workspace("exe");
    write(
        &d.join("crates/app/Oxeon.toml"),
        "[package]\nname = \"app\"\n\n[dependencies]\nshapes = { path = \"../shapes\" }\n\n[sandbox]\nseed = 3\n",
    );
    write(
        &d.join("crates/app/src/main.ox"),
        "use shapes::area;\n\nfn main() {\n    let r: u32 = rand::random_range(0..1000);\n    println!(\"{} {r}\", area::square(4));\n    loop {}\n}\n",
    );
    let (ok, _, err) = oxeon(&d, &["build", "-p", "app"]);
    assert!(ok, "{err}");
    let exe = d.join(format!("target/app{}", std::env::consts::EXE_SUFFIX));
    assert!(err.contains("Wrote target"), "{err}");
    // It runs anywhere, with the package's sandbox: its seed, and the
    // default fuel, which `loop {}` runs out of.
    let run = |dir: &Path| {
        let out = Command::new(&exe)
            .current_dir(dir)
            .output()
            .expect("it runs");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (code, out, err) = run(&std::env::temp_dir());
    assert_eq!(code, Some(101), "{err}");
    assert!(out.starts_with("16 "), "{out}");
    assert!(err.contains("app: ") && err.contains("fuel"), "{err}");
    // The same seed, the same numbers.
    let (_, again, _) = run(&d);
    assert_eq!(out, again);
}

/// `[profile] overflow-checks`: arithmetic panics on overflow, as in
/// Rust's debug builds, unless the package (or else its workspace) says
/// `false`; then it wraps, as in release builds.
#[test]
fn overflow_checks_follow_the_profile() {
    let d = workspace("overflow");
    write(
        &d.join("crates/tool/src/main.ox"),
        "fn main() {\n    let x: u8 = \"255\".parse().unwrap();\n    println!(\"{}\", x + 1);\n}\n",
    );
    let file = "crates/tool/src/main.ox";
    let (ok, _, err) = oxeon(&d, &["run", "-p", "tool"]);
    assert!(!ok);
    assert!(err.contains("attempt to add with overflow"), "{err}");
    // The workspace's setting applies to its members, and to their files.
    write(
        &d.join("Oxeon.toml"),
        "[workspace]\nmembers = [\"crates/*\"]\n\n[profile]\noverflow-checks = false\n",
    );
    let (ok, out, err) = oxeon(&d, &["run", "-p", "tool"]);
    assert!(ok, "{err}");
    assert_eq!(out, "0\n");
    let (ok, out, err) = oxeon(&d, &["run", file]);
    assert!(ok, "{err}");
    assert_eq!(out, "0\n");
    // A member's own setting comes first.
    write(
        &d.join("crates/tool/Oxeon.toml"),
        "[package]\nname = \"tool\"\n\n[profile]\noverflow-checks = true\n",
    );
    for args in [&["run", "-p", "tool"][..], &["run", file]] {
        let (ok, _, err) = oxeon(&d, args);
        assert!(!ok, "{args:?}");
        assert!(
            err.contains("attempt to add with overflow"),
            "{args:?}: {err}"
        );
    }
    // Other keys are refused, as `[profile]` has only this one.
    write(
        &d.join("crates/tool/Oxeon.toml"),
        "[package]\nname = \"tool\"\n\n[profile]\nopt-level = 3\n",
    );
    let (ok, _, err) = oxeon(&d, &["run", "-p", "tool"]);
    assert!(!ok);
    assert!(err.contains("opt-level"), "{err}");
}

#[test]
fn experimental_features_are_checked() {
    let d = fresh("features");
    write(
        &d.join("Oxeon.toml"),
        "[package]\nname = \"x\"\nexperimental = [\"hyperdrive\"]\n",
    );
    write(&d.join("src/main.ox"), "fn main() {}\n");
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(!ok);
    assert!(
        err.contains("unknown feature `hyperdrive` (enabled in Oxeon.toml or with --experimental)"),
        "{err}"
    );
    write(&d.join("Oxeon.toml"), "[package]\nname = \"x\"\n");
    let (ok, _, err) = oxeon(&d, &["check", "--experimental", "warp"]);
    assert!(!ok);
    assert!(err.contains("unknown feature `warp`"), "{err}");
    write(&d.join("src/main.ox"), "#![feature(warp)]\nfn main() {}\n");
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(!ok);
    let at = ["src", "main.ox:1:12"].join(std::path::MAIN_SEPARATOR_STR);
    assert!(err.contains(&at), "{err}");
}

/// `[package] kind = "mod"`: the package is checked as a mod, which can't
/// reach the operating system; a program (the default) can.
#[test]
fn a_mod_package_is_refused_the_operating_system() {
    let d = fresh("mod-kind");
    write(&d.join("Oxeon.toml"), "[package]\nname = \"m\"\n");
    write(
        &d.join("src/lib.ox"),
        "pub fn count() -> usize {\n    std::env::args().count()\n}\n",
    );
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(ok, "{err}");
    write(
        &d.join("Oxeon.toml"),
        "[package]\nname = \"m\"\nkind = \"mod\"\n",
    );
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(!ok);
    assert!(
        err.contains(
            "`std::env` isn't available to mods: they reach the game only through its systems"
        ),
        "{err}"
    );
    let at = ["src", "lib.ox:2:10"].join(std::path::MAIN_SEPARATOR_STR);
    assert!(err.contains(&at), "{err}");
    write(
        &d.join("Oxeon.toml"),
        "[package]\nname = \"m\"\nkind = \"plugin\"\n",
    );
    let (ok, _, err) = oxeon(&d, &["check"]);
    assert!(!ok);
    assert!(err.contains("plugin"), "{err}");
}

/// A program ends as a Rust program does: `main` returning `Err` prints
/// `Error: ` and its `Debug` text with status 1, and
/// `std::process::exit(code)` exits with that code, with `oxeon run` and
/// as an executable.
#[test]
fn programs_exit_as_rust_programs_do() {
    let d = fresh("exit");
    let status = |args: &[&str], exe: Option<&Path>| {
        let mut command = match exe {
            Some(exe) => Command::new(exe),
            None => Command::new(env!("CARGO_BIN_EXE_oxeon")),
        };
        let out = command
            .current_dir(&*d)
            .args(args)
            .output()
            .expect("it runs");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    write(
        &d.join("fails.ox"),
        "fn main() -> Result<(), String> {\n    println!(\"start\");\n    let n = 3;\n    if n > 2 {\n        return Err(format!(\"{n} is too big\"));\n    }\n    Ok(())\n}\n",
    );
    let (code, out, err) = status(&["run", "fails.ox"], None);
    assert_eq!(code, Some(1), "{err}");
    assert_eq!(out, "start\n");
    assert_eq!(err, "Error: \"3 is too big\"\n");
    write(
        &d.join("exits.ox"),
        "fn main() {\n    println!(\"before\");\n    std::process::exit(7);\n}\n",
    );
    let (code, out, _) = status(&["run", "exits.ox"], None);
    assert_eq!((code, out.as_str()), (Some(7), "before\n"));

    // Built, the same.
    write(&d.join("app/Oxeon.toml"), "[package]\nname = \"app\"\n");
    write(
        &d.join("app/src/main.ox"),
        "fn main() -> Result<(), String> {\n    if 2 > 1 {\n        std::process::exit(4);\n    }\n    Err(\"no\".to_string())\n}\n",
    );
    let (ok, _, err) = oxeon(&d.join("app"), &["build"]);
    assert!(ok, "{err}");
    let exe = d.join(format!("app/target/app{}", std::env::consts::EXE_SUFFIX));
    let (code, _, _) = status(&[], Some(&exe));
    assert_eq!(code, Some(4));
    write(
        &d.join("app/src/main.ox"),
        "fn main() -> Result<(), String> {\n    Err(\"no\".to_string())\n}\n",
    );
    let (ok, _, err) = oxeon(&d.join("app"), &["build"]);
    assert!(ok, "{err}");
    let (code, _, err) = status(&[], Some(&exe));
    assert_eq!((code, err.as_str()), (Some(1), "Error: \"no\"\n"));
}

/// A package whose settings are still in `oxeon.toml` runs, with a warning
/// to rename the file.
#[test]
fn the_old_settings_file_name_still_works() {
    let d = fresh("old-name");
    write(&d.join("oxeon.toml"), "[package]\nname = \"app\"\n");
    write(
        &d.join("src/main.ox"),
        "fn main() {\n    println!(\"hi\");\n}\n",
    );
    let (ok, out, err) = oxeon(&d, &["run"]);
    assert!(ok, "{err}");
    assert_eq!(out, "hi\n");
    assert!(
        err.contains("oxeon.toml`: rename it to `Oxeon.toml`"),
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

/// Commits `greet`'s library saying `word` to the repository `remote`, and
/// returns the commit.
fn commit_greeting(remote: &Path, word: &str) -> String {
    write(
        &remote.join("src/lib.ox"),
        &format!("pub fn hello() -> &'static str {{\n    \"{word}\"\n}}\n"),
    );
    git(remote, &["add", "-A"]);
    git(remote, &["commit", "-q", "-m", word]);
    git(remote, &["rev-parse", "HEAD"])
}

/// A git dependency: fetched and locked to a commit in `Oxeon.lock`, kept
/// there (offline too) until `oxeon update`, at a tag or a revision when
/// asked, with clear errors, and without widening the program's sandbox.
#[test]
fn git_dependencies() {
    if Command::new("git").arg("--version").output().is_err() {
        eprintln!("note: git isn't installed: git dependencies aren't tested");
        return;
    }
    let d = fresh("git");
    let remote = d.join("remote");
    std::fs::create_dir_all(&remote).unwrap();
    git(&remote, &["init", "-q", "-b", "main"]);
    // Its sandbox would give the program its arguments: it doesn't.
    write(
        &remote.join("Oxeon.toml"),
        "[package]\nname = \"greet\"\n\n[sandbox]\nallow = [\"args\"]\n",
    );
    let v1 = commit_greeting(&remote, "v1");
    git(&remote, &["tag", "v1"]);
    let v2 = commit_greeting(&remote, "v2");
    let url = file_url(&remote);

    let app = d.join("app");
    let manifest = |dep: &str| {
        write(
            &app.join("Oxeon.toml"),
            &format!("[package]\nname = \"app\"\n\n[dependencies]\n{dep}\n"),
        );
    };
    manifest(&format!("greet = {{ git = \"{url}\" }}"));
    write(
        &app.join("src/main.ox"),
        "fn main() {\n    println!(\"{} {}\", greet::hello(), std::env::args().count());\n}\n",
    );
    let home = d.join("home");
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
            .current_dir(&app)
            .args(args)
            .env("OXEON_HOME", &home)
            .env("NO_COLOR", "1")
            .output()
            .expect("oxeon runs");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let lock = || std::fs::read_to_string(app.join("Oxeon.lock")).unwrap();

    // Fetched and locked to the default branch's commit.
    let (ok, out, err) = run(&["run", "--", "extra"]);
    assert!(ok, "{err}");
    assert_eq!(out, "v2 1\n", "the dependency's sandbox gave no arguments");
    assert!(err.contains(&format!("Fetching {url}")), "{err}");
    assert!(
        err.contains(&format!("Locking greet to {}", &v2[..12])),
        "{err}"
    );
    assert!(
        lock().ends_with(&format!(
            "[[package]]\nname = \"greet\"\nsource = \"git+{url}\"\ncommit = \"{v2}\"\n"
        )),
        "{}",
        lock()
    );

    // A new commit upstream changes nothing until `oxeon update`.
    let v3 = commit_greeting(&remote, "v3");
    let (ok, out, err) = run(&["run"]);
    assert!(ok, "{err}");
    assert_eq!(out, "v2 1\n");
    assert!(!err.contains("Fetching"), "{err}");
    let (ok, _, err) = run(&["update", "nope"]);
    assert!(!ok);
    assert!(err.contains("no git dependency is named `nope`"), "{err}");
    let (ok, _, err) = run(&["update"]);
    assert!(ok, "{err}");
    assert!(
        err.contains(&format!("Locking greet to {}", &v3[..12])),
        "{err}"
    );
    assert!(lock().contains(&v3), "{}", lock());

    // Locked and cached: it builds without the repository.
    let away = d.join("away");
    std::fs::rename(&remote, &away).unwrap();
    let (ok, out, err) = run(&["run"]);
    assert!(ok, "{err}");
    assert_eq!(out, "v3 1\n");
    std::fs::rename(&away, &remote).unwrap();

    // A tag, then a revision: each locked under its own source, and the
    // entry no longer used goes.
    manifest(&format!("greet = {{ git = \"{url}\", tag = \"v1\" }}"));
    let (ok, out, err) = run(&["run"]);
    assert!(ok, "{err}");
    assert_eq!(out, "v1 1\n");
    assert!(lock().contains(&format!("source = \"git+{url}?tag=v1\"\ncommit = \"{v1}\"")));
    assert_eq!(lock().matches("[[package]]").count(), 1, "{}", lock());
    manifest(&format!("greet = {{ git = \"{url}\", rev = \"{v2}\" }}"));
    let (ok, out, err) = run(&["run"]);
    assert!(ok, "{err}");
    assert_eq!(out, "v2 1\n");

    // Errors, each naming the dependency.
    manifest(&format!("greet = {{ git = \"{url}\", rev = \"nope\" }}"));
    let (ok, _, err) = run(&["check"]);
    assert!(!ok);
    assert!(
        err.contains("dependency `greet`:")
            && err.contains("the repository has no revision `nope`"),
        "{err}"
    );
    manifest(&format!("other = {{ git = \"{url}\" }}"));
    let (ok, _, err) = run(&["check"]);
    assert!(!ok);
    assert!(
        err.contains("the repository has no package named `other`"),
        "{err}"
    );
    let missing = file_url(&d.join("missing"));
    manifest(&format!("greet = {{ git = \"{missing}\" }}"));
    let (ok, _, err) = run(&["check"]);
    assert!(!ok);
    assert!(
        err.contains(&format!("could not fetch `{missing}`")),
        "{err}"
    );
    manifest(&format!(
        "greet = {{ git = \"{url}\", path = \"../remote\" }}"
    ));
    let (ok, _, err) = run(&["check"]);
    assert!(!ok);
    assert!(
        err.contains("give its `path` or its `git`, not both"),
        "{err}"
    );
}
