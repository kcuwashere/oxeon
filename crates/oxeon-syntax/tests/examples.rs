//! Every `.ox` file under `examples/` must lex and parse without errors.

use std::path::{Path, PathBuf};

fn ox_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("examples directory exists") {
        let path = entry.unwrap().path();
        if path.is_dir() {
            ox_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "ox") {
            out.push(path);
        }
    }
}

#[test]
fn all_examples_parse() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    if !root.exists() {
        return; // not available when built from the published crate
    }
    let mut files = Vec::new();
    ox_files(&root, &mut files);
    files.sort();
    assert!(
        files.len() >= 15,
        "expected the syntax examples, found {}",
        files.len()
    );

    let mut failures = Vec::new();
    for file in &files {
        let source = std::fs::read_to_string(file).unwrap();
        let parsed = oxeon_syntax::parse(&source);
        assert!(
            !parsed.file.items.is_empty(),
            "{} parsed to nothing",
            file.display()
        );
        let diagnostics = parsed.diagnostics;
        for d in diagnostics {
            failures.push(d.render_plain(&file.display().to_string(), &source));
        }
    }
    assert!(
        failures.is_empty(),
        "parse errors:\n{}",
        failures.join("\n")
    );
}
