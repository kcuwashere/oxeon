//! Executables on the runner, `oxeon-standalone`, behave exactly as those
//! on a copy of `oxeon` (what `oxeon build` makes without the runner): the
//! same output, errors and status, with the same sandbox. Each case is a
//! package built both ways and run the same way.
//!
//! The runner is the one `cargo test --workspace` builds next to `oxeon`;
//! without it (`cargo test -p oxeon-cli`), only the copy of `oxeon` runs.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A fresh folder, removed when the test is done.
struct Fresh(PathBuf);

impl Fresh {
    fn new(name: &str) -> Fresh {
        let dir = std::env::temp_dir().join(format!("oxeon-exe-{name}-{}", std::process::id()));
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

/// Runs `cmd`, retrying while its executable is "busy": a copy of `oxeon`
/// this process just wrote can be held open for a moment by a child that
/// another test is starting (Linux's `ETXTBSY`).
fn output(cmd: &mut Command) -> std::process::Output {
    for _ in 0..100 {
        match cmd.output() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            result => return result.expect("it runs"),
        }
    }
    panic!("the executable stayed busy")
}

/// Removes an executable that just exited. Windows can keep the image of a
/// finished process locked for a moment (and a virus scanner opening it
/// too): "in use by another process" (os error 32) or "access denied" (5)
/// goes away on its own, so those are retried for a few seconds.
fn remove_file(path: &Path) {
    for _ in 0..200 {
        match std::fs::remove_file(path) {
            Err(e) if matches!(e.raw_os_error(), Some(32 | 5)) && cfg!(windows) => {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            result => return result.unwrap(),
        }
    }
    std::fs::remove_file(path).unwrap();
}

/// What a run gave: its status, output and errors.
type Ran = (Option<i32>, String, String);

/// Builds the package in `pkg` with `oxeon`, and runs the executable from
/// `pkg` with `args`, `input` on its stdin and `GREETING` set.
fn build_and_run(oxeon: &Path, pkg: &Path, args: &[&str], input: &str) -> (String, Ran) {
    let built = output(Command::new(oxeon).current_dir(pkg).arg("build"));
    let notes = String::from_utf8_lossy(&built.stderr).into_owned();
    assert!(built.status.success(), "{notes}");
    let exe = pkg.join(format!("target/app{}", std::env::consts::EXE_SUFFIX));
    let mut child = Command::new(&exe)
        .current_dir(pkg)
        .args(args)
        .env("GREETING", "hello")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the executable runs");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    remove_file(&exe);
    (
        notes,
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ),
    )
}

/// A package `app` with `sandbox` and `main`, and the files `files`.
fn package(dir: &Path, name: &str, sandbox: &str, main: &str, files: &[(&str, &str)]) -> PathBuf {
    let pkg = dir.join(name);
    write(
        &pkg.join("Oxeon.toml"),
        &format!("[package]\nname = \"app\"\n\n[sandbox]\n{sandbox}"),
    );
    write(&pkg.join("src/main.ox"), main);
    for (path, text) in files {
        write(&pkg.join(path), text);
    }
    pkg
}

const OS: &str = r#"use std::env;
use std::io::{self, BufRead};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    println!("args {:?} greeting {:?} missing {:?}", args, env::var("GREETING"), env::var("NOPE").is_err());
    let start = Instant::now();
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() > 1_700_000_000;
    let mut total = 0;
    for line in io::stdin().lock().lines() {
        total += line.unwrap().trim().parse::<i32>().unwrap_or(0);
    }
    println!("total {total} {since} {}", start.elapsed().as_secs() < 5);
}
"#;

const FILES: &str = r#"use std::fs;
fn main() -> std::io::Result<()> {
    let text = fs::read_to_string("data/in.txt")?;
    fs::write("out/copy.txt", format!("{} bytes", text.len()))?;
    println!("{:?} {:?}", text, fs::read_to_string("out/copy.txt")?);
    println!("{:?}", fs::read_to_string("../secret.txt").unwrap_err().kind());
    println!("{:?}", fs::write("data/x.txt", "no").unwrap_err().kind());
    println!("{:?}", fs::read_to_string("elsewhere.txt").unwrap_err().kind());
    Ok(())
}
"#;

