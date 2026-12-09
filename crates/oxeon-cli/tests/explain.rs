//! The error codes' explanations (`crates/oxeon-diagnostics/errors/`, which
//! `oxeon explain` prints and the website's error index shows): every code
//! the compiler gives has one, each `oxeon,fail` example gives its code
//! with `oxeon check`, and each `oxeon,program` example (the fix) checks
//! without errors, each as a package's program.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Every rustc-style code (`"E0308"`) in the compiler's sources.
fn codes_given() -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root().join("crates"))
        .unwrap()
        .flatten()
        .map(|e| e.path().join("src"))
        // (The language server only matches codes the compiler gives.)
        .filter(|p| p.is_dir() && !p.starts_with(root().join("crates/oxeon-lsp")))
        .collect();
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                let bytes = text.as_bytes();
                for (i, _) in text.match_indices("\"E") {
                    let code = &bytes[i + 1..(i + 7).min(bytes.len())];
                    if code.len() == 6
                        && code[1..5].iter().all(u8::is_ascii_digit)
                        && code[5] == b'"'
                    {
                        out.insert(String::from_utf8(code[..5].to_vec()).unwrap());
                    }
                }
            }
        }
    }
    out
}

/// The code blocks of an explanation: their kind and their code.
fn blocks(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if let Some(kind) = line.strip_prefix("```") {
            let code: Vec<&str> = lines
                .by_ref()
                .take_while(|l| !l.starts_with("```"))
                .collect();
            out.push((kind.to_owned(), code.join("\n") + "\n"));
        }
    }
    out
}

#[test]
fn every_code_is_explained_and_its_examples_say_so() {
    let given = codes_given();
    let explained: BTreeSet<String> = oxeon_diagnostics::EXPLANATIONS
        .iter()
        .map(|(c, _)| c.to_string())
        .collect();
    assert_eq!(
        given.difference(&explained).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "codes the compiler gives without an explanation"
    );
    assert_eq!(
        explained.difference(&given).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "explanations of codes the compiler doesn't give"
    );
    let dir = std::env::temp_dir().join(format!("oxeon-explain-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Each code's problems, the codes checked several at once (each check
    // is an `oxeon` process).
    let check = |code: &str, text: &str| {
        let mut problems = Vec::new();
        let examples = blocks(text);
        let kinds: Vec<&str> = examples.iter().map(|(k, _)| k.as_str()).collect();
        if !matches!(
            kinds.as_slice(),
            ["oxeon,fail", "oxeon,program"] | ["oxeon,ignore", "oxeon,ignore"]
        ) {
            problems.push(format!("{code}: its examples are {kinds:?}"));
            return problems;
        }
        for (i, (kind, source)) in examples.iter().enumerate() {
            if kind == "oxeon,ignore" {
                continue;
            }
            // As a package's program, where an unknown name is an error (a
            // lone file may name what a game provides).
            let pkg = dir.join(format!("{code}_{i}"));
            std::fs::create_dir_all(pkg.join("src")).unwrap();
            std::fs::write(pkg.join("Oxeon.toml"), "[package]\nname = \"example\"\n").unwrap();
            std::fs::write(pkg.join("src/main.ox"), source).unwrap();
            let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
                .arg("check")
                .current_dir(&pkg)
                .env("NO_COLOR", "1")
                .output()
                .unwrap();
            let err = String::from_utf8_lossy(&out.stderr);
            if kind == "oxeon,fail" && !err.contains(&format!("error[{code}]")) {
                problems.push(format!("{code}: the example doesn't give it:\n{err}"));
            }
            if kind == "oxeon,program" && (!out.status.success() || err.contains("error")) {
                problems.push(format!("{code}: the fixed example doesn't check:\n{err}"));
            }
        }
        problems
    };
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let mut found: Vec<(usize, Vec<String>)> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                s.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((code, text)) = oxeon_diagnostics::EXPLANATIONS.get(i) else {
                            return out;
                        };
                        out.push((i, check(code, text)));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap())
            .collect()
    });
    found.sort_by_key(|(i, _)| *i);
    let problems: Vec<String> = found.into_iter().flat_map(|(_, p)| p).collect();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(problems.is_empty(), "\n{}", problems.join("\n\n"));
}

/// `oxeon explain` prints a code's explanation, with or without its `E`.
#[test]
fn oxeon_explain_prints_one() {
    let explain = |code: &str| {
        Command::new(env!("CARGO_BIN_EXE_oxeon"))
            .args(["explain", code])
            .output()
            .unwrap()
    };
    let out = explain("E0382");
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.starts_with("# E0382: use of a moved value\n"),
        "{text}"
    );
    assert_eq!(explain("0382").stdout, out.stdout);
    let unknown = explain("E9999");
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("isn't a code oxeon explains"));
}
