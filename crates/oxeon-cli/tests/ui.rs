//! What a user sees: each file in `tests/ui/` is checked with `oxeon
//! check`, and what it prints on standard error is compared, exactly, with
//! the `.stderr` file beside it, as rustc's UI tests are. `tests/ui/package`
//! is a package, checked as one (Cargo's summary).
//!
//! After an intended change, `OXEON_BLESS=1 cargo test -p oxeon-cli --test
//! ui` rewrites the `.stderr` files; review the difference before committing.

use std::path::{Path, PathBuf};
use std::process::Command;

fn ui_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ui")
}

/// `oxeon check` (of `file`, or of the package in `dir`): its standard
/// error, with line endings and the paths after `-->` as on Unix.
fn check(dir: &Path, file: Option<&str>) -> String {
    let mut command = Command::new(env!("CARGO_BIN_EXE_oxeon"));
    command.arg("check").current_dir(dir).env("NO_COLOR", "1");
    if let Some(file) = file {
        command.arg(file);
    }
    let out = command.output().expect("oxeon runs");
    String::from_utf8_lossy(&out.stderr)
        .replace("\r\n", "\n")
        .lines()
        .map(|l| match l.trim_start().starts_with("-->") {
            true => l.replace('\\', "/") + "\n",
            false => format!("{l}\n"),
        })
        .collect()
}

/// Compares `actual` with `expected`'s contents, or writes them there when
/// blessing. The differences, if any.
fn compare(expected: &Path, actual: &str, failures: &mut Vec<String>) {
    if std::env::var_os("OXEON_BLESS").is_some() {
        std::fs::write(expected, actual).unwrap();
        return;
    }
    let want = std::fs::read_to_string(expected)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    if want != actual {
        failures.push(format!(
            "{}:\n--- expected\n{want}\n--- actual\n{actual}",
            expected.display()
        ));
    }
}

#[test]
fn diagnostics_are_shown_as_expected() {
    let dir = ui_dir();
    let mut files: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".ox"))
        .collect();
    files.sort();
    assert!(!files.is_empty());
    let mut failures = Vec::new();
    for file in &files {
        let actual = check(&dir, Some(file));
        compare(
            &dir.join(file.replace(".ox", ".stderr")),
            &actual,
            &mut failures,
        );
    }
    let package = dir.join("package");
    let actual = check(&package, None);
    compare(&package.join("check.stderr"), &actual, &mut failures);
    assert!(
        failures.is_empty(),
        "{}\n(OXEON_BLESS=1 rewrites them)",
        failures.join("\n")
    );
}
