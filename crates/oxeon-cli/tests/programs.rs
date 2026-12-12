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
    /// Lines standard error must contain (a panic's place and message; the
    /// text around them differs between rustc's and Oxeon's runtimes).
    stderr: &'static [&'static str],
    status: i32,
}

const CASES: &[Case] = &[
    Case {
        program: "wc",
        args: &["data/poem.txt", "data/list.txt"],
        stdin: "",
        stdout: "      4      13      71 data/poem.txt\n      4       6      28 data/list.txt\n      8      19      99 total\n",
        stderr: &[],
        status: 0,
    },
    Case {
        program: "wc",
        args: &[],
        stdin: "a b c\nd\n",
        stdout: "      2       4       8\n",
        stderr: &[],
        status: 0,
    },
    Case {
        program: "wc",
        args: &["data/missing.txt"],
        stdin: "",
        stdout: "",
        stderr: &[],
        status: 1,
    },
    Case {
        program: "census",
        args: &["data/fox.txt", "data/dog.txt", "data/zoo.txt"],
        stdin: "",
        stdout: "     2 lines      9 words  data/dog.txt\n     2 lines      9 words  data/fox.txt\n     1 lines      6 words  data/zoo.txt\n14 distinct words; most common:\n     5 the\n     3 a\n     3 dog\n",
        stderr: &[],
        status: 0,
    },
    Case {
        program: "census",
        args: &["data/zoo.txt", "data/nope.txt"],
        stdin: "",
        stdout: "     1 lines      6 words  data/zoo.txt\n4 distinct words; most common:\n     3 a\n     1 bird\n     1 dog\n",
        stderr: &["census: data/nope.txt"],
        status: 1,
    },
    Case {
        program: "grep",
        args: &["fox", "data"],
        stdin: "",
        stdout: "data/fox.txt:1:The quick brown fox\ndata/notes/old/archive.txt:2:foxes and hounds\ndata/notes/today.md:1:A fox, again.\n",
        stderr: &[],
        status: 0,
    },
    Case {
        program: "grep",
        args: &["lazy", "data/fox.txt"],
        stdin: "",
        stdout: "data/fox.txt:3:the lazy dog.\n",
        stderr: &[],
        status: 0,
    },
    Case {
        program: "grep",
        args: &["unicorn", "data"],
        stdin: "",
        stdout: "",
        stderr: &[],
        status: 1,
    },
    // 3000 ticks without sleeping: 15 MB of jobs through its 4 MiB.
    Case {
        program: "service",
        args: &["3000", "0"],
        stdin: "",
        stdout: "tick 250: 0 queued, 8 clients, 470 done (1218004 bytes), 18 closed
tick 500: 0 queued, 8 clients, 988 done (2558982 bytes), 45 closed
tick 750: 0 queued, 6 clients, 1468 done (3788032 bytes), 72 closed
tick 1000: 4 queued, 8 clients, 1948 done (5035591 bytes), 93 closed
tick 1250: 0 queued, 8 clients, 2401 done (6203066 bytes), 116 closed
tick 1500: 0 queued, 6 clients, 2906 done (7497949 bytes), 143 closed
tick 1750: 0 queued, 7 clients, 3412 done (8803900 bytes), 166 closed
tick 2000: 0 queued, 7 clients, 3908 done (10090591 bytes), 193 closed
tick 2250: 0 queued, 7 clients, 4385 done (11329463 bytes), 216 closed
tick 2500: 0 queued, 8 clients, 4858 done (12595243 bytes), 241 closed
tick 2750: 0 queued, 8 clients, 5368 done (13884170 bytes), 265 closed
tick 3000: 0 queued, 8 clients, 5853 done (15156551 bytes), 288 closed
done: 5853 jobs, 15156551 bytes, checksum b53a015b887e5d5f, 59 orphaned, 296 clients closed
ran at least 3000 ticks' time: true
",
        stderr: &[],
        status: 0,
    },
    // 250 ticks of 1 ms each.
    Case {
        program: "service",
        args: &["250", "1"],
        stdin: "",
        stdout: "tick 250: 0 queued, 8 clients, 470 done (1218004 bytes), 18 closed
done: 470 jobs, 1218004 bytes, checksum a4c44c3a64d01c80, 4 orphaned, 26 clients closed
ran at least 250 ticks' time: true
",
        stderr: &[],
        status: 0,
    },
    Case {
        program: "service",
        args: &["x"],
        stdin: "",
        stdout: "",
        stderr: &[],
        status: 2,
    },
    // A recorded game (its input isn't a terminal): a byte a tick, `.` for
    // none, letters and an arrow key (`ESC [ D`) to turn. It eats three
    // times and hits the wall.
    Case {
        program: "tally",
        args: &[],
        stdin: "100 20 30",
        stdout: "total 150\n",
        stderr: &[],
        status: 0,
    },
    Case {
        program: "tally",
        args: &[],
        stdin: "200 100",
        stdout: "",
        stderr: &["tally.ox:35:18:", "attempt to add with overflow"],
        status: 101,
    },
    Case {
        program: "tally",
        args: &["--checked"],
        stdin: "100 100 60",
        stdout: "overflow after 200, adding 60\n",
        stderr: &[],
        status: 1,
    },
    Case {
        program: "tally",
        args: &["--wrapping"],
        stdin: "200 100",
        stdout: "total 44\n",
        stderr: &[],
        status: 0,
    },
    Case {
        program: "tally",
        args: &[],
        stdin: "7 x",
        stdout: "x: invalid digit found in string\n",
        stderr: &[],
        status: 1,
    },
    Case {
        program: "runner",
        args: &["rustc", "--version"],
        stdin: "",
        stdout: "rustc: exit status: 0\nstdout: 1 lines, first word rustc\nstderr: empty\n",
        stderr: &[],
        status: 0,
    },
    Case {
        program: "runner",
        args: &["rustc", "--no-such-flag"],
        stdin: "",
        stdout: "rustc: exit status: 1\nstdout: 0 lines, first word nothing\nstderr: not empty\n",
        stderr: &[],
        status: 1,
    },
    Case {
        program: "runner",
        args: &["no-such-tool"],
        stdin: "",
        stdout: "no-such-tool: could not start (NotFound)\n",
        stderr: &[],
        status: 127,
    },
    Case {
        program: "snake",
        args: &[],
        stdin: "............w....aas........\x1b[D.................",
        stdout: "score 3
+--------------------+
|                    |
|                    |
|                    |
|                    |
|                    |
|                    |
|                    |
|             *      |
|                    |
|@ooooo              |
+--------------------+
44 ticks, length 6
game over: score 3
",
        stderr: &[],
        status: 0,
    },
    Case {
        program: "snake",
        args: &[],
        stdin: "..xq...",
        stdout: "score 0
+--------------------+
|                 *  |
|                    |
|                    |
|                    |
|                    |
|      oo@           |
|                    |
|                    |
|                    |
|                    |
+--------------------+
3 ticks, length 3
bye: score 0
",
        stderr: &[],
        status: 0,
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
    let stderr = String::from_utf8_lossy(&out.stderr);
    for line in case.stderr {
        assert!(
            stderr.contains(line),
            "`{}` {:?}: standard error lacks {line:?}:\n{stderr}",
            case.program,
            case.args
        );
    }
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

/// A tool the manifest doesn't grant can't be started: `cargo` exists on
/// the machine, but `process` in `runner`'s `Oxeon.toml` lists only `rustc`
/// and `no-such-tool`. (Built by rustc the program has no grants and would run it.)
#[test]
fn a_tool_that_is_not_granted_is_refused() {
    let dir = programs().join("runner");
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .args(["run", "runner.ox", "--", "cargo", "--version"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "cargo: could not start (PermissionDenied)\n"
    );
    assert_eq!(out.status.code(), Some(127));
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

/// The to-do list's session: each step's arguments, what it prints and its
/// exit status, on one `data/todo.json` that the steps share.
const TODO_SESSION: &[(&[&str], &str, i32)] = &[
    (&["list"], "nothing to do\n", 0),
    (&["add", "water the plants", "home"], "added 1\n", 0),
    (
        &["add", "write \"report\"", "work", "urgent"],
        "added 2\n",
        0,
    ),
    (&["add", "fix bike", "home"], "added 3\n", 0),
    (&["done", "2"], "done: write \"report\"\n", 0),
    (
        &["list"],
        "[ ] 1. water the plants #home\n[x] 2. write \"report\" #work #urgent\n[ ] 3. fix bike #home\n",
        0,
    ),
    (&["tags"], "home: 2\n", 0),
    (&["remove", "1"], "removed: water the plants\n", 0),
    (&["done", "9"], "", 1),
    (&["frob"], "", 1),
    (
        &["list"],
        "[x] 2. write \"report\" #work #urgent\n[ ] 3. fix bike #home\n",
        0,
    ),
];

/// A copy of `program`'s folder, its data left out, to run a session in.
fn fresh_copy(program: &str, name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    for file in ["Oxeon.toml", &format!("{program}.ox")] {
        std::fs::copy(programs().join(program).join(file), dir.join(file)).unwrap();
    }
    dir
}

/// Runs the session with `command` (in `dir`): what each step printed and
/// its exit status.
fn session(dir: &Path, command: &dyn Fn() -> Command) -> Vec<(String, i32)> {
    TODO_SESSION
        .iter()
        .map(|(args, _, _)| {
            let case = Case {
                program: "todo",
                args,
                stdin: "",
                stdout: "",
                stderr: &[],
                status: 0,
            };
            run(command(), dir, &case)
        })
        .collect()
}

fn expected_session() -> Vec<(String, i32)> {
    TODO_SESSION
        .iter()
        .map(|(_, out, status)| ((*out).to_owned(), *status))
        .collect()
}

/// The to-do list keeps its tasks in a JSON file across runs.
#[test]
fn the_todo_list_keeps_its_tasks() {
    let dir = fresh_copy("todo", "todo-oxeon");
    let got = session(&dir, &|| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_oxeon"));
        cmd.args(["run", "todo.ox", "--"]);
        cmd
    });
    assert_eq!(got, expected_session());
    assert!(
        std::fs::read_to_string(dir.join("data/todo.json"))
            .unwrap()
            .contains("\"text\": \"write \\\"report\\\"\"")
    );
}

/// Built by rustc, the to-do list does the same, and leaves the same file.
#[cfg(unix)]
#[test]
fn the_todo_list_is_rust() {
    let ox = fresh_copy("todo", "todo-ox-for-rust");
    let native = fresh_copy("todo", "todo-native");
    let exe = native.join("todo");
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_owned());
    let status = Command::new(&rustc)
        .args(["--edition", "2021", "-o"])
        .arg(&exe)
        .arg(native.join("todo.ox"))
        .status()
        .expect("rustc runs");
    assert!(status.success(), "rustc failed on `todo`");
    assert_eq!(session(&native, &|| Command::new(&exe)), expected_session());
    session(&ox, &|| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_oxeon"));
        cmd.args(["run", "todo.ox", "--"]);
        cmd
    });
    assert_eq!(
        std::fs::read_to_string(ox.join("data/todo.json")).unwrap(),
        std::fs::read_to_string(native.join("data/todo.json")).unwrap()
    );
}

/// The test runs to compare: the arguments after `--`, as `cargo test`
/// passes them to the test harness and `oxeon test` takes them.
const TEST_RUNS: &[&[&str]] = &[
    &[],
    &["--include-ignored"],
    &["--ignored"],
    &["caret"],
    &["tests::bumps", "--exact"],
];

/// `finished in 0.02s` says how long it took, which differs.
fn untimed(text: &str) -> String {
    text.lines()
        .map(|l| match l.find("; finished in ") {
            Some(at) => &l[..at],
            None => l,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The library with tests (program 9): `oxeon test` runs its tests as
/// `cargo test` runs the same source, and reports them the same, for each
/// way of choosing them.
#[test]
fn the_library_tests_as_cargo_tests_it() {
    let dir = library_copy("semver", "semver");
    tests_as_cargo_tests(&dir, TEST_RUNS, &[]);
}

/// A copy of the library `name` in `examples/programs/` (its manifests and
/// `src/lib.ox`) in a folder `folder` of its own, so that neither tool
/// writes into the source tree.
fn library_copy(name: &str, folder: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(folder);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    for file in ["Oxeon.toml", "Cargo.toml", "src/lib.ox"] {
        std::fs::copy(programs().join(name).join(file), dir.join(file)).unwrap();
    }
    dir
}

/// Runs `oxeon test` and `cargo test` in `dir` with each of `runs`'
/// arguments (and the variables `env`), and checks they print the same.
fn tests_as_cargo_tests(dir: &Path, runs: &[&[&str]], env: &[(&str, &Path)]) {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let run = |cmd: &mut Command| {
        for (k, v) in env {
            cmd.env(k, v);
        }
        let out = cmd.current_dir(dir).output().expect("it runs");
        (
            untimed(&String::from_utf8_lossy(&out.stdout)),
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    for args in runs {
        let (oxeon, oxeon_status, oxeon_err) = run(Command::new(env!("CARGO_BIN_EXE_oxeon"))
            .arg("test")
            .arg("--")
            .args(*args));
        let (rust, rust_status, rust_err) = run(Command::new(&cargo)
            .args(["test", "--lib", "--target-dir"])
            .arg(dir.join("target"))
            .arg("--")
            .arg("--test-threads=1")
            .args(*args));
        assert_eq!(rust_status, Some(0), "cargo test {args:?}: {rust_err}");
        assert_eq!(
            oxeon_status,
            Some(0),
            "oxeon test {args:?}: {oxeon}{oxeon_err}"
        );
        assert_eq!(oxeon, rust, "oxeon test and cargo test {args:?} differ");
        assert!(oxeon.contains("test result: ok."), "{oxeon}");
    }
}

/// Program 9 whole: a library with tests and a dependency from git.
/// `pick` depends on `semver` from the Oxeon repository; here, from a
/// repository made of `examples/programs/semver`, by a `file://` URL, for
/// both `oxeon` and Cargo (each with a cache of its own).
#[test]
fn the_library_with_a_git_dependency_tests_as_cargo_tests_it() {
    let git = |dir: &Path, args: &[&str]| {
        let out = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output();
        assert!(out.is_ok_and(|o| o.status.success()), "git {args:?}");
    };
    if Command::new("git").arg("--version").output().is_err() {
        eprintln!("note: git isn't installed: the git dependency isn't tested");
        return;
    }
    let repo = library_copy("semver", "pick-semver-repo");
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "semver"]);
    let text = repo.to_string_lossy().replace('\\', "/");
    let url = if text.starts_with('/') {
        format!("file://{text}")
    } else {
        format!("file:///{text}")
    };
    let dir = library_copy("pick", "pick");
    for file in ["Oxeon.toml", "Cargo.toml"] {
        let path = dir.join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("https://github.com/kcuwashere/oxeon"),
            "{file}"
        );
        std::fs::write(
            &path,
            text.replace("https://github.com/kcuwashere/oxeon", &url),
        )
        .unwrap();
    }
    let homes = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("pick-homes");
    let _ = std::fs::remove_dir_all(&homes);
    let (oxeon_home, cargo_home) = (homes.join("oxeon"), homes.join("cargo"));
    tests_as_cargo_tests(
        &dir,
        &[&[], &["picks"], &["--exact", "tests::bad_indexes"]],
        &[("OXEON_HOME", &oxeon_home), ("CARGO_HOME", &cargo_home)],
    );
    // Locked to the repository's commit.
    let lock = std::fs::read_to_string(dir.join("Oxeon.lock")).unwrap();
    assert!(
        lock.contains(&format!("name = \"semver\"\nsource = \"git+{url}\"")),
        "{lock}"
    );
}

/// What the test server answers for each path: `fetch`'s cases.
fn http_response(path: &str) -> &'static str {
    match path {
        "/ok" => "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 6\r\n\r\nhello\n",
        "/chunked" => {
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n7\r\n world\n\r\n0\r\n\r\n"
        }
        "/moved" => "HTTP/1.1 301 Moved Permanently\r\nLocation: /ok\r\nContent-Length: 0\r\n\r\n",
        "/close" => "HTTP/1.1 200 OK\r\n\r\nto the end\n",
        "/short" => "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabc",
        _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nnot here\n",
    }
}

/// An HTTP server on a port of its own, answering each request with
/// [`http_response`], for as long as the test runs: its port.
fn http_server() -> u16 {
    use std::io::Read;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut request = Vec::new();
            let mut buf = [0u8; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&buf[..n]),
                }
            }
            let text = String::from_utf8_lossy(&request);
            let path = text.split(' ').nth(1).unwrap_or("/").to_owned();
            let _ = stream.write_all(http_response(&path).as_bytes());
        }
    });
    port
}

