//! The examples on oxeon.dev/examples/ say what works: an example marked
//! `works` must compile with no function left out, and one marked `partial`
//! must name, in its `works` text, each function that doesn't compile yet.
//! So when a feature lands, the examples that use it are updated with it.
//! (Mods are checked by running them in their games: `crates/oxeon/tests/examples.rs`.)

use std::path::Path;
use std::process::Command;

/// The functions `oxeon check` says it can't compile yet.
fn left_out(file: &Path) -> Vec<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .arg("check")
        .arg(file)
        .output()
        .expect("oxeon runs");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{}: {stderr}", file.display());
    stderr
        .lines()
        .filter_map(|l| l.strip_prefix("note: `"))
        .filter_map(|l| l.split_once("` isn't compiled"))
        .map(|(name, _)| name.to_owned())
        .collect()
}

#[test]
fn examples_say_what_works() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut examples: Vec<toml::Table> = std::fs::read_dir(root.join("website/content/examples"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .map(|p| toml::from_str(&std::fs::read_to_string(p).unwrap()).unwrap())
        .collect();
    examples.sort_by_key(|e| e["order"].as_integer().unwrap());
    let mut problems = Vec::new();
    for ex in &examples {
        let slug = ex["slug"].as_str().unwrap();
        let status = ex["status"].as_str().unwrap();
        let works = ex["works"].as_str().unwrap();
        let files: Vec<&str> = match ex.get("files") {
            Some(files) => files
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f.as_str().unwrap())
                .collect(),
            None => std::iter::once(&ex["file"])
                .chain(
                    ex.get("extra_files")
                        .and_then(|f| f.as_array())
                        .into_iter()
                        .flatten(),
                )
                .map(|f| f.as_str().unwrap())
                .collect(),
        };
        let mut missing = Vec::new();
        for file in files.iter().filter(|f| f.ends_with(".ox")) {
            let path = root.join(file);
            // Mods need their game's types: their games run them.
            if file.starts_with("crates/oxeon/examples/assets/mods/")
                || std::fs::read_to_string(&path)
                    .unwrap()
                    .contains("fn plugin(app: &mut App)")
            {
                continue;
            }
            missing.extend(left_out(&path));
        }
        match status {
            "works" if !missing.is_empty() => problems.push(format!(
                "{slug} is marked `works`, but these don't compile yet: {missing:?}"
            )),
            "partial" if missing.is_empty() => problems.push(format!(
                "{slug} compiles completely now: mark it `works` and update its `works` text"
            )),
            "partial" => {
                for name in missing {
                    if !works.contains(&format!("`{name}`")) {
                        problems.push(format!(
                            "{slug}: `{name}` doesn't compile yet; say so in its `works` text"
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
