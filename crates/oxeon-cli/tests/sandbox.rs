//! `oxeon run`'s sandbox: fuel, memory, seed and capabilities, from options
//! or an `oxeon.toml`.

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
        d.join("oxeon.toml"),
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
    std::fs::write(d.join("oxeon.toml"), "[sandbox]\nfule = 3\n").unwrap();
    let (ok, _, err) = run(&d, &["roll"]);
    assert!(!ok && err.contains("unknown field `fule`"), "{err}");
    std::fs::remove_dir_all(d).unwrap();
}