/// A port that refuses connections: a socket bound to it but never
/// listening, kept for as long as the tests run, so that no other test's
/// server can be given the port (a port bound and let go could be).
fn closed_port() -> u16 {
    use socket2::{Domain, Socket, Type};
    static CLOSED: std::sync::OnceLock<Socket> = std::sync::OnceLock::new();
    let socket = CLOSED.get_or_init(|| {
        let socket = Socket::new(Domain::IPV4, Type::STREAM, None).unwrap();
        let addr: std::net::SocketAddr = "127.0.0.1:0".parse().unwrap();
        socket.bind(&addr.into()).unwrap();
        socket
    });
    socket.local_addr().unwrap().as_socket().unwrap().port()
}

/// `fetch`'s cases, against the server on `port`: its arguments, what it
/// prints, and its exit status.
fn fetch_cases(port: u16) -> Vec<(Vec<String>, &'static str, i32)> {
    let url = |path: &str| format!("http://127.0.0.1:{port}{path}");
    let args = |a: &[&str], path: &str| {
        let mut v: Vec<String> = a.iter().map(|s| s.to_string()).collect();
        v.push(url(path));
        v
    };
    vec![
        (args(&[], "/ok"), "HTTP/1.1 200 OK\nbody: 6 bytes\n", 0),
        (
            args(&["-H", "content-type", "-H", "x-none", "-b"], "/ok"),
            "HTTP/1.1 200 OK\ncontent-type: text/plain\nx-none: (none)\nhello\n",
            0,
        ),
        (
            args(&["-b"], "/chunked"),
            "HTTP/1.1 200 OK\nhello world\n",
            0,
        ),
        (
            args(&[], "/missing"),
            "HTTP/1.1 404 Not Found\nbody: 9 bytes\n",
            22,
        ),
        (
            args(&["-H", "location"], "/moved"),
            "HTTP/1.1 301 Moved Permanently\nlocation: /ok\nbody: 0 bytes\n",
            0,
        ),
        (args(&["-b"], "/close"), "HTTP/1.1 200 OK\nto the end\n", 0),
        (args(&[], "/short"), "", 8),
        (vec![format!("http://localhost:{}/", closed_port())], "", 7),
        (vec!["ftp://example.com/".to_owned()], "", 3),
        (vec![], "", 2),
    ]
}

