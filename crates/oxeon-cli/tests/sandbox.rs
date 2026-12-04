//! `oxeon run`'s sandbox: fuel, memory, seed and capabilities, from options
//! or an `Oxeon.toml`.

use std::path::{Path, PathBuf};
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("oxeon-sandbox-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("dice.ox"),
        "pub fn roll() -> u32 { let d: u32 = rand::random_range(1..=1000); info!(\"rolled {d}\"); d }\n\
         pub fn spin() -> u32 { let mut i = 0; loop { i += 1; } }\n",
    )
    .unwrap();
    dir
}

fn run(dir: &Path, args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .arg("run")
        .arg(dir.join("dice.ox"))
        .args(args)
        .output()
        .expect("oxeon runs");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn options_set_the_sandbox() {
    let d = dir("options");
    // A seed repeats a run.
    let a = run(&d, &["roll", "--seed", "7"]);
    let b = run(&d, &["roll", "--seed", "7"]);
    assert!(a.0, "{}", a.2);
    assert_eq!(a.1, b.1);
    // A denied capability refuses the mod, naming it.
    let (ok, _, err) = run(&d, &["roll", "--deny", "random"]);
    assert!(!ok);
    assert!(
        err.contains("`random`, which it needs for `rand::random`"),
        "{err}"
    );
    let (ok, _, err) = run(&d, &["roll", "--allow", "random"]);
    assert!(!ok && err.contains("`log`"), "{err}");
    assert!(run(&d, &["roll", "--allow", "random,log"]).0);
    // Fuel stops a loop.
    let (ok, _, err) = run(&d, &["spin", "--fuel", "1000"]);
    assert!(!ok && err.contains("ran out of fuel"), "{err}");
    // --stats shows the settings and the fuel used.
    let (_, _, err) = run(&d, &["roll", "--stats", "--max-memory", "2MiB"]);
    assert!(
        err.contains("memory: up to 2048 KiB") && err.contains("fuel used: "),
        "{err}"
    );
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn oxeon_toml_sets_the_sandbox() {
    let d = dir("toml");
    std::fs::write(
        d.join("Oxeon.toml"),
        "[sandbox]\nseed = 3\ndeny = [\"log\"]\n",
    )
    .unwrap();
    let (ok, _, err) = run(&d, &["roll"]);
    assert!(!ok && err.contains("`log`"), "{err}");
    // Options override the file.
    let (ok, _, err) = run(&d, &["roll", "--allow", "log,random", "--stats"]);
    assert!(ok, "{err}");
    assert!(
        err.contains("sandbox settings from") && err.contains("seed: 3"),
        "{err}"
    );
    std::fs::write(d.join("Oxeon.toml"), "[sandbox]\nfule = 3\n").unwrap();
    let (ok, _, err) = run(&d, &["roll"]);
    assert!(!ok && err.contains("unknown field `fule`"), "{err}");
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn frames_call_the_function_again_and_again() {
    let d = dir("frames");
    std::fs::write(
        d.join("dice.ox"),
        "pub fn frame(n: u32) { let v: Vec<u32> = (0..1000).collect(); println!(\"{} {}\", n, v.len()); }\n\
         pub fn step(by: u32, n: u32) -> u32 { by * n }\n\
         pub fn late() { println!(\"before\"); let mut i = 0; loop { i += 1; } }\n",
    )
    .unwrap();
    // The frame number, and each frame's heap starts afresh: 2000 frames
    // of a 4 KB `Vec` fit in 2 MiB, 1 MiB of it the stack.
    let (ok, out, err) = run(&d, &["frame", "--frames", "2000", "--max-memory", "2MiB"]);
    assert!(ok, "{err}");
    assert!(out.starts_with("0 1000\n1 1000\n") && out.ends_with("1999 1000\n"));
    // ARGS, then the frame number.
    let (ok, _, err) = run(
        &d,
        &[
            "step", "--frames", "2", "--fps", "100", "--stats", "--", "3",
        ],
    );
    assert!(
        ok && err.contains("frames: 2; most fuel in one frame: "),
        "{err}"
    );
    // What a call prints shows even when it then fails.
    let (ok, out, err) = run(&d, &["late", "--fuel", "10000"]);
    assert!(
        !ok && out == "before\n" && err.contains("ran out of fuel"),
        "{out}{err}"
    );
    let (ok, _, err) = run(&d, &["late", "--frames", "3", "--fuel", "10000"]);
    assert!(!ok && err.contains("frame 0: ran out of fuel"), "{err}");
    std::fs::remove_dir_all(d).unwrap();
}

/// A program that frees memory out of order: a boxed `String` each turn,
/// 3,000 times (88 MiB all told).
const LONG_RUN: &str = "fn main() {\n    let mut total = 0u64;\n    for i in 0..3000u64 {\n        let b = Box::new(String::with_capacity(30000));\n        total += i + b.capacity() as u64;\n    }\n    println!(\"{total}\");\n}\n";

/// `--fuel unlimited` (or `fuel = "unlimited"`): the program runs until it's
/// done, and its memory is reused when freed, in whatever order (the
/// free-list allocator). With a number, memory is the per-call arena's,
/// which can't take that back.
#[test]
fn unlimited_fuel_runs_long_programs() {
    let d = std::env::temp_dir().join(format!("oxeon-sandbox-long-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("long.ox"), LONG_RUN).unwrap();
    let run_long = |dir: &Path, args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
            .arg("run")
            .arg(dir.join("long.ox"))
            .args(args)
            .output()
            .expect("oxeon runs");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (ok, out, err) = run_long(&d, &["--fuel", "unlimited", "--stats"]);
    assert!(ok, "{err}");
    assert_eq!(out, "94498500\n");
    assert!(
        err.contains("fuel: unlimited;") && err.contains("of unlimited"),
        "{err}"
    );
    let (ok, _, err) = run_long(&d, &["--fuel", "4000000000"]);
    assert!(!ok && err.contains("memory allocation"), "{err}");
    let (ok, _, err) = run_long(&d, &["--fuel", "0"]);
    assert!(!ok && err.contains("`fuel = 0`"), "{err}");
    // From the manifest.
    std::fs::write(d.join("Oxeon.toml"), "[sandbox]\nfuel = \"unlimited\"\n").unwrap();
    let (ok, out, err) = run_long(&d, &[]);
    assert!(ok, "{err}");
    assert_eq!(out, "94498500\n");
    std::fs::remove_dir_all(d).unwrap();
}

/// Holds 64 MiB in `main` while a thread takes 64 MiB: more than the 64 MiB
/// a module may grow to unless its sandbox says more.
const BIG: &str = "use std::thread;
fn take() -> Vec<u8> {
    let mut v: Vec<u8> = Vec::with_capacity(64 << 20);
    v.push(7);
    v
}
fn main() {
    let mine = take();
    let theirs = thread::spawn(|| take().capacity() >> 20).join().unwrap();
    println!(\"{} {}\", mine.capacity() >> 20, theirs);
}
";

#[test]
fn memory_grows_to_max_memory() {
    let d = std::env::temp_dir().join(format!("oxeon-sandbox-big-{}", std::process::id()));
    let pkg = d.join("pkg");
    std::fs::create_dir_all(pkg.join("src")).unwrap();
    std::fs::write(d.join("big.ox"), BIG).unwrap();
    let oxeon = |dir: &Path, args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
            .current_dir(dir)
            .args(args)
            .output()
            .expect("oxeon runs");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    // A file, with options.
    let (ok, out, err) = oxeon(
        &d,
        &["run", "big.ox", "--threads", "1", "--max-memory", "256MiB"],
    );
    assert!(ok, "{err}");
    assert_eq!(out, "64 64\n");
    // Within the limit still: 64 MiB by default, or what it says.
    let (ok, _, err) = oxeon(&d, &["run", "big.ox", "--threads", "1"]);
    assert!(!ok && err.contains("memory allocation"), "{err}");
    let (ok, _, err) = oxeon(
        &d,
        &["run", "big.ox", "--threads", "1", "--max-memory", "128MiB"],
    );
    assert!(!ok && err.contains("memory allocation"), "{err}");
    // From the manifest next to it.
    std::fs::write(
        d.join("Oxeon.toml"),
        "[sandbox]\nmax_memory = \"256MiB\"\nthreads = 1\n",
    )
    .unwrap();
    let (ok, out, err) = oxeon(&d, &["run", "big.ox"]);
    assert!(ok, "{err}");
    assert_eq!(out, "64 64\n");
    // A package, run and built.
    std::fs::write(
        pkg.join("Oxeon.toml"),
        "[package]\nname = \"big\"\n\n[sandbox]\nmax_memory = \"256MiB\"\nthreads = 1\n",
    )
    .unwrap();
    std::fs::write(pkg.join("src/main.ox"), BIG).unwrap();
    let (ok, out, err) = oxeon(&pkg, &["run"]);
    assert!(ok, "{err}");
    assert_eq!(out, "64 64\n");
    let (ok, _, err) = oxeon(&pkg, &["build"]);
    assert!(ok, "{err}");
    let exe = pkg.join(format!("target/big{}", std::env::consts::EXE_SUFFIX));
    let out = Command::new(&exe).output().expect("the executable runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "64 64\n");
    std::fs::remove_dir_all(d).unwrap();
}

/// The free-list allocator (unlimited fuel, or threads) rounds a large
/// block up by at most a quarter, not to the next power of two: 130 MiB
/// takes 160 MiB, so this runs in 200 MiB (it took 300).
#[test]
fn large_blocks_take_little_more_than_they_ask() {
    let d = std::env::temp_dir().join(format!("oxeon-sandbox-classes-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("big.ox"),
        r#"fn main() {
    let mut v: Vec<u8> = Vec::with_capacity(130 << 20);
    v.resize(130 << 20, 7);
    let mut w: Vec<[u8; 12]> = Vec::with_capacity(1_000_000);
    w.push([1; 12]);
    let mut small: Vec<String> = Vec::new();
    for i in 0..20_000 {
        small.push(format!("item {}", i));
    }
    small.retain(|s| s.len() % 2 == 0);
    let mut grown: Vec<u32> = Vec::new();
    for i in 0..1_000_000 {
        grown.push(i);
    }
    println!("{} {} {} {}", v[v.len() - 1], w.len(), small.len(), grown[999_999]);
}
"#,
    )
    .unwrap();
    std::fs::write(
        d.join("bigt.ox"),
        r#"use std::thread;
fn main() {
    let h = thread::spawn(|| {
        let mut v: Vec<u8> = Vec::with_capacity(130 << 20);
        v.resize(130 << 20, 3);
        v[1000] as u32 + v.len() as u32 / 1024
    });
    let mut parts: Vec<Vec<u16>> = Vec::new();
    for i in 0..300 {
        parts.push(vec![i as u16; 5000 + i * 7]);
    }
    let total: usize = parts.iter().map(|p| p.len()).sum();
    println!("{} {}", h.join().unwrap(), total);
}
"#,
    )
    .unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
            .current_dir(&d)
            .args(args)
            .output()
            .expect("oxeon runs");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let limits = ["--fuel", "unlimited", "--max-memory", "200MiB"];
    assert_eq!(
        run(&[&["run", "big.ox"][..], &limits].concat()),
        "7 1 10910 999999\n"
    );
    assert_eq!(
        run(&[&["run", "bigt.ox", "--threads", "2"][..], &limits].concat()),
        "133123 1813950\n"
    );
    std::fs::remove_dir_all(&d).ok();
}