const LONG: &str = r#"use std::cell::RefCell;
use std::rc::Rc;
fn main() {
    let mut total = 0;
    for i in 0..20000 {
        let s = Rc::new(RefCell::new(Vec::new()));
        s.borrow_mut().push(String::new());
        s.borrow_mut().push(format!("{i}"));
        total += s.borrow()[1].len();
    }
    println!("{total}");
}
"#;

/// A `[run]` frame: some work and a line each. A frame uses about 420,000
/// fuel, so the `frames` case's three only fit their 1,000,000 because each
/// frame gets its own.
const UNWIND: &str = r#"struct Bye(&'static str);

impl Drop for Bye {
    fn drop(&mut self) {
        println!("bye {}", self.0);
    }
}

fn deeper(v: &[u32]) -> u32 {
    let _d = Bye("deeper");
    v[3]
}

fn main() {
    let _m = Bye("main");
    println!("start");
    let v = Vec::new();
    println!("{}", deeper(&v));
}
"#;

const FRAMES: &str = r#"fn main() {
    println!("main isn't called");
}

fn frame(n: u64) {
    let mut total = 0u64;
    for i in 0..20000u64 {
        total += i % 7;
    }
    let v: Vec<u64> = (0..n).collect();
    println!("frame {} {:?} {}", n, v, total);
    if n == 3 {
        std::process::exit(3);
    }
}

fn tick() {
    println!("tick");
    let none: Option<u8> = None;
    none.expect("nothing to tick");
}
"#;

