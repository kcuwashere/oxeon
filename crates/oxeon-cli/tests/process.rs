//! Programs running others (`std::process::Command`): only those their
//! sandbox lists (`process = [..]`, `oxeon run --process`), by name in the
//! system's folders or by path, without a shell, with a clean environment.
//! The program they run here is `oxeon` itself, granted by its path (which
//! the program gets as its argument), which every platform the tests run
//! on has.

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
        // One that prints what it was given of its environment.
        std::fs::write(
            dir.join("work/env.ox"),
            r#"fn main() {
    let path = std::env::var("PATH").unwrap();
    let sep = if path.contains(';') { ';' } else { ':' };
    let fixed = path.split(sep).all(|d| {
        d.starts_with("/usr/") || d == "/bin" || d == "/opt/homebrew/bin" || d.to_lowercase().contains("windows")
    });
    println!("PATH is fixed: {fixed}");
    for key in ["GRANTED", "SECRET", "SET"] {
        println!("{key}: {:?}", std::env::var(key));
    }
}
"#,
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

/// `oxeon ARGS` in `dir`, with `GRANTED` and `SECRET` set.
fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(oxeon())
        .current_dir(dir)
        .args(args)
        .env("NO_COLOR", "1")
        .env("GRANTED", "g")
        .env("SECRET", "s")
        .output()
        .expect("oxeon runs")
}

/// `oxeon run OPTIONS FILE -- <oxeon>`, with `oxeon` granted by its path:
/// what the programs here run, named by their first argument.
fn run_granted(dir: &Path, options: &[&str], file: &str) -> Output {
    let exe = oxeon().display().to_string();
    let args = [
        &["run", "--process", &exe][..],
        options,
        &[file, "--", &exe],
    ]
    .concat();
    run(dir, &args)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

const PROGRAM: &str = r#"use std::io::Write;
use std::process::{Command, Stdio};

fn main() {
    let oxeon = std::env::args().nth(1).unwrap();
    // A program granted by its path, with an argument.
    let out = Command::new(&oxeon).arg("--version").output().unwrap();
    let version = String::from_utf8_lossy(&out.stdout);
    println!("{} {}", out.status.success(), version.starts_with("oxeon "));
    // Its input and output piped, in one of the program's directories.
    let mut child = Command::new(&oxeon)
        .args(["run", "upper.ox", "--allow", "log,stdin"])
        .current_dir("work")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"hello there\n").unwrap();
    let out = child.wait_with_output().unwrap();
    print!("{} {}", out.status, String::from_utf8_lossy(&out.stdout));
    // Sharing the program's output, in order with it.
    println!("before");
    let status = Command::new(&oxeon)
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
    match Command::new("oxeon").arg("--version").output() {
        Ok(_) => println!("by name ran"),
        Err(e) => println!("by name: {:?}", e.kind()),
    }
    for key in ["LD_PRELOAD", "PATH", "BASH_ENV", "git_config_count"] {
        match Command::new(&oxeon).env(key, "x").output() {
            Ok(_) => println!("{key} ran"),
            Err(e) => println!("{key}: {:?}", e.kind()),
        }
    }
    // A name with `=` would set another variable than the one checked.
    for key in ["NODE_OPTIONS=--require=x.js", ""] {
        match Command::new(&oxeon).env(key, "").output() {
            Ok(_) => println!("{key:?} ran"),
            Err(e) => println!("{key:?}: {:?}", e.kind()),
        }
    }
    match Command::new(&oxeon).env_remove("PATH").output() {
        Ok(_) => println!("removing PATH ran"),
        Err(e) => println!("removing PATH: {:?}", e.kind()),
    }
    for dir in ["work/..", "/"] {
        match Command::new(&oxeon).current_dir(dir).output() {
            Ok(_) => println!("{dir} ran"),
            Err(e) => println!("{dir}: {:?}", e.kind()),
        }
    }
    // What the child's environment holds: the fixed PATH (not the host's),
    // the variables the program was granted, and what it set; not the
    // others of the host's.
    let out = Command::new(&oxeon)
        .args(["run", "--allow", "log", "--env", "PATH", "--env", "GRANTED"])
        .args(["--env", "SECRET", "--env", "SET", "env.ox"])
        .current_dir("work")
        .env("SET", "x")
        .output()
        .unwrap();
    print!("{}", String::from_utf8_lossy(&out.stdout));
    // `env_clear` leaves the fixed PATH.
    let out = Command::new(&oxeon)
        .args(["run", "--allow", "log", "--env", "PATH", "--env", "GRANTED"])
        .args(["--env", "SECRET", "--env", "SET", "env.ox"])
        .current_dir("work")
        .env_clear()
        .output()
        .unwrap();
    print!("{}", String::from_utf8_lossy(&out.stdout));
}
"#;

