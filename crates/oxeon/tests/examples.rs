//! Runs each example game (`examples/*.rs`) with its mod, as
//! `cargo run -p oxeon --example <name>` does, so the mods and the Rust code
//! shown with them on oxeon.dev/examples/ keep working.

use std::process::Command;

/// What the example prints.
fn run(name: &str) -> String {
    let out = Command::new(env!("CARGO"))
        .args(["run", "--quiet", "--example", name])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cargo runs");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "`{name}` failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

#[test]
fn every_example_game_runs_its_mod() {
    // Each mod loads with every function compiled, and does its job.
    for (name, after) in [
        ("commands", "frame 3: health [1.0, 3.0]"),
        ("changes", "frame 1: Score { changed: 2, added: 2 }"),
        ("messages", "Scored { total: 10 }"),
        ("poison", "frame 3: health [-1.0, 7.0]"),
        ("tiers", "frame 1: health [5.0, 40.0, 100.0]"),
        ("option", "frame 1: health [10.0, 12.0]"),
        ("ecs", "healed "),
    ] {
        let out = run(name);
        assert!(
            out.contains("notes: [] }") && out.contains(after),
            "{name}:\n{out}"
        );
    }
    // These show what goes wrong, and that the game goes on.
    let out = run("spin");
    assert!(
        out.contains("ran out of fuel") && out.contains("frame 1"),
        "{out}"
    );
    let out = run("broken");
    assert!(
        out.contains("CompileFailed") && out.contains("expected `f32`, found `bool`"),
        "{out}"
    );
}

/// Every mod on the examples page comes with the game it runs in.
#[test]
fn every_example_mod_has_its_game() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    for entry in std::fs::read_dir(dir.join("assets/mods")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "ox") {
            let stem = path.file_stem().unwrap().to_str().unwrap();
            assert!(
                dir.join(format!("{stem}.rs")).is_file(),
                "`{stem}.ox` has no game: add `examples/{stem}.rs`"
            );
        }
    }
}
