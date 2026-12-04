//! `static`s: one place in memory each, set by its initializer on first
//! use (once, whichever thread gets there first); a mod's, and a frame
//! loop's, again after the heap is reset. Each program is also Rust, and
//! prints what rustc's build prints (but the frame loop's, as Rust has none).

use std::path::PathBuf;
use std::process::Command;

fn run(name: &str, src: &str, args: &[&str]) -> (bool, String, String) {
    run_calling(name, src, args, &[])
}

/// As [`run`], with what goes after the file (the function to call).
fn run_calling(name: &str, src: &str, args: &[&str], after: &[&str]) -> (bool, String, String) {
    let dir = std::env::temp_dir().join(format!("oxeon-statics-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file: PathBuf = dir.join(format!("{name}.ox"));
    std::fs::write(&file, src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .arg("run")
        .args(args)
        .arg(&file)
        .args(after)
        .output()
        .expect("oxeon runs");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Atomics, a `Mutex<Vec<String>>`, an `RwLock<Option<HashMap<..>>>`, a
/// `&str`, an array and a struct, used from functions and a closure.
#[test]
fn statics_of_every_kind() {
    let (ok, out, err) = run(
        "kinds",
        r#"use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicI32, Ordering};
use std::sync::{Mutex, RwLock};

static COUNT: AtomicU64 = AtomicU64::new(10);
static LEVEL: AtomicI32 = AtomicI32::new(-1);
static NAMES: Mutex<Vec<String>> = Mutex::new(Vec::new());
static TABLE: RwLock<Option<HashMap<u32, &'static str>>> = RwLock::new(None);
static GREETING: &str = "hello";
static PRIMES: [u32; 5] = [2, 3, 5, 7, 11];

#[derive(Debug)]
struct Config { name: &'static str, limit: u32 }
static CONFIG: Config = Config { name: "default", limit: 3 };

fn bump() -> u64 {
    COUNT.fetch_add(5, Ordering::Relaxed) + 5
}

fn remember(name: &str) {
    let mut names = NAMES.lock().unwrap();
    if names.len() < CONFIG.limit as usize {
        names.push(name.to_uppercase());
    }
}

fn main() {
    println!("{} {}", bump(), bump());
    LEVEL.store(4, Ordering::SeqCst);
    for n in ["ann", "bo", "cy", "di"] {
        remember(n);
    }
    *TABLE.write().unwrap() = Some([(1, "one"), (2, "two")].into_iter().collect());
    let table = TABLE.read().unwrap();
    let mut keys: Vec<_> = table.as_ref().unwrap().keys().copied().collect();
    keys.sort();
    println!("{:?} {:?} {}", NAMES.lock().unwrap(), keys, LEVEL.load(Ordering::SeqCst));
    println!("{} {} {:?} {}", GREETING, PRIMES.iter().sum::<u32>(), CONFIG, PRIMES[2]);
    let add = |k: u64| COUNT.fetch_add(k, Ordering::SeqCst);
    add(100);
    println!("{} {}", COUNT.load(Ordering::SeqCst), GREETING.len() + CONFIG.name.len());
}
"#,
        &[],
    );
    assert!(ok, "{err}");
    assert_eq!(
        out,
        r#"15 20
["ANN", "BO", "CY"] [1, 2] 4
hello 28 Config { name: "default", limit: 3 } 5
120 12
"#
    );
}

/// Threads share them: one sets each (here a `Mutex` eight threads use
/// first at once), the others wait for it.
#[test]
fn threads_share_statics() {
    for src in [
        r#"use std::sync::atomic::{AtomicUsize, AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;

static NEXT: AtomicUsize = AtomicUsize::new(1);
static READY: AtomicBool = AtomicBool::new(false);
static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
static LIMIT: u32 = 3;

fn next_id() -> usize {
    NEXT.fetch_add(1, Ordering::SeqCst)
}

fn note(s: &str) {
    LOG.lock().unwrap().push(s.to_string());
}

fn main() {
    let a = next_id();
    let b = next_id();
    note("start");
    let handles: Vec<_> = (0..LIMIT)
        .map(|i| thread::spawn(move || {
            let id = next_id();
            note(&format!("t{}", i));
            id
        }))
        .collect();
    let mut ids: Vec<usize> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    ids.sort();
    READY.store(true, Ordering::SeqCst);
    let mut log = LOG.lock().unwrap().clone();
    log.sort();
    println!("{} {} {:?} {} {:?}", a, b, ids, READY.load(Ordering::SeqCst), log);
    println!("{}", NEXT.load(Ordering::SeqCst));
}
"#,
        r#"use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;

static NEXT: AtomicUsize = AtomicUsize::new(1);
static FIRST_USED_BY_THREADS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static ROUNDS: usize = 200;

fn main() {
    let handles: Vec<_> = (0..8)
        .map(|t| {
            thread::spawn(move || {
                for _ in 0..ROUNDS {
                    let id = NEXT.fetch_add(1, Ordering::SeqCst);
                    FIRST_USED_BY_THREADS.lock().unwrap().push(id + t * 0);
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let mut ids = FIRST_USED_BY_THREADS.lock().unwrap().clone();
    ids.sort();
    ids.dedup();
    println!("{} {} {:?}", NEXT.load(Ordering::SeqCst), ids.len(), &ids[..3]);
}
"#,
    ] {
        let (ok, out, err) = run("threads", src, &["--threads", "8", "--fuel", "unlimited"]);
        assert!(ok, "{err}");
        let expected = if src.contains("FIRST_USED_BY_THREADS") {
            r#"1601 1600 [1, 2, 3]
"#
        } else {
            r#"1 2 [3, 4, 5] true ["start", "t0", "t1", "t2"]
6
"#
        };
        assert_eq!(out, expected);
    }
}

/// Under a frame loop, the heap is fresh each frame, and so are the
/// `static`s (what they held was on it).
#[test]
fn a_frame_loop_sets_its_statics_each_frame() {
    let (ok, out, err) = run_calling(
        "frames",
        r#"use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
static CALLS: AtomicU32 = AtomicU32::new(0);

pub fn tick(frame: u32) {
    let calls = CALLS.fetch_add(1, Ordering::SeqCst) + 1;
    let mut seen = SEEN.lock().unwrap();
    seen.push(format!("frame {}", frame));
    let filler: Vec<String> = (0..50).map(|i| format!("{}-{}", frame, i)).collect();
    println!("{} {:?} {}", calls, seen, filler.len());
}

fn main() {}
"#,
        &["--frames", "3"],
        &["tick"],
    );
    assert!(ok, "{err}");
    assert_eq!(
        out,
        "1 [\"frame 0\"] 50\n1 [\"frame 1\"] 50\n1 [\"frame 2\"] 50\n"
    );
}

/// Moving out of one, assigning to one or borrowing one `&mut` are errors,
/// as in Rust.
#[test]
fn statics_are_not_moved_or_changed() {
    for (body, error) in [
        ("let v = NAMES;", "cannot move out of `NAMES`"),
        ("LIMIT = 4;", "cannot assign to `LIMIT`"),
        (
            "let r = &mut LIMIT; *r = 1;",
            "cannot borrow as mutable `LIMIT`",
        ),
    ] {
        let src = format!(
            "use std::sync::Mutex;\nstatic NAMES: Mutex<Vec<String>> = Mutex::new(Vec::new());\nstatic LIMIT: u32 = 3;\nfn main() {{ {body} }}\n"
        );
        let (ok, _, err) = run("errors", &src, &[]);
        assert!(!ok && err.contains(error), "{body}: {err}");
    }
}
