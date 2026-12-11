//! Runs each example game (`examples/*.rs`) with its mod, as
//! `cargo run -p oxeon --example <name>` does, so the mods and the Rust code
//! shown with them on oxeon.dev/examples/ keep working.

use std::process::Command;

/// What the example prints.
fn run(name: &str) -> String {
    run_with(name, &[])
}

/// What the example prints, run with `args`.
fn run_with(name: &str, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO"))
        .args(["run", "--quiet", "--example", name, "--"])
        .args(args)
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
        ("badges", "frame 3: pictures [\"silver.pic\"]"),
        (
            "terrain",
            "frame 1: readings [(0, 0, 3), (2, 1, 2), (9, 0, 0)]",
        ),
        ("ecs", "healed "),
        (
            "panel",
            "frame 6: [\"3\", \"Presses\", \"button 80 button 90 button 120 other \"], buttons [(\"Add\", 100.0), (\"Wide\", 130.0)], panel [\"Presses Px(20.0)\", \"3\", \"button 80 button 90 button 120 other \", \"Add\", \"Wide\"]",
        ),
        (
            "sprites",
            "frame 6: 1 camera, [\"Arrows move, Space fires\"], sprites [(20.0, -132.0), (30.0, -200.0), (30.0, -168.0)]",
        ),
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

/// Every mod is Rust too: each game compiles its mod with rustc as one of its
/// modules (`#[path = ".."] mod ..;`), and `--native` runs that in place of
/// the `.ox` file. The two print the same.
#[test]
fn every_example_mod_runs_as_rust() {
    for name in [
        "commands", "changes", "poison", "tiers", "option", "terrain", "badges", "sprites", "panel",
    ] {
        let modded: String = run(name)
            .lines()
            .filter(|l| !l.starts_with("Loaded "))
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(run_with(name, &["--native"]), modded, "{name}");
    }
    // A mod starts a few frames after the game, so what depends on time
    // differs: the game's `Hit`s pile up before the mod reads them, and the
    // ECS example moves by elapsed time. What they do is the same.
    let out = run_with("messages", &["--native"]);
    assert!(out.contains("Scored { total: 10 }"), "{out}");
    let out = run_with("ecs", &["--native"]);
    assert!(out.contains("frame 3: (0.0, 0.0) (2.0, "), "{out}");
    // The docs' mods: the game's units and the score match; the spawner's
    // minions are random.
    let out = run_with("docs_game", &["--native"]);
    assert!(
        out.contains("unit: 34.5 / 100.0")
            && out.contains("unit: 30.0 / 40.0")
            && out.contains("score: 20"),
        "{out}"
    );
}

/// Every mod on the examples page is a module of its game, compiled by rustc
/// with it (`regen` runs for seconds, so it's built here but not run).
#[test]
fn every_example_mod_is_a_module_of_its_game() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    for entry in std::fs::read_dir(dir.join("assets/mods")).unwrap() {
        let path = entry.unwrap().path();
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        // `spin` never returns, and `broken` doesn't compile: they show
        // what the game does when a mod goes wrong.
        if path.extension().is_none_or(|e| e != "ox") || ["spin", "broken"].contains(&stem) {
            continue;
        }
        let game = std::fs::read_to_string(dir.join(format!("{stem}.rs"))).unwrap();
        assert!(
            game.contains(&format!("#[path = \"assets/mods/{stem}.ox\"]")),
            "`{stem}.rs` doesn't compile `{stem}.ox` as a module"
        );
    }
}
