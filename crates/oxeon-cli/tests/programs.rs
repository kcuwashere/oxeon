//! The reference programs in `examples/programs/` (see docs/PROGRAMS.md):
//! each is valid Rust, and `oxeon run` gives what the same program built by
//! rustc gives: its output and exit status, for each case below.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// One run of a program: its arguments, standard input, and what it
/// prints and exits with.
struct Case {
    program: &'static str,
    args: &'static [&'static str],
    stdin: &'static str,
    stdout: &'static str,
    status: i32,
}

const CASES: &[Case] = &[
    Case {
        program: "wc",
        args: &["data/poem.txt", "data/list.txt"],
        stdin: "",
        stdout: "      4      13      71 data/poem.txt\n      4       6      28 data/list.txt\n      8      19      99 total\n",
        status: 0,
    },
    Case {
        program: "wc",
        args: &[],
        stdin: "a b c\nd\n",
        stdout: "      2       4       8\n",
        status: 0,
    },
    Case {
        program: "wc",
        args: &["data/missing.txt"],
        stdin: "",
        stdout: "",
        status: 1,
    },
    Case {
        program: "grep",
        args: &["fox", "data"],
        stdin: "",
        stdout: "data/fox.txt:1:The quick brown fox\ndata/notes/old/archive.txt:2:foxes and hounds\ndata/notes/today.md:1:A fox, again.\n",
        status: 0,
    },
    Case {
        program: "grep",
        args: &["lazy", "data/fox.txt"],
        stdin: "",
        stdout: "data/fox.txt:3:the lazy dog.\n",
        status: 0,
    },
    Case {
        program: "grep",
        args: &["unicorn", "data"],
        stdin: "",
        stdout: "",
        status: 1,
    },
];

fn programs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/programs")
}

/// Runs `cmd` in `dir` with `case`'s arguments and input: what it printed,
/// and its exit status.
fn run(mut cmd: Command, dir: &Path, case: &Case) -> (String, i32) {
    let mut child = cmd
        .args(case.args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the program runs");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(case.stdin.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

/// Each program prints what it should and exits as it should, run by
/// `oxeon run` with the grants in its `Oxeon.toml`.
#[test]
fn reference_programs_run() {
    for case in CASES {
        let dir = programs().join(case.program);
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_oxeon"));
        cmd.arg("run").arg(format!("{}.ox", case.program)).arg("--");
        let got = run(cmd, &dir, case);
        assert_eq!(
            got,
            (case.stdout.to_owned(), case.status),
            "`{}` {:?}",
            case.program,
            case.args
        );
    }
}

/// The same programs built by rustc give the same. (Unix only: Rust joins
/// paths with `\` on Windows, and Oxeon, as WASI, with `/`.)
#[cfg(unix)]
#[test]
fn reference_programs_are_rust() {
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("programs");
    std::fs::create_dir_all(&out).unwrap();
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_owned());
    let mut built = std::collections::HashMap::new();
    for case in CASES {
        let exe = built.entry(case.program).or_insert_with(|| {
            let exe = out.join(case.program);
            let status = Command::new(&rustc)
                .args(["--edition", "2021", "-o"])
                .arg(&exe)
                .arg(
                    programs()
                        .join(case.program)
                        .join(format!("{}.ox", case.program)),
                )
                .status()
                .expect("rustc runs");
            assert!(status.success(), "rustc failed on `{}`", case.program);
            exe
        });
        let native = run(Command::new(&*exe), &programs().join(case.program), case);
        assert_eq!(
            native,
            (case.stdout.to_owned(), case.status),
            "`{}` {:?} built by rustc",
            case.program,
            case.args
        );
    }
}