const THREADS: &str = r#"use std::sync::{Arc, Mutex};
use std::thread;
fn main() {
    let total = Arc::new(Mutex::new(0));
    let handles: Vec<thread::JoinHandle<()>> = (1..=2)
        .map(|i| {
            let total = Arc::clone(&total);
            thread::spawn(move || *total.lock().unwrap() += i)
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    println!("total {}", *total.lock().unwrap());
}
"#;

const DEADLOCK: &str = r#"use std::sync::{Arc, Mutex};
use std::thread;
fn main() {
    let m = Arc::new(Mutex::new(0));
    let held = m.lock().unwrap();
    let m2 = Arc::clone(&m);
    let h = thread::spawn(move || *m2.lock().unwrap() += 1);
    h.join().unwrap();
    drop(held);
}
"#;

/// Each case: its name, sandbox, program, files, arguments and input.
#[allow(clippy::type_complexity)]
const CASES: &[(&str, &str, &str, &[(&str, &str)], &[&str], &str)] = &[
    (
        "os",
        "allow = [\"log\", \"clock\", \"stdin\", \"args\"]\nenv = [\"GREETING\"]\n",
        OS,
        &[],
        &["a", "b c"],
        "5\n6\n",
    ),
    // Without `args`, `stdin` or `env`: none of them reach it; without
    // `clock`, it's refused before it runs.
    (
        "os-denied",
        "allow = [\"log\", \"clock\"]\n",
        OS,
        &[],
        &["a"],
        "5\n",
    ),
    ("clock-denied", "allow = [\"log\"]\n", OS, &[], &[], ""),
    (
        "files",
        "fs = { read = [\"data\"], write = [\"out\"] }\n",
        FILES,
        &[
            ("data/in.txt", "line\n"),
            ("out/.keep", ""),
            ("elsewhere.txt", "no"),
        ],
        &[],
        "",
    ),
    (
        "random-denied",
        "deny = [\"random\"]\n",
        "fn main() {\n    let r: u32 = rand::random_range(0..10);\n    println!(\"{r}\");\n}\n",
        &[],
        &[],
        "",
    ),
    (
        "fuel",
        "",
        "fn main() {\n    println!(\"start\");\n    loop {}\n}\n",
        &[],
        &[],
        "",
    ),
    (
        "memory",
        "",
        "fn main() {\n    let v: Vec<u8> = vec![1; 200_000_000];\n    println!(\"{}\", v.len());\n}\n",
        &[],
        &[],
        "",
    ),
    (
        "error",
        "",
        "fn main() -> Result<(), String> {\n    println!(\"before\");\n    Err(String::from(\"no\"))\n}\n",
        &[],
        &[],
        "",
    ),
    ("long-running", "fuel = \"unlimited\"\n", LONG, &[], &[], ""),
    // A panic nothing catches still drops what the frames held, then ends
    // the program with 101, as Rust's.
    ("unwind", "", UNWIND, &[], &[], ""),
    // Threads, with the grant; and a deadlock among them, which ends it.
    ("threads", "threads = 2\n", THREADS, &[], &[], ""),
    ("threads-deadlock", "threads = 2\n", DEADLOCK, &[], &[], ""),
    // `[run]`: three frames, 200 a second, each with its own fuel.
    (
        "frames",
        "fuel = 1_000_000\n\n[run]\nfunction = \"frame\"\nfps = 200\nframes = 3\n",
        FRAMES,
        &[],
        &[],
        "",
    ),
    // Until the program exits, or a frame fails.
    (
        "frames-exit",
        "[run]\nfunction = \"frame\"\n",
        FRAMES,
        &[],
        &[],
        "",
    ),
    (
        "frames-panic",
        "[run]\nfunction = \"tick\"\nfps = 100\n",
        FRAMES,
        &[],
        &[],
        "",
    ),
];

/// What each case gives, run on the runner (or the copy of `oxeon`).
fn expected(name: &str, (code, out, err): &Ran) {
    match name {
        "threads" => assert_eq!((code, out.as_str()), (&Some(0), "total 3\n"), "{err}"),
        "threads-deadlock" => {
            assert_eq!(code, &Some(101), "{err}");
            assert!(
                err.contains("app: deadlock: every thread is waiting"),
                "{err}"
            );
        }
        "os" => assert_eq!(
            (code, out.as_str()),
            (
                &Some(0),
                "args [\"a\", \"b c\"] greeting Ok(\"hello\") missing true\ntotal 11 true true\n"
            ),
            "{err}"
        ),
        "os-denied" => assert_eq!(
            (code, out.as_str()),
            (
                &Some(0),
                "args [] greeting Err(NotPresent) missing true\ntotal 0 true true\n"
            ),
            "{err}"
        ),
        "clock-denied" => {
            assert_eq!(*code, Some(101), "{err}");
            assert!(out.is_empty(), "{out}");
            assert!(
                err.contains("`clock`, which it needs for `std::time`"),
                "{err}"
            );
        }
        "files" => assert_eq!(
            (code, out.as_str()),
            (
                &Some(0),
                "\"line\\n\" \"5 bytes\"\nPermissionDenied\nPermissionDenied\nPermissionDenied\n"
            ),
            "{err}"
        ),
        "random-denied" => {
            assert_eq!(*code, Some(101), "{err}");
            assert!(err.starts_with("app: ") && err.contains("random"), "{err}");
        }
        "fuel" => {
            assert_eq!((code, out.as_str()), (&Some(101), "start\n"), "{err}");
            assert!(err.contains("fuel"), "{err}");
        }
        "memory" => {
            assert_eq!(*code, Some(101), "{err}");
            assert!(err.contains("memory"), "{err}");
        }
        "error" => assert_eq!(
            (code, out.as_str(), err.as_str()),
            (&Some(1), "before\n", "Error: \"no\"\n")
        ),
        "long-running" => assert_eq!((code, out.as_str()), (&Some(0), "88890\n"), "{err}"),
        "unwind" => {
            assert_eq!(
                (code, out.as_str()),
                (&Some(101), "start\nbye deeper\nbye main\n"),
                "{err}"
            );
            assert!(err.contains("index out of bounds"), "{err}");
        }
        "frames" => assert_eq!(
            (code, out.as_str()),
            (
                &Some(0),
                "frame 0 [] 59997\nframe 1 [0] 59997\nframe 2 [0, 1] 59997\n"
            ),
            "{err}"
        ),
        "frames-exit" => assert_eq!(
            (code, out.as_str()),
            (
                &Some(3),
                "frame 0 [] 59997\nframe 1 [0] 59997\nframe 2 [0, 1] 59997\nframe 3 [0, 1, 2] 59997\n"
            ),
            "{err}"
        ),
        "frames-panic" => {
            assert_eq!((code, out.as_str()), (&Some(101), "tick\n"), "{err}");
            assert!(
                err.starts_with("app: frame 0: ") && err.contains("nothing to tick"),
                "{err}"
            );
        }
        _ => unreachable!(),
    }
}

#[test]
fn the_runner_and_a_copy_of_oxeon_run_programs_alike() {
    let d = Fresh::new("alike");
    let oxeon = PathBuf::from(env!("CARGO_BIN_EXE_oxeon"));
    let runner = oxeon.with_file_name(format!("oxeon-standalone{}", std::env::consts::EXE_SUFFIX));
    // `oxeon` alone: no runner next to it.
    let alone = d.0.join("alone").join(oxeon.file_name().unwrap());
    std::fs::create_dir_all(alone.parent().unwrap()).unwrap();
    std::fs::copy(&oxeon, &alone).unwrap();
    for (name, sandbox, main, files, args, input) in CASES {
        let pkg = package(&d.0, name, sandbox, main, files);
        let (notes, copy) = build_and_run(&alone, &pkg, args, input);
        assert!(
            notes.contains("oxeon-standalone isn't installed"),
            "{notes}"
        );
        expected(name, &copy);
        if runner.is_file() {
            let (notes, ran) = build_and_run(&oxeon, &pkg, args, input);
            assert!(!notes.contains("isn't installed"), "{notes}");
            assert_eq!(ran, copy, "{name}: the runner and the copy of oxeon differ");
        }
    }
    if !runner.is_file() {
        eprintln!(
            "note: {} wasn't built (`cargo test --workspace` builds it): only the copy of oxeon was run",
            runner.display()
        );
    }
}

/// `[package] include`: the files go into the executable, which reads them
/// read-only wherever it runs, as `oxeon run` does; `oxeon inspect` lists
/// them. On the runner and on a copy of `oxeon` alike.
#[test]
fn bundled_files_go_with_the_executable() {
    let d = Fresh::new("bundled");
    let pkg = d.0.join("app");
    write(
        &pkg.join("Oxeon.toml"),
        "[package]\nname = \"app\"\ninclude = [\"assets\"]\n",
    );
    write(&pkg.join("src/main.ox"), BUNDLED);
    write(&pkg.join("assets/words.txt"), "one\ntwo\n");
    write(&pkg.join("assets/sub/x.txt"), "deep");
    let expected = "2 [\"sub\", \"words.txt\"] deep Err(PermissionDenied)\n";
    let oxeon = PathBuf::from(env!("CARGO_BIN_EXE_oxeon"));
    let ran = output(Command::new(&oxeon).current_dir(&pkg).arg("run"));
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout),
        expected,
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    let runner = oxeon.with_file_name(format!("oxeon-standalone{}", std::env::consts::EXE_SUFFIX));
    let alone = d.0.join("alone").join(oxeon.file_name().unwrap());
    std::fs::create_dir_all(alone.parent().unwrap()).unwrap();
    std::fs::copy(&oxeon, &alone).unwrap();
    let mut builders = vec![alone];
    if runner.is_file() {
        builders.push(oxeon.clone());
    }
    let elsewhere = d.0.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    for builder in builders {
        let built = output(Command::new(&builder).current_dir(&pkg).arg("build"));
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let name = format!("app{}", std::env::consts::EXE_SUFFIX);
        let exe = elsewhere.join(&name);
        std::fs::copy(pkg.join("target").join(&name), &exe).unwrap();
        // Run where there's no `assets`: the files are its own.
        let ran = output(Command::new(&exe).current_dir(&elsewhere));
        assert_eq!(
            String::from_utf8_lossy(&ran.stdout),
            expected,
            "{}",
            String::from_utf8_lossy(&ran.stderr)
        );
        let shown = output(Command::new(&oxeon).arg("inspect").arg(&exe));
        let shown = String::from_utf8_lossy(&shown.stdout);
        assert!(
            shown.contains("files:    2 files (12 bytes), read-only in assets"),
            "{shown}"
        );
        remove_file(&exe);
    }
}

/// `oxeon run` on a file in a package gives it the package's bundled
/// files too, as `oxeon run` in the package does; and in a workspace, a
/// member's `include` is from its own folder, though its `[sandbox]` is
/// the workspace's.
#[test]
fn bundled_files_for_a_file_and_a_member() {
    let d = Fresh::new("bundled-file");
    let ws = d.0.join("ws");
    write(
        &ws.join("Oxeon.toml"),
        "[workspace]\nmembers = [\"app\"]\n\n[sandbox]\nfuel = \"unlimited\"\n",
    );
    let pkg = ws.join("app");
    write(
        &pkg.join("Oxeon.toml"),
        "[package]\nname = \"app\"\ninclude = [\"assets\"]\n",
    );
    write(&pkg.join("src/main.ox"), BUNDLED);
    write(&pkg.join("assets/words.txt"), "one\ntwo\n");
    write(&pkg.join("assets/sub/x.txt"), "deep");
    let expected = "2 [\"sub\", \"words.txt\"] deep Err(PermissionDenied)\n";
    let oxeon = PathBuf::from(env!("CARGO_BIN_EXE_oxeon"));
    let runs = [
        output(
            Command::new(&oxeon)
                .current_dir(&pkg)
                .args(["run", "src/main.ox"]),
        ),
        output(Command::new(&oxeon).current_dir(&ws).arg("run")),
    ];
    for ran in runs {
        assert_eq!(
            String::from_utf8_lossy(&ran.stdout),
            expected,
            "{}",
            String::from_utf8_lossy(&ran.stderr)
        );
    }
}

const BUNDLED: &str = r#"use std::fs;
fn main() {
    let words = fs::read_to_string("assets/words.txt").unwrap();
    let mut names: Vec<String> = fs::read_dir("assets")
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    let deep = fs::read_to_string("assets/sub/x.txt").unwrap();
    let wrote = fs::write("assets/new.txt", "x").map_err(|e| e.kind());
    println!("{} {:?} {} {:?}", words.lines().count(), names, deep, wrote);
}
"#;

/// A panic hook (`std::panic::set_hook`) shows an executable's panic: only
/// what it prints, then status 101, as Rust's. On the runner and on a copy
/// of `oxeon` alike.
#[test]
fn a_panic_hook_shows_the_panic() {
    let d = Fresh::new("hook");
    let pkg = package(&d.0, "app", "", HOOKED, &[]);
    let oxeon = PathBuf::from(env!("CARGO_BIN_EXE_oxeon"));
    let runner = oxeon.with_file_name(format!("oxeon-standalone{}", std::env::consts::EXE_SUFFIX));
    let alone = d.0.join("alone").join(oxeon.file_name().unwrap());
    std::fs::create_dir_all(alone.parent().unwrap()).unwrap();
    std::fs::copy(&oxeon, &alone).unwrap();
    let mut builders = vec![alone];
    if runner.is_file() {
        builders.push(oxeon);
    }
    for builder in builders {
        let (_, (code, out, err)) = build_and_run(&builder, &pkg, &[], "");
        assert_eq!(
            (code, out.as_str(), err.as_str()),
            (
                Some(101),
                "before\n",
                "custom: index out of bounds: the len is 0 but the index is 2\n"
            )
        );
    }
}

/// An executable's panic says how to see its backtrace, and with
/// `RUST_BACKTRACE=1` shows it, as Rust's do: each function, innermost
/// first, and where it is.
#[test]
fn a_panic_shows_its_backtrace_when_asked() {
    let d = Fresh::new("backtrace");
    let pkg = package(&d.0, "app", "", UNWIND, &[]);
    let oxeon = PathBuf::from(env!("CARGO_BIN_EXE_oxeon"));
    let built = output(Command::new(&oxeon).current_dir(&pkg).arg("build"));
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let exe = pkg.join(format!("target/app{}", std::env::consts::EXE_SUFFIX));
    let run = |backtrace: Option<&str>| {
        let mut cmd = Command::new(&exe);
        match backtrace {
            Some(value) => cmd.env("RUST_BACKTRACE", value),
            None => cmd.env_remove("RUST_BACKTRACE"),
        };
        let out = output(&mut cmd);
        assert_eq!(out.status.code(), Some(101));
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    // (With the platform's separator, as Rust shows a path.)
    let file = Path::new("src").join("main.ox").display().to_string();
    let at = format!(
        "app: panicked at {file}:11:5: index out of bounds: the len is 0 but the index is 3\n"
    );
    for off in [None, Some("0")] {
        assert_eq!(
            run(off),
            format!(
                "{at}note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n"
            )
        );
    }
    assert_eq!(
        run(Some("1")),
        format!(
            "{at}stack backtrace:\n   0: deeper\n             at {file}:11:5\n   1: main\n             at {file}:18:20\n"
        )
    );
}

const HOOKED: &str = r#"fn main() {
    std::panic::set_hook(Box::new(|info| {
        eprintln!("custom: {}", info.payload_as_str().unwrap_or("?"));
    }));
    println!("before");
    let v: Vec<u8> = Vec::new();
    println!("{}", v[2]);
}
"#;

/// `--runner` must name an `oxeon-standalone` of this version.
#[test]
fn the_runner_given_is_checked() {
    let d = Fresh::new("given");
    let pkg = package(&d.0, "app", "", "fn main() {}\n", &[]);
    let oxeon = env!("CARGO_BIN_EXE_oxeon");
    let build = |runner: &Path| {
        let out = Command::new(oxeon)
            .current_dir(&pkg)
            .arg("build")
            .arg("--runner")
            .arg(runner)
            .output()
            .expect("oxeon runs");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (ok, err) = build(&d.0.join("missing"));
    assert!(!ok);
    assert!(err.contains("could not read the runner"), "{err}");
    // `oxeon` itself isn't one.
    let (ok, err) = build(Path::new(oxeon));
    assert!(!ok);
    assert!(err.contains("isn't an oxeon-standalone runner"), "{err}");
    // One of another version names both.
    let other = d.0.join("old-runner");
    write(&other, "OXEON-STANDALONE-RUNNER v0.0.1 format 2\n");
    let (ok, err) = build(&other);
    assert!(!ok);
    assert!(
        err.contains("is oxeon-standalone 0.0.1 (format 2), but this is oxeon"),
        "{err}"
    );
}

/// `--target` builds for another platform, on a runner given for it: the
/// code is compiled for that platform's processor, into
/// `target/<triple>/`, and a runner for another platform is refused.
#[test]
fn builds_for_another_platform() {
    let d = Fresh::new("target");
    let pkg = package(&d.0, "app", "", "fn main() {}\n", &[]);
    let build = |args: &[&str]| {
        let out = output(
            Command::new(env!("CARGO_BIN_EXE_oxeon"))
                .current_dir(&pkg)
                // Nothing cached, and a download that can't succeed.
                .env("OXEON_HOME", d.0.join("home"))
                .env("OXEON_RUNNER_URL", "http://127.0.0.1:9")
                .arg("build")
                .args(args),
        );
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    // A runner for each platform, as far as `oxeon build` reads one: its
    // marker (none of these could run here anyway).
    let runner = |platform: &str| {
        let path = d.0.join(format!("runner-{platform}"));
        write(
            &path,
            &format!(
                "OXEON-STANDALONE-RUNNER v{} format {} for {platform}\n",
                env!("CARGO_PKG_VERSION"),
                oxeon_standalone::VERSION
            ),
        );
        path.to_str().unwrap().to_owned()
    };
    let here = oxeon_standalone::platform();
    let (triple, platform) = oxeon_standalone::TARGETS
        .iter()
        .copied()
        .find(|(_, p)| *p != here && *p != "x86_64-windows")
        .unwrap();
    let (ok, err) = build(&["--target", triple]);
    assert!(!ok);
    // A version released with runners (its digests in runners.toml, from
    // the release's pull request on) downloads one; an earlier one says so.
    let digests = include_str!("../runners.toml");
    let released = digests.contains(&format!("version = \"{}\"", env!("CARGO_PKG_VERSION")))
        && digests.contains(&format!("\"{triple}\""));
    if released {
        assert!(
            err.contains(&format!(
                "could not download http://127.0.0.1:9/v{}/",
                env!("CARGO_PKG_VERSION")
            )),
            "{err}"
        );
    } else {
        assert!(
            err.contains(&format!(
                "there's no runner for {platform} here, and oxeon {} wasn't released with one to download: give one with `--runner <path>`",
                env!("CARGO_PKG_VERSION")
            )),
            "{err}"
        );
    }
    let (ok, err) = build(&["--target", "riscv64gc-unknown-linux-gnu"]);
    assert!(!ok);
    assert!(
        err.contains("doesn't build for `riscv64gc-unknown-linux-gnu`"),
        "{err}"
    );
    let (ok, err) = build(&[
        "--target",
        "x86_64-pc-windows-msvc",
        "--runner",
        &runner(platform),
    ]);
    assert!(!ok);
    assert!(
        err.contains(&format!("is for {platform}, not x86_64-windows")),
        "{err}"
    );
    // ELF's numbers for the processors (Wasmtime's code is ELF everywhere).
    let machine = |platform: &str| {
        if platform.starts_with("aarch64") {
            183
        } else {
            62
        }
    };
    for (triple, platform, file) in [
        (triple, platform, "app"),
        ("x86_64-pc-windows-msvc", "x86_64-windows", "app.exe"),
    ] {
        let (ok, err) = build(&["--target", triple, "--runner", &runner(platform)]);
        assert!(ok, "{err}");
        let exe = pkg.join("target").join(triple).join(file);
        let bytes = std::fs::read(&exe).unwrap();
        let elf = bytes.windows(4).position(|w| w == b"\x7fELF").unwrap();
        assert_eq!(
            u16::from_le_bytes([bytes[elf + 18], bytes[elf + 19]]),
            machine(platform),
            "{triple}"
        );
        let inspected = output(
            Command::new(env!("CARGO_BIN_EXE_oxeon"))
                .arg("inspect")
                .arg(&exe),
        );
        let text = String::from_utf8_lossy(&inspected.stdout);
        let version = env!("CARGO_PKG_VERSION");
        assert!(
            text.contains(&format!("built by: oxeon {version}, for {platform}\nrunner:   oxeon-standalone {version}, for {platform}\n")),
            "{text}"
        );
    }
}

/// `runners.toml`, the digests of the runners released with this version
/// (written by `scripts/runner-digests.sh`): a SHA-256 for targets
/// `oxeon build --target` builds for, and of this version when there are
/// any, so that a version bump without its runners' digests fails here.
#[test]
fn released_runner_digests_are_well_formed() {
    let file: toml::Table = include_str!("../runners.toml").parse().unwrap();
    let mut keys: Vec<&String> = file.keys().collect();
    keys.sort();
    assert_eq!(keys, ["game-sha256", "sha256", "version"]);
    let digests: Vec<(&String, &toml::Value)> = file["sha256"]
        .as_table()
        .unwrap()
        .iter()
        .chain(file["game-sha256"].as_table().unwrap())
        .collect();
    if !digests.is_empty() {
        assert_eq!(
            file["version"].as_str(),
            Some(env!("CARGO_PKG_VERSION")),
            "runners.toml has another version's digests: write this one's with scripts/runner-digests.sh"
        );
    }
    for (triple, digest) in digests {
        assert!(
            oxeon_standalone::TARGETS.iter().any(|(t, _)| t == triple),
            "{triple}"
        );
        let digest = digest.as_str().unwrap();
        assert!(
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "{triple}: {digest}"
        );
    }
}

/// `oxeon inspect` and `OXEON_INSPECT=1` say what an executable carries
/// without running it: the program, who built it, the runner and the
/// sandbox.
#[test]
fn inspect_shows_the_program_and_its_sandbox() {
    let d = Fresh::new("inspect");
    let oxeon = PathBuf::from(env!("CARGO_BIN_EXE_oxeon"));
    let runner = oxeon.with_file_name(format!("oxeon-standalone{}", std::env::consts::EXE_SUFFIX));
    let alone = d.0.join("alone").join(oxeon.file_name().unwrap());
    std::fs::create_dir_all(alone.parent().unwrap()).unwrap();
    std::fs::copy(&oxeon, &alone).unwrap();
    let sandbox = "fuel = \"unlimited\"\nmax_memory = \"16MiB\"\nseed = 42\nallow = [\"log\", \"args\", \"clock\"]\nenv = [\"HOME\"]\nfs = { read = [\"assets\"], write = [\"data\"] }\nnet = { connect = [\"example.com:443\", \"localhost:*\"], listen = [\"127.0.0.1:8080\"] }\nthreads = 4\nprocess = [\"git\", \"./tools/build.sh\"]\n";
    // It would print, and fail without `assets`: neither happens.
    let pkg = package(
        &d.0,
        "app",
        sandbox,
        "fn main() {\n    println!(\"ran\");\n}\n",
        &[],
    );
    let exe = pkg.join(format!("target/app{}", std::env::consts::EXE_SUFFIX));
    let version = env!("CARGO_PKG_VERSION");
    let platform = format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS);
    let mut builders = vec![(&alone, "a copy of oxeon, with the compiler".to_owned())];
    if runner.is_file() {
        builders.push((
            &oxeon,
            format!("oxeon-standalone {version}, for {platform}"),
        ));
    }
    for (builder, on) in builders {
        let built = output(Command::new(builder).current_dir(&pkg).arg("build"));
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let inspected = Command::new(&oxeon)
            .arg("inspect")
            .arg(&exe)
            .output()
            .unwrap();
        assert!(
            inspected.status.success(),
            "{}",
            String::from_utf8_lossy(&inspected.stderr)
        );
        let text = String::from_utf8(inspected.stdout).unwrap();
        // The sizes depend on the build.
        let lines: Vec<&str> = text.lines().filter(|l| !l.starts_with("size:")).collect();
        assert_eq!(
            lines,
            [
                "program:  app",
                &format!("built by: oxeon {version}, for {platform}"),
                &format!("runner:   {on}"),
                "sandbox:",
                "  fuel:   unlimited",
                "  memory: up to 16 MiB",
                "  seed:   42",
                "  allow:  log, args, clock",
                "  env:    HOME",
                "  fs:     assets (read), data (read and write)",
                "  net:    example.com:443 (connect), localhost:* (connect), 127.0.0.1:8080 (listen)",
                "  threads: 4",
                "  process: git, ./tools/build.sh",
            ],
            "{text}"
        );
        assert!(
            text.contains(" module, ") && text.contains(" compiled code)"),
            "{text}"
        );
        // The executable says the same of itself, and doesn't run.
        let itself = Command::new(&exe)
            .current_dir(&pkg)
            .env("OXEON_INSPECT", "1")
            .output()
            .unwrap();
        assert!(
            itself.status.success(),
            "{}",
            String::from_utf8_lossy(&itself.stderr)
        );
        assert_eq!(String::from_utf8(itself.stdout).unwrap(), text);
    }
    // `oxeon` itself carries no program; the runner alone says it's one.
    let not = Command::new(&oxeon)
        .arg("inspect")
        .arg(&oxeon)
        .output()
        .unwrap();
    assert!(!not.status.success());
    assert!(
        String::from_utf8_lossy(&not.stderr).contains("isn't a program built by `oxeon build`"),
        "{}",
        String::from_utf8_lossy(&not.stderr)
    );
    if runner.is_file() {
        let bare = Command::new(&oxeon)
            .arg("inspect")
            .arg(&runner)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8(bare.stdout).unwrap(),
            format!("oxeon-standalone {version}, for {platform}, without a program\n")
        );
    }
}

/// `[run]`'s function is checked when the program is built, and `oxeon
/// inspect` says how its frames run.
#[test]
fn frame_loops_are_checked_and_shown() {
    let d = Fresh::new("frames");
    let oxeon = PathBuf::from(env!("CARGO_BIN_EXE_oxeon"));
    let build = |run: &str| {
        let pkg = package(&d.0, "app", &format!("\n[run]\n{run}"), FRAMES, &[]);
        let out = output(Command::new(&oxeon).current_dir(&pkg).arg("build"));
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
            pkg,
        )
    };
    let (ok, err, _) = build("function = \"nope\"\n");
    assert!(
        !ok && err.contains("`[run] function` is `nope`, which isn't a compiled function"),
        "{err}"
    );
    let (ok, err, _) = build("function = \"frame\"\nfps = 2000\n");
    assert!(!ok && err.contains("from more than 0 to 1000"), "{err}");
    let (ok, err, pkg) = build("function = \"frame\"\nfps = 30\n");
    assert!(ok, "{err}");
    let exe = pkg.join(format!("target/app{}", std::env::consts::EXE_SUFFIX));
    let out = output(Command::new(&oxeon).arg("inspect").arg(&exe));
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(
        shown.contains("runs:     `frame` 30 times a second, until it's stopped\n"),
        "{shown}"
    );
    // `oxeon run` runs the frames too, with its options' count.
    let out = output(
        Command::new(&oxeon)
            .current_dir(&pkg)
            .args(["run", "--frames", "2"]),
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "frame 0 [] 59997\nframe 1 [0] 59997\n"
    );
}