/// Runs `cmd` with `args`: what it printed, and its exit status.
fn output_of(mut cmd: Command, args: &[String]) -> (String, i32) {
    let out = cmd
        .args(args)
        .current_dir(programs().join("fetch"))
        .stdin(Stdio::null())
        .output()
        .expect("the program runs");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

/// Program 4, the HTTP client, run by `oxeon run` in the sandbox its
/// `Oxeon.toml` gives it (`localhost` and `127.0.0.1`, any port).
#[test]
fn fetch_fetches() {
    for (args, stdout, status) in fetch_cases(http_server()) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_oxeon"));
        cmd.args(["run", "fetch.ox", "--"]);
        assert_eq!(
            output_of(cmd, &args),
            (stdout.to_owned(), status),
            "`fetch` {args:?}"
        );
    }
}

/// An HTTPS server on a port of its own, answering as [`http_server`]
/// does, with `tests/tls/localhost.pem` (for `localhost` and `127.0.0.1`,
/// signed by `tests/tls/ca.pem`): its port.
fn https_server() -> u16 {
    use std::io::Read;
    use std::sync::Arc;
    let tls = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tls");
    let pem = |name: &str| std::fs::read(tls.join(name)).unwrap();
    use rustls::pki_types::pem::PemObject;
    let certs = rustls::pki_types::CertificateDer::pem_slice_iter(&pem("localhost.pem"))
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let key = rustls::pki_types::PrivateKeyDer::from_pem_slice(&pem("localhost.key")).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap();
    let config = Arc::new(config);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for tcp in listener.incoming() {
            let Ok(tcp) = tcp else { continue };
            let config = config.clone();
            // A client that won't trust the certificate hangs up mid-handshake:
            // each connection on a thread of its own.
            std::thread::spawn(move || {
                let conn = rustls::ServerConnection::new(config).unwrap();
                let mut stream = rustls::StreamOwned::new(conn, tcp);
                let mut request = Vec::new();
                let mut buf = [0u8; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => request.extend_from_slice(&buf[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&request);
                let path = text.split(' ').nth(1).unwrap_or("/").to_owned();
                let _ = stream.write_all(http_response(&path).as_bytes());
                stream.conn.send_close_notify();
                let _ = stream.flush();
            });
        }
    });
    port
}

