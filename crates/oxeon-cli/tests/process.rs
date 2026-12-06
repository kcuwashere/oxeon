//! Programs running others (`std::process::Command`): only those their
//! sandbox lists (`process = [..]`, `oxeon run --process`), by name on the
//! host's `PATH` or by path, without a shell. The program they run here is
//! `oxeon` itself, which every platform the tests run on has.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A fresh folder, removed when the test is done.
struct Fresh(PathBuf);

impl Fresh {
    fn new(name: &str) -> Fresh {
        let dir = std::env::temp_dir().join(format!("oxeon-process-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("work")).unwrap();
        // What the program runs: one that shouts its input back, and one
        // that prints and exits with 3.
        std::fs::write(
            dir.join("work/upper.ox"),
            "use std::io::Read;\nfn main() {\n    let mut s = String::new();\n    std::io::stdin().read_to_string(&mut s).unwrap();\n    print!(\"{}\", s.to_uppercase());\n}\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("work/exit.ox"),
            "fn main() {\n    println!(\"the child\");\n    std::process::exit(3);\n}\n",
        )
        .unwrap();
        Fresh(dir)
    }
}

impl Drop for Fresh {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn oxeon() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_oxeon"))
}

/// `oxeon ARGS` in `dir`, with `oxeon`'s folder first on the `PATH`.
fn run(dir: &Path, args: &[&str]) -> Output {
    let bin = oxeon().parent().unwrap().to_owned();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path =
        std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path))).unwrap();
    Command::new(oxeon())
        .current_dir(dir)
        .args(args)
        .env("PATH", path)
        .env("NO_COLOR", "1")
        .output()
        .expect("oxeon runs")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

const PROGRAM: &str = r#"use std::io::Write;
use std::process::{Command, Stdio};

fn main() {
    // A program on the PATH, by its name, with an argument.
    let out = Command::new("oxeon").arg("--version").output().unwrap();
    let version = String::from_utf8_lossy(&out.stdout);
    println!("{} {}", out.status.success(), version.starts_with("oxeon "));
    // Its input and output piped, in one of the program's directories. The
    // PATH it gives it doesn't change which `oxeon` runs.
    let mut child = Command::new("oxeon")
        .args(["run", "upper.ox", "--allow", "log,stdin"])
        .current_dir("work")
        .env("PATH", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"hello there\n").unwrap();
    let out = child.wait_with_output().unwrap();
    print!("{} {}", out.status, String::from_utf8_lossy(&out.stdout));
    // Sharing the program's output, in order with it.
    println!("before");
    let status = Command::new("oxeon")
        .args(["run", "exit.ox"])
        .current_dir("work")
        .status()
        .unwrap();
    println!("after: {:?} {}", status.code(), status.success());
    // What the sandbox doesn't allow.
    match Command::new("rustc").arg("--version").output() {
        Ok(_) => println!("rustc ran"),
        Err(e) => println!("rustc: {:?}", e.kind()),
    }
    match Command::new("oxeon").env("LD_PRELOAD", "evil.so").output() {
        Ok(_) => println!("LD_PRELOAD ran"),
        Err(e) => println!("LD_PRELOAD: {:?}", e.kind()),
    }
    match Command::new("oxeon").current_dir("work/..").output() {
        Ok(_) => println!("outside ran"),
        Err(e) => println!("outside: {:?}", e.kind()),
    }
}
"#;

const RAN: &str = "true true
exit status: 0 HELLO THERE
before
the child
after: Some(3) false
rustc: PermissionDenied
LD_PRELOAD: PermissionDenied
outside: PermissionDenied
";

/// `[sandbox] process` lists what the program may run.
#[test]
fn runs_what_the_sandbox_lists() {
    let d = Fresh::new("manifest");
    std::fs::write(d.0.join("main.ox"), PROGRAM).unwrap();
    std::fs::write(
        d.0.join("Oxeon.toml"),
        "[sandbox]\nprocess = [\"oxeon\"]\nfs = { read = [\"work\"] }\n",
    )
    .unwrap();
    let out = run(&d.0, &["run", "main.ox"]);
    assert_eq!(text(&out.stdout), RAN, "{}", text(&out.stderr));
    assert!(out.status.success(), "{}", text(&out.stderr));
}

/// `--process` grants a program by path, as the program names it.
#[test]
fn a_path_given_when_running() {
    let d = Fresh::new("option");
    let exe = oxeon().display().to_string();
    std::fs::write(
        d.0.join("main.ox"),
        "fn main() {\n    let exe = std::env::args().nth(1).unwrap();\n    let out = std::process::Command::new(&exe).arg(\"--version\").output().unwrap();\n    println!(\"{}\", out.status.success());\n    let other = std::process::Command::new(\"oxeon\").arg(\"--version\").output();\n    println!(\"{:?}\", other.map_err(|e| e.kind()).map(|o| o.status.success()));\n}\n",
    )
    .unwrap();
    let out = run(
        &d.0,
        &[
            "run",
            "--allow",
            "log,args",
            "--process",
            &exe,
            "main.ox",
            "--",
            &exe,
        ],
    );
    assert_eq!(
        text(&out.stdout),
        "true\nErr(PermissionDenied)\n",
        "{}",
        text(&out.stderr)
    );
}