const RAN: &str = "true true
exit status: 0 HELLO THERE
before
the child
after: Some(3) false
rustc: PermissionDenied
by name: PermissionDenied
LD_PRELOAD: PermissionDenied
PATH: PermissionDenied
BASH_ENV: PermissionDenied
git_config_count: PermissionDenied
\"NODE_OPTIONS=--require=x.js\": InvalidInput
\"\": InvalidInput
removing PATH: PermissionDenied
work/..: PermissionDenied
/: PermissionDenied
PATH is fixed: true
GRANTED: Ok(\"g\")
SECRET: Err(NotPresent)
SET: Ok(\"x\")
PATH is fixed: true
GRANTED: Err(NotPresent)
SECRET: Err(NotPresent)
SET: Err(NotPresent)
";

/// `[sandbox] process` lists what the program may run.
#[test]
fn runs_what_the_sandbox_lists() {
    let d = Fresh::new("manifest");
    std::fs::write(d.0.join("main.ox"), PROGRAM).unwrap();
    std::fs::write(
        d.0.join("Oxeon.toml"),
        "[sandbox]\nallow = [\"log\", \"args\"]\nenv = [\"GRANTED\"]\nfs = { read = [\"work\"] }\n",
    )
    .unwrap();
    let out = run_granted(&d.0, &[], "main.ox");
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

/// A program granted by path in a folder it may write could write the
/// program before running it: the two grants are refused together, before
/// it runs, as is any folder of the children's `PATH` it may write.
#[test]
fn a_tool_in_a_writable_folder_is_refused() {
    let d = Fresh::new("writable");
    std::fs::write(d.0.join("main.ox"), PROGRAM).unwrap();
    std::fs::create_dir_all(d.0.join("tools")).unwrap();
    std::fs::write(d.0.join("tools/build.sh"), "").unwrap();
    for (fs, refused) in [
        ("fs = { write = [\".\"] }", Some("`.`")),
        ("fs = { write = [\"tools\"] }", Some("`tools`")),
        ("fs = { read = [\".\"], write = [\"work\"] }", None),
    ] {
        std::fs::write(
            d.0.join("Oxeon.toml"),
            format!("[sandbox]\nprocess = [\"./tools/build.sh\"]\n{fs}\n"),
        )
        .unwrap();
        let out = run(&d.0, &["run", "main.ox"]);
        let err = text(&out.stderr);
        match refused {
            Some(dir) => assert!(
                !out.status.success()
                    && text(&out.stdout).is_empty()
                    && err.contains(&format!(
                        "`./tools/build.sh` in `process` lies in {dir}, which `fs` lets the program write"
                    )),
                "{fs}: {err}"
            ),
            None => assert!(!err.contains("lets the program write"), "{fs}: {err}"),
        }
    }
    // A name found on the host's `PATH` in a folder the program may write.
    std::fs::create_dir_all(d.0.join("bin")).unwrap();
    let tool = format!("mytool{}", std::env::consts::EXE_SUFFIX);
    std::fs::write(d.0.join("bin").join(&tool), "").unwrap();
    std::fs::write(
        d.0.join("Oxeon.toml"),
        "[sandbox]\nprocess = [\"mytool\"]\nfs = { write = [\"bin\"] }\n",
    )
    .unwrap();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path =
        std::env::join_paths(std::iter::once(d.0.join("bin")).chain(std::env::split_paths(&path)))
            .unwrap();
    let out = Command::new(oxeon())
        .current_dir(&d.0)
        .args(["run", "main.ox"])
        .env("PATH", path)
        .output()
        .unwrap();
    let err = text(&out.stderr);
    assert!(
        !out.status.success()
            && err.contains("`mytool` in `process`, found on the `PATH` at `")
            && err.contains("lies in `bin`, which `fs` lets the program write"),
        "{err}"
    );
    // A folder the children's commands are found in.
    let out = run_granted(&d.0, &["--fs-write", "/usr/bin"], "main.ox");
    let err = text(&out.stderr);
    #[cfg(unix)]
    assert!(
        !out.status.success() && err.contains("where `process` finds commands by name"),
        "{err}"
    );
}

/// A child shares the program's input only if the program has it.
#[test]
fn a_child_shares_the_input_the_program_has() {
    let d = Fresh::new("stdin");
    std::fs::write(
        d.0.join("main.ox"),
        "fn main() {\n    let oxeon = std::env::args().nth(1).unwrap();\n    let s = std::process::Command::new(&oxeon).args([\"run\", \"work/upper.ox\", \"--allow\", \"log,stdin\"]).status().unwrap();\n    println!(\"{}\", s.success());\n}\n",
    )
    .unwrap();
    let exe = oxeon().display().to_string();
    for (allow, shown) in [("log,args", "true\n"), ("log,args,stdin", "ABC\ntrue\n")] {
        let mut child = Command::new(oxeon())
            .current_dir(&d.0)
            .args([
                "run",
                "--allow",
                allow,
                "--process",
                &exe,
                "main.ox",
                "--",
                &exe,
            ])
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
        "fn main() {\n    let oxeon = std::env::args().nth(1).unwrap();\n    let small = std::process::Command::new(&oxeon).args([\"--version\"]).output().unwrap();\n    println!(\"{}\", small.stdout.len() > 5);\n    match std::process::Command::new(&oxeon).args([\"run\", \"--fuel\", \"unlimited\", \"work/big.ox\"]).output() {\n        Ok(o) => println!(\"{} bytes\", o.stdout.len()),\n        Err(e) => println!(\"{:?}\", e.kind()),\n    }\n}\n",
    )
    .unwrap();
    let out = run_granted(
        &d.0,
        &["--max-memory", "8MiB", "--allow", "log,args"],
        "main.ox",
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
        "use std::process::{Command, Stdio};\nfn main() {\n    let oxeon = std::env::args().nth(1).unwrap();\n    let mut kids = Vec::new();\n    for _ in 0..256 {\n        kids.push(Command::new(&oxeon).arg(\"--version\").stdout(Stdio::null()).spawn().unwrap());\n    }\n    println!(\"{:?}\", Command::new(&oxeon).arg(\"--version\").spawn().map(|_| ()).map_err(|e| e.kind()));\n    for mut k in kids {\n        k.wait().unwrap();\n    }\n    println!(\"{}\", Command::new(&oxeon).arg(\"--version\").output().unwrap().status.success());\n}\n",
    )
    .unwrap();
    let out = run_granted(
        &d.0,
        &["--fuel", "unlimited", "--allow", "log,args"],
        "main.ox",
    );
    assert_eq!(
        text(&out.stdout),
        "Err(WouldBlock)\ntrue\n",
        "{}",
        text(&out.stderr)
    );
}

/// One child's output as another's input (`Stdio::from(ChildStdout)`), and
/// what a command was given (`get_args`, `get_envs`).
#[test]
fn a_pipe_between_children() {
    let d = Fresh::new("pipe");
    std::fs::write(
        d.0.join("main.ox"),
        r#"use std::process::{Command, Stdio};

fn main() {
    let oxeon = std::env::args().nth(1).unwrap();
    let mut version = Command::new(&oxeon);
    version.arg("--version").env("ZED", "1").env_remove("HOME").env("ALPHA", "x");
    let args: Vec<_> = version.get_args().collect();
    let envs: Vec<_> = version.get_envs().collect();
    println!("{:?} {} {:?}", args, version.get_args().len(), envs);
    let mut first = version.stdout(Stdio::piped()).spawn().unwrap();
    let out = first.stdout.take().unwrap();
    let upper = Command::new(&oxeon)
        .args(["run", "upper.ox", "--allow", "log,stdin"])
        .current_dir("work")
        .stdin(Stdio::from(out))
        .output()
        .unwrap();
    println!("{}", first.wait().unwrap().success());
    print!("{}", String::from_utf8_lossy(&upper.stdout));
}
"#,
    )
    .unwrap();
    std::fs::write(
        d.0.join("Oxeon.toml"),
        "[sandbox]\nallow = [\"log\", \"args\"]\nfs = { read = [\"work\"] }\n",
    )
    .unwrap();
    let out = run_granted(&d.0, &[], "main.ox");
    let stdout = text(&out.stdout);
    let mut lines = stdout.lines();
    assert_eq!(
        lines.next(),
        Some(r#"["--version"] 1 [("ALPHA", Some("x")), ("HOME", None), ("ZED", Some("1"))]"#),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(lines.next(), Some("true"));
    assert!(
        lines.next().is_some_and(|l| l.starts_with("OXEON ")),
        "{stdout}{}",
        text(&out.stderr)
    );
}

/// A command given another child's pipe keeps it, as Rust's does: started
/// twice, both children read from that pipe, and the second isn't handed
/// the first one's output (whose handle once took the pipe's place).
#[test]
fn a_pipe_given_to_a_command_started_twice() {
    let d = Fresh::new("pipe-twice");
    std::fs::write(
        d.0.join("main.ox"),
        r#"use std::process::{Command, Stdio};

fn main() {
    let oxeon = std::env::args().nth(1).unwrap();
    let mut first = Command::new(&oxeon).arg("--version").stdout(Stdio::piped()).spawn().unwrap();
    let out = first.stdout.take().unwrap();
    let mut upper = Command::new(&oxeon);
    upper
        .args(["run", "upper.ox", "--allow", "log,stdin"])
        .current_dir("work")
        .stdin(Stdio::from(out))
        .stdout(Stdio::piped());
    let one = upper.spawn().unwrap();
    let two = upper.spawn().unwrap();
    drop(upper);
    let one = one.wait_with_output().unwrap();
    let two = two.wait_with_output().unwrap();
    println!("{}", first.wait().unwrap().success());
    println!("{} {}", one.status.success(), two.status.success());
    print!("{}{}", String::from_utf8_lossy(&one.stdout), String::from_utf8_lossy(&two.stdout));
}
"#,
    )
    .unwrap();
    std::fs::write(
        d.0.join("Oxeon.toml"),
        "[sandbox]\nallow = [\"log\", \"args\"]\nfs = { read = [\"work\"] }\n",
    )
    .unwrap();
    let out = run_granted(&d.0, &[], "main.ox");
    let stdout = text(&out.stdout);
    let mut lines = stdout.lines();
    assert_eq!(lines.next(), Some("true"), "{stdout}{}", text(&out.stderr));
    assert_eq!(
        lines.next(),
        Some("true true"),
        "{stdout}{}",
        text(&out.stderr)
    );
    assert!(
        lines.next().is_some_and(|l| l.starts_with("OXEON ")),
        "{stdout}{}",
        text(&out.stderr)
    );
    assert_eq!(lines.next(), None, "{stdout}");
}

/// `std::process::id()` needs no grant; `main` returning an `ExitCode`
/// ends with its status; `abort()` ends the program as Rust's does (by
/// `SIGABRT` on Unix, with status 3 on Windows), even in a thread or
/// `catch_unwind`, printing nothing.
#[test]
fn ids_exit_codes_and_aborts() {
    let d = Fresh::new("ends");
    let write = |name: &str, src: &str| std::fs::write(d.0.join(name), src).unwrap();
    write(
        "code.ox",
        "use std::process::ExitCode;\nfn main() -> ExitCode {\n    println!(\"{} {:?}\", std::process::id() > 0, ExitCode::from(7));\n    for n in 0..5 {\n        if n == 2 {\n            return ExitCode::from(4);\n        }\n    }\n    ExitCode::SUCCESS\n}\n",
    );
    write(
        "ok.ox",
        "fn main() -> std::process::ExitCode {\n    std::process::ExitCode::SUCCESS\n}\n",
    );
    write(
        "abort.ox",
        "fn main() {\n    println!(\"before\");\n    std::process::abort();\n}\n",
    );
    write(
        "thread.ox",
        "fn main() {\n    let r = std::panic::catch_unwind(|| {\n        let h = std::thread::spawn(|| std::process::abort());\n        let _ = h.join();\n    });\n    println!(\"never {}\", r.is_err());\n}\n",
    );
    let out = run(&d.0, &["run", "code.ox"]);
    assert_eq!(
        (text(&out.stdout), out.status.code()),
        ("true ExitCode(unix_exit_status(7))\n".to_owned(), Some(4)),
        "{}",
        text(&out.stderr)
    );
    let out = run(&d.0, &["run", "ok.ox"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    for (file, args, printed) in [
        ("abort.ox", &[][..], "before\n"),
        ("thread.ox", &["--threads", "1"][..], ""),
    ] {
        let out = run(&d.0, &[&["run", file][..], args].concat());
        assert_eq!(text(&out.stdout), printed, "{file}");
        assert_eq!(text(&out.stderr), "", "{file}");
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(out.status.signal(), Some(6), "{file}: {:?}", out.status);
        }
        // Rust's `abort` on Windows is a fast fail, whose status varies.
        #[cfg(windows)]
        assert!(!out.status.success(), "{file}");
    }
}