/// `fetch`'s HTTPS cases, against the server on `port`, trusting the test
/// CA (`ca`, copied into the folder `fetch` may use) where they say so.
fn https_cases(port: u16, ca: &str) -> Vec<(Vec<String>, &'static str, i32)> {
    let ca = || vec!["--cacert".to_owned(), ca.to_owned()];
    let with_ca = |mut args: Vec<String>, url: String| {
        let mut all = ca();
        all.append(&mut args);
        all.push(url);
        all
    };
    vec![
        (
            with_ca(
                vec!["-b".to_owned()],
                format!("https://localhost:{port}/ok"),
            ),
            "HTTP/1.1 200 OK\nhello\n",
            0,
        ),
        (
            with_ca(
                vec!["-H".to_owned(), "content-type".to_owned()],
                format!("https://127.0.0.1:{port}/chunked"),
            ),
            "HTTP/1.1 200 OK\ncontent-type: (none)\nbody: 12 bytes\n",
            0,
        ),
        (
            with_ca(vec![], format!("https://localhost:{port}/missing")),
            "HTTP/1.1 404 Not Found\nbody: 9 bytes\n",
            22,
        ),
        // Without the test CA, its certificate isn't trusted.
        (vec![format!("https://localhost:{port}/ok")], "", 60),
        (
            vec![
                "--cacert".to_owned(),
                "out/none.pem".to_owned(),
                format!("https://localhost:{port}/ok"),
            ],
            "",
            77,
        ),
        (
            with_ca(vec![], format!("https://localhost:{}/", closed_port())),
            "",
            7,
        ),
    ]
}