/// Without a grant, a program that runs others is refused before it
/// runs; a path out of the package is refused in the manifest.
#[test]
fn refused_without_a_grant() {
    let d = Fresh::new("refused");
    std::fs::write(d.0.join("main.ox"), PROGRAM).unwrap();
    let out = run(&d.0, &["run", "main.ox"]);
    assert!(!out.status.success());
    assert_eq!(text(&out.stdout), "");
    let err = text(&out.stderr);
    assert!(
        err.contains("`process`, which it needs for `std::process::Command`")
            && err.contains("`oxeon run --process NAME`"),
        "{err}"
    );
    std::fs::write(
        d.0.join("Oxeon.toml"),
        "[sandbox]\nprocess = [\"../elsewhere/tool\"]\n",
    )
    .unwrap();
    let out = run(&d.0, &["run", "main.ox"]);
    let err = text(&out.stderr);
    assert!(
        !out.status.success() && err.contains("`../elsewhere/tool` in `process`"),
        "{err}"
    );
}

/// A child shares the program's input only if the program has it.
#[test]
fn a_child_shares_the_input_the_program_has() {
    let d = Fresh::new("stdin");
    std::fs::write(
        d.0.join("main.ox"),
        "fn main() {\n    let s = std::process::Command::new(\"oxeon\").args([\"run\", \"work/upper.ox\", \"--allow\", \"log,stdin\"]).status().unwrap();\n    println!(\"{}\", s.success());\n}\n",
    )
    .unwrap();
    let bin = oxeon().parent().unwrap().to_owned();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path =
        std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path))).unwrap();
    for (allow, shown) in [("log", "true\n"), ("log,stdin", "ABC\ntrue\n")] {
        let mut child = Command::new(oxeon())
            .current_dir(&d.0)
            .args(["run", "--allow", allow, "--process", "oxeon", "main.ox"])
            .env("PATH", &path)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write;
        child.stdin.take().unwrap().write_all(b"abc\n").unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(text(&out.stdout), shown, "{allow}: {}", text(&out.stderr));
    }
}

/// `output` stops a child that writes more than the program's memory
/// could hold, rather than holding it on the host.
#[test]
fn output_is_bounded_by_the_programs_memory() {
    let d = Fresh::new("big");
    std::fs::write(
        d.0.join("work/big.ox"),
        "fn main() {\n    let s = \"x\".repeat(1 << 20);\n    for _ in 0..32 {\n        print!(\"{s}\");\n    }\n}\n",
    )
    .unwrap();
    std::fs::write(
        d.0.join("main.ox"),
        "fn main() {\n    let small = std::process::Command::new(\"oxeon\").args([\"--version\"]).output().unwrap();\n    println!(\"{}\", small.stdout.len() > 5);\n    match std::process::Command::new(\"oxeon\").args([\"run\", \"--fuel\", \"unlimited\", \"work/big.ox\"]).output() {\n        Ok(o) => println!(\"{} bytes\", o.stdout.len()),\n        Err(e) => println!(\"{:?}\", e.kind()),\n    }\n}\n",
    )
    .unwrap();
    let out = run(
        &d.0,
        &[
            "run",
            "--max-memory",
            "8MiB",
            "--process",
            "oxeon",
            "main.ox",
        ],
    );
    assert_eq!(
        text(&out.stdout),
        "true\nOutOfMemory\n",
        "{}",
        text(&out.stderr)
    );
}

/// A program may have 256 children at once; one more is `WouldBlock`,
/// and once it has waited for them it may start others.
#[test]
fn children_are_limited() {
    let d = Fresh::new("many");
    std::fs::write(
        d.0.join("main.ox"),
        "use std::process::{Command, Stdio};\nfn main() {\n    let mut kids = Vec::new();\n    for _ in 0..256 {\n        kids.push(Command::new(\"oxeon\").arg(\"--version\").stdout(Stdio::null()).spawn().unwrap());\n    }\n    println!(\"{:?}\", Command::new(\"oxeon\").arg(\"--version\").spawn().map(|_| ()).map_err(|e| e.kind()));\n    for mut k in kids {\n        k.wait().unwrap();\n    }\n    println!(\"{}\", Command::new(\"oxeon\").arg(\"--version\").output().unwrap().status.success());\n}\n",
    )
    .unwrap();
    let out = run(
        &d.0,
        &[
            "run",
            "--fuel",
            "unlimited",
            "--process",
            "oxeon",
            "main.ox",
        ],
    );
    assert_eq!(
        text(&out.stdout),
        "Err(WouldBlock)\ntrue\n",
        "{}",
        text(&out.stderr)
    );
}
