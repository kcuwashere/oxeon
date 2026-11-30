//! Tab completion, through the protocol fish uses: `COMPLETE=fish oxeon --
//! <words>` prints one `value<TAB>hint` line per candidate.

use std::path::Path;
use std::process::Command;

fn complete(dir: &Path, words: &[&str]) -> Vec<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .current_dir(dir)
        .env("COMPLETE", "fish")
        .arg("--")
        .arg("oxeon")
        .args(words)
        .output()
        .expect("oxeon runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with("--help"))
        .map(str::to_owned)
        .collect()
}

fn project() -> tempdir::Dir {
    let dir = tempdir::Dir::new("oxeon-completion");
    std::fs::write(
        dir.path().join("demo.ox"),
        "pub fn fib(n: u32) -> u32 { if n < 2 { n } else { fib(n - 1) + fib(n - 2) } }\n\
         pub fn pick(flag: bool, x: f32) -> f32 { if flag { x } else { -x } }\n\
         mod math { pub fn double(x: i32) -> i32 { x * 2 } }\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("notes.txt"), "").unwrap();
    std::fs::create_dir(dir.path().join("mods")).unwrap();
    dir
}

#[test]
fn completes_subcommands_with_hints() {
    let dir = project();
    let all = complete(dir.path(), &[""]);
    assert!(
        all.iter()
            .any(|l| l.starts_with("run\tRun the package's program")),
        "{all:?}"
    );
    assert!(
        all.iter().any(|l| l.starts_with("completions\t")),
        "{all:?}"
    );
    assert_eq!(
        complete(dir.path(), &["ch"]),
        ["check\tCheck the package, or a file, for errors without producing output"]
    );
}

#[test]
fn completes_ox_files_and_directories() {
    let dir = project();
    let files = complete(dir.path(), &["check", ""]);
    assert!(files.contains(&"demo.ox".to_owned()), "{files:?}");
    // `mods\` on Windows.
    assert!(
        files.iter().any(|f| f == "mods/" || f == "mods\\"),
        "{files:?}"
    );
    assert!(!files.iter().any(|f| f.contains("notes.txt")), "{files:?}");
}

#[test]
fn completes_functions_with_their_signatures() {
    let dir = project();
    // (`oxeon run`'s options are offered too.)
    let values = |words: &[&str]| -> Vec<String> {
        complete(dir.path(), words)
            .into_iter()
            .filter(|c| !c.starts_with("--"))
            .collect()
    };
    assert_eq!(
        values(&["run", "demo.ox", ""]),
        [
            "fib\tfn fib(u32) -> u32",
            "pick\tfn pick(bool, f32) -> f32",
            "math::double\tfn math::double(i32) -> i32",
        ]
    );
    assert_eq!(
        complete(dir.path(), &["run", "demo.ox", "pi"]),
        ["pick\tfn pick(bool, f32) -> f32"]
    );
    // A file that doesn't exist or doesn't compile has none.
    assert!(values(&["run", "nope.ox", ""]).is_empty());
}

#[test]
fn completes_bool_arguments() {
    let dir = project();
    let values: Vec<String> = complete(dir.path(), &["run", "demo.ox", "pick", ""])
        .into_iter()
        .filter(|c| !c.starts_with("--"))
        .collect();
    assert_eq!(values, ["true\tbool", "false\tbool"]);
    // Sandbox capabilities complete too.
    let caps = complete(dir.path(), &["run", "demo.ox", "pick", "--allow", ""]);
    assert!(caps.iter().any(|c| c.starts_with("random")), "{caps:?}");
    // The second parameter is an `f32`: nothing to pick from.
    assert!(
        complete(dir.path(), &["run", "demo.ox", "pick", "true", ""])
            .iter()
            .all(|c| c.starts_with("--"))
    );
}

#[test]
fn prints_a_registration_script_for_each_shell() {
    for shell in ["bash", "zsh", "fish", "elvish", "powershell"] {
        let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
            .args(["completions", shell])
            .output()
            .unwrap();
        assert!(out.status.success(), "{shell}");
        let script = String::from_utf8(out.stdout).unwrap();
        assert!(script.contains("COMPLETE"), "{shell}: {script}");
    }
}

/// A temporary directory, removed when dropped.
mod tempdir {
    use std::path::{Path, PathBuf};

    pub struct Dir(PathBuf);

    impl Dir {
        pub fn new(prefix: &str) -> Self {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            let n = N.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("{prefix}-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Dir(path)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }
}

/// `oxeon fmt`: `--check` lists files that aren't formatted (exit 1), and
/// without it they're formatted in place.
#[test]
fn fmt_checks_and_formats() {
    let dir = std::env::temp_dir().join(format!("oxeon-fmt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.ox");
    std::fs::write(&file, "fn f()->u32{\n1+2\n}\n").unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_oxeon"))
            .arg("fmt")
            .args(args)
            .arg(&file)
            .output()
            .expect("oxeon runs")
    };
    let check = run(&["--check"]);
    assert_eq!(check.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&check.stdout).contains("a.ox"));
    assert!(run(&[]).status.success());
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "fn f() -> u32 {\n    1 + 2\n}\n"
    );
    assert!(run(&["--check"]).status.success());
    std::fs::remove_dir_all(dir).unwrap();
}