/// Program 4 over `https://`: TLS through the host (`native_tls`).
#[test]
fn fetch_fetches_over_https() {
    let fetch = programs().join("fetch");
    // A name of its own: another run of the tests may be using the folder.
    let ca = format!("out/test-ca-{}.pem", std::process::id());
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tls/ca.pem"),
        fetch.join(&ca),
    )
    .unwrap();
    let port = https_server();
    let results: Vec<_> = https_cases(port, &ca)
        .into_iter()
        .map(|(args, stdout, status)| {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_oxeon"));
            cmd.args(["run", "fetch.ox", "--"]);
            (output_of(cmd, &args), (stdout.to_owned(), status), args)
        })
        .collect();
    let _ = std::fs::remove_file(fetch.join(&ca));
    for (got, expected, args) in results {
        assert_eq!(got, expected, "`fetch` {args:?}");
    }
}

/// Built by rustc, `fetch` does the same.
#[cfg(unix)]
#[test]
fn fetch_is_rust() {
    let exe = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("fetch");
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_owned());
    let status = Command::new(&rustc)
        .args(["--edition", "2021", "-o"])
        .arg(&exe)
        .arg(programs().join("fetch/fetch.ox"))
        .status()
        .expect("rustc runs");
    assert!(status.success(), "rustc failed on `fetch`");
    let port = http_server();
    for (args, stdout, status) in fetch_cases(port) {
        assert_eq!(
            output_of(Command::new(&exe), &args),
            (stdout.to_owned(), status),
            "`fetch` {args:?} built by rustc"
        );
    }
    // Without `native_tls` (`#[cfg(not(oxeon))]`), it can't do HTTPS.
    assert_eq!(
        output_of(Command::new(&exe), &[format!("https://127.0.0.1:{port}/")]),
        (String::new(), 1),
    );
}

