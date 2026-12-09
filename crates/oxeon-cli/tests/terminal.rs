//! The terminal (`crossterm::terminal`, the `terminal` grant): a program
//! that runs in one gets its keys as they're pressed, and the terminal is
//! as it was when the program ends, however it ends. The tests run `oxeon`
//! in a pseudo-terminal made by util-linux's `script` (Linux only).

#![cfg(target_os = "linux")]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn oxeon() -> &'static str {
    env!("CARGO_BIN_EXE_oxeon")
}

/// `script` runs a command in a terminal of its own; without it (a
/// minimal system), the tests say so and pass.
fn have_script() -> bool {
    Command::new("script")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Runs `command` in a terminal, typing `keys` once it has shown `ready`
/// (as a person would, once the program is reading): what the terminal
/// showed, with `\r` taken out.
fn in_terminal(dir: &Path, command: &str, ready: &str, keys: &[u8]) -> String {
    let mut child = Command::new("script")
        .args(["-qec", command, "/dev/null"])
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("script runs");
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    let shown = Arc::new(Mutex::new(Vec::new()));
    let reader = {
        let shown = shown.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n @ 1..) = output.read(&mut buf) {
                shown.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        })
    };
    let start = Instant::now();
    while !String::from_utf8_lossy(&shown.lock().unwrap()).contains(ready) {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "never showed {ready:?}: {}",
            String::from_utf8_lossy(&shown.lock().unwrap())
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    for key in keys {
        input.write_all(&[*key]).unwrap();
        input.flush().unwrap();
        std::thread::sleep(Duration::from_millis(30));
    }
    child.wait().unwrap();
    reader.join().unwrap();
    let shown = shown.lock().unwrap();
    String::from_utf8_lossy(&shown).replace('\r', "")
}

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("terminal-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// In raw mode a key arrives as it's pressed, unechoed (Ctrl-C too, as a
/// byte); after the program, and after one that panics or exits in raw
/// mode, the terminal is back in its usual (canonical) mode.
#[test]
fn raw_mode_and_back() {
    if !have_script() {
        eprintln!("no `script`: skipped");
        return;
    }
    let dir = scratch("raw");
    std::fs::write(
        dir.join("keys.ox"),
        "use std::io::{IsTerminal, Read};\n\
         fn main() {\n\
         \x20   println!(\"terminal {}\", std::io::stdin().is_terminal());\n\
         \x20   crossterm::terminal::enable_raw_mode().unwrap();\n\
         \x20   println!(\"raw {}\", crossterm::terminal::is_raw_mode_enabled().unwrap());\n\
         \x20   let mut keys = [0u8; 3];\n\
         \x20   std::io::stdin().read_exact(&mut keys).unwrap();\n\
         \x20   if keys[2] == b'p' {\n\
         \x20       panic!(\"stop\");\n\
         \x20   }\n\
         \x20   if keys[2] == b'e' {\n\
         \x20       std::process::exit(4);\n\
         \x20   }\n\
         \x20   crossterm::terminal::disable_raw_mode().unwrap();\n\
         \x20   println!(\"keys {:?}\", keys);\n\
         }\n",
    )
    .unwrap();
    let run = format!(
        "{} run --allow log,stdin,terminal keys.ox; echo status $?; stty -a | grep -oE '(^| )-?icanon'",
        oxeon()
    );
    let out = in_terminal(&dir, &run, "raw true", b"a\x03b");
    assert!(
        out.contains("terminal true\nraw true\nkeys [97, 3, 98]\nstatus 0\n icanon"),
        "{out}"
    );
    // The keys weren't echoed.
    assert!(!out.contains("a^C") && !out.contains("ab"), "{out}");
    for (keys, status) in [(b"xyp", 101), (b"xye", 4)] {
        let out = in_terminal(&dir, &run, "raw true", keys);
        assert!(
            out.contains(&format!("status {status}\n icanon")),
            "{keys:?}: {out}"
        );
    }
}

/// The game plays live in a terminal: it draws the board, turns on a key,
/// and `q` ends it.
#[test]
fn the_game_plays_live() {
    if !have_script() {
        eprintln!("no `script`: skipped");
        return;
    }
    let game = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/programs/snake");
    let run = format!(
        "{} run snake.ox; stty -a | grep -oE '(^| )-?icanon'",
        oxeon()
    );
    let out = in_terminal(&game, &run, "score 0", b"sq");
    assert!(out.contains("score 0\n+--------------------+\n|"), "{out}");
    assert!(out.contains("bye: score 0\n icanon"), "{out}");
}

/// Without the grant, a program that uses the terminal is refused before
/// it runs; with it but with its input from a pipe, raw mode is an error.
#[test]
fn refused_or_not_a_terminal() {
    let dir = scratch("refused");
    std::fs::write(
        dir.join("raw.ox"),
        "fn main() {\n    println!(\"{:?}\", crossterm::terminal::enable_raw_mode().map_err(|e| e.to_string()));\n}\n",
    )
    .unwrap();
    let out = Command::new(oxeon())
        .args(["run", "--allow", "log,stdin", "raw.ox"])
        .current_dir(&dir)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success()
            && err.contains("`terminal`, which it needs for `crossterm::terminal`"),
        "{err}"
    );
    let out = Command::new(oxeon())
        .args(["run", "--allow", "log,stdin,terminal", "raw.ox"])
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "Err(\"Inappropriate ioctl for device (os error 25)\")\n"
    );
}

/// A thread waiting for input holds no other up: `main` reads the clock,
/// waits and prints meanwhile, and the program ends when `main` returns,
/// with the input still open (as a game's key-reading thread is).
#[test]
fn a_thread_waiting_for_input_holds_none_up() {
    let dir = scratch("waiting");
    std::fs::write(
        dir.join("wait.ox"),
        "use std::io::Read;\n\
         use std::sync::mpsc;\n\
         use std::time::{Duration, Instant};\n\
         fn main() {\n\
         \x20   let (tx, rx) = mpsc::channel::<u8>();\n\
         \x20   std::thread::spawn(move || {\n\
         \x20       let mut b = [0u8; 1];\n\
         \x20       while let Ok(1) = std::io::stdin().read(&mut b) {\n\
         \x20           tx.send(b[0]).unwrap();\n\
         \x20       }\n\
         \x20   });\n\
         \x20   let start = Instant::now();\n\
         \x20   for _ in 0..3 {\n\
         \x20       println!(\"{:?}\", rx.recv_timeout(Duration::from_millis(100)));\n\
         \x20   }\n\
         \x20   println!(\"{}\", start.elapsed() < Duration::from_secs(2));\n\
         }\n",
    )
    .unwrap();
    let mut child = Command::new(oxeon())
        .args([
            "run",
            "--allow",
            "log,stdin,clock",
            "--threads",
            "1",
            "wait.ox",
        ])
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // Kept open: the reading thread waits for as long as the run lasts.
    let _input = child.stdin.take().unwrap();
    let mut out = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    assert_eq!(out, "Err(Timeout)\nErr(Timeout)\nErr(Timeout)\ntrue\n");
    assert!(child.wait().unwrap().success());
}