/// What the chat server prints for [`chat_session`] (after the line with
/// the port it listens on).
const CHAT_LOG: &str = "join 1 alice\njoin 2 bob\nmessage 1 alice: hi bob\nmessage 2 bob: hello\njoin 3 carol\nmessage 3 carol: bye all\nleave 1 alice\nleave 2 bob\nleave 3 carol\ndone: 3 clients, 3 messages\n";

/// Runs the chat server with `cmd` (port 0, three clients) and talks to it:
/// three clients join, talk and leave in turn, each step waiting until
/// everyone has heard it, so the server's log is the same each run. Checks
/// what each client hears; gives back what the server printed after its
/// first line, and its status.
fn chat_session(mut cmd: Command) -> (String, i32) {
    use std::io::{BufRead, BufReader};
    use std::net::{Shutdown, TcpStream};
    use std::time::Duration;
    let mut server = cmd
        .args(["0", "3"])
        .current_dir(programs().join("chat"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the server runs");
    let mut out = BufReader::new(server.stdout.take().unwrap());
    let mut first = String::new();
    out.read_line(&mut first).unwrap();
    let port: u16 = first
        .trim()
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse().ok())
        .unwrap_or_else(|| panic!("a port in {first:?}"));
    let mut clients: Vec<(&str, TcpStream, BufReader<TcpStream>)> = Vec::new();
    let connect = |name: &'static str,
                   clients: &mut Vec<(&str, TcpStream, BufReader<TcpStream>)>| {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        writeln!(s, "{name}").unwrap();
        let r = BufReader::new(s.try_clone().unwrap());
        clients.push((name, s, r));
    };
    let hear = |clients: &mut Vec<(&str, TcpStream, BufReader<TcpStream>)>, line: &str| {
        for (name, _, r) in clients.iter_mut() {
            let mut got = String::new();
            r.read_line(&mut got).unwrap();
            assert_eq!(got.trim_end(), line, "what {name} hears");
        }
    };
    let say =
        |clients: &mut Vec<(&str, TcpStream, BufReader<TcpStream>)>, who: usize, text: &str| {
            writeln!(clients[who].1, "{text}").unwrap();
        };
    let leave = |clients: &mut Vec<(&str, TcpStream, BufReader<TcpStream>)>| {
        let (_, s, _) = clients.remove(0);
        s.shutdown(Shutdown::Both).unwrap();
    };
    connect("alice", &mut clients);
    hear(&mut clients, "* alice joined");
    connect("bob", &mut clients);
    hear(&mut clients, "* bob joined");
    say(&mut clients, 0, "hi bob");
    hear(&mut clients, "alice: hi bob");
    say(&mut clients, 1, "hello");
    hear(&mut clients, "bob: hello");
    connect("carol", &mut clients);
    hear(&mut clients, "* carol joined");
    say(&mut clients, 2, "bye all");
    hear(&mut clients, "carol: bye all");
    leave(&mut clients);
    hear(&mut clients, "* alice left");
    leave(&mut clients);
    hear(&mut clients, "* bob left");
    leave(&mut clients);
    let mut log = String::new();
    std::io::Read::read_to_string(&mut out, &mut log).unwrap();
    let status = server.wait().unwrap().code().unwrap_or(-1);
    (log, status)
}

/// Program 5, the chat server: a thread per client, `Arc<Mutex<HashMap>>`
/// of their connections and a channel to the thread that broadcasts, run
/// by `oxeon run` in the sandbox its `Oxeon.toml` gives it.
#[test]
fn chat_chats() {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_oxeon"));
    cmd.args(["run", "chat.ox", "--"]);
    assert_eq!(chat_session(cmd), (CHAT_LOG.to_owned(), 0));
}

/// Built by rustc, the chat server does the same.
#[cfg(unix)]
#[test]
fn chat_is_rust() {
    let exe = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("chat");
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_owned());
    let status = Command::new(&rustc)
        .args(["--edition", "2021", "-o"])
        .arg(&exe)
        .arg(programs().join("chat/chat.ox"))
        .status()
        .expect("rustc runs");
    assert!(status.success(), "rustc failed on `chat`");
    assert_eq!(chat_session(Command::new(&exe)), (CHAT_LOG.to_owned(), 0));
}

/// Program 10's session: each command, then what it prints (its output and
/// errors) and its exit status. A second process sees the first's notes:
/// they're in `data/notes.db`.
const NOTES_SESSION: &[(&[&str], &str, i32)] = &[
    (&["list"], "no notes\n0 notes, 0 words\n", 0),
    (
        &["add", "groceries", "eggs, milk and flour"],
        "added note 1\n",
        0,
    ),
    (&["add", "bike", "fix the brakes"], "added note 2\n", 0),
    (
        &["add", "groceries", "again"],
        "notes: UNIQUE constraint failed: notes.title\n",
        1,
    ),
    (&["tag", "1", "home"], "tagged 1 note(s)\n", 0),
    (
        &["list"],
        "  1  groceries [home]\n  2  bike\n2 notes, 7 words\n",
        0,
    ),
    (&["show", "2"], "  2  bike\n     fix the brakes\n", 0),
    (&["show", "9"], "notes: no note 9\n", 1),
    (&["find", "MILK"], "1 found\n  1  groceries [home]\n", 0),
    (&["find", "nothing"], "0 found\n", 0),
    (&["rm", "2"], "removed note 2\n", 0),
    (&["rm", "2"], "notes: no note 2\n", 1),
    (
        &["show", "x"],
        "notes: `x` isn't a number: invalid digit found in string\n",
        1,
    ),
    (&["list"], "  1  groceries [home]\n1 notes, 4 words\n", 0),
];

/// A copy of `notes`' package, its data left out.
fn notes_copy(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let from = programs().join("notes");
    for file in ["Oxeon.toml", "Cargo.toml", "Cargo.lock", "src/main.ox"] {
        std::fs::copy(from.join(file), dir.join(file)).unwrap();
    }
    // The extension, where the copy's `Oxeon.toml` looks for it.
    let ext = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/sqlite");
    let toml = std::fs::read_to_string(dir.join("Oxeon.toml"))
        .unwrap()
        .replace(
            "\"../../../extensions/sqlite\"",
            &format!("\"{}\"", ext.to_string_lossy().replace('\\', "/")),
        );
    std::fs::write(dir.join("Oxeon.toml"), toml).unwrap();
    dir
}

/// The session run by `exe` in `dir`: what each command printed (output,
/// then errors) and its exit status.
fn notes_session(dir: &Path, exe: &Path) -> Vec<(String, i32)> {
    NOTES_SESSION
        .iter()
        .map(|(args, _, _)| {
            let out = Command::new(exe)
                .args(*args)
                .current_dir(dir)
                .output()
                .unwrap();
            (
                String::from_utf8_lossy(&out.stdout).into_owned()
                    + &String::from_utf8_lossy(&out.stderr),
                out.status.code().unwrap_or(-1),
            )
        })
        .collect()
}

/// Where `oxeon build` builds the runner with the `sqlite` extension, and
/// Cargo the Rust build: the folder `tests/extensions.rs`'s runners use, so
/// the runtime is compiled once for them.
fn notes_target() -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("ext-runners")
}

/// `notes` built by `oxeon build`, on a runner with the `sqlite` extension
/// built from this checkout, in a fresh copy named `name`: the copy and the
/// executable.
fn notes_built(name: &str) -> (PathBuf, PathBuf) {
    let dir = notes_copy(name);
    // Its extension approved first (in an `$OXEON_HOME` of its own,
    // outside the package, as `oxeon` requires).
    let home = dir.with_extension("home");
    let _ = std::fs::remove_dir_all(&home);
    for args in [&["extensions", "approve"][..], &["build"]] {
        let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
            .args(args)
            .current_dir(&dir)
            .env("OXEON_HOME", &home)
            .env(
                "OXEON_RUNNER_SOURCE",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
            )
            .env("OXEON_RUNNER_PROFILE", "dev")
            .env("OXEON_RUNNER_TARGET_DIR", notes_target())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let exe = dir
        .join("target")
        .join(format!("notes{}", std::env::consts::EXE_SUFFIX));
    (dir, exe)
}

fn notes_expected() -> Vec<(String, i32)> {
    NOTES_SESSION
        .iter()
        .map(|(_, out, status)| ((*out).to_owned(), *status))
        .collect()
}

/// Program 10: built by `oxeon build` on a runner with the `sqlite`
/// extension, the notes store keeps its notes in SQLite (`data/notes.db`,
/// the directory its sandbox grants) and prints what the session expects.
#[test]
fn notes_keeps_its_notes_in_sqlite() {
    let (dir, exe) = notes_built("notes-oxeon");
    assert_eq!(notes_session(&dir, &exe), notes_expected());
    assert!(dir.join("data").join("notes.db").exists());
}

/// Built by Cargo with `rusqlite` from the same source, `notes` does the
/// same, and each build reads the database the other left. (Unix only, as
/// the other programs' comparisons.)
#[cfg(unix)]
#[test]
fn notes_is_rust() {
    let native = notes_copy("notes-native");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let out = Command::new(&cargo)
        .args(["build", "--locked", "--quiet"])
        .current_dir(&native)
        .env("CARGO_TARGET_DIR", notes_target())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let native_exe = notes_target().join("debug").join("notes");
    let expected = notes_expected();
    assert_eq!(notes_session(&native, &native_exe), expected);

    // Each reads the database the other left.
    let (ox, ox_exe) = notes_built("notes-oxeon-reads");
    assert_eq!(notes_session(&ox, &ox_exe), expected);
    let list = |dir: &Path, exe: &Path| {
        let out = Command::new(exe)
            .arg("list")
            .current_dir(dir)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert_eq!(list(&ox, &native_exe), expected.last().unwrap().0);
    assert_eq!(list(&native, &ox_exe), expected.last().unwrap().0);
}
