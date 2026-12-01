//! The book's examples (website/content/book): each ```oxeon,program block
//! is a package's `src/main.ox`, compiled and run; its output must be the
//! ```text,output block after it. Each ```oxeon,fail block must not compile,
//! with the error in the ```text,error block after it. (Mod examples,
//! ```oxeon, are compiled against a game by crates/oxeon/tests/docs.rs.)

use std::path::PathBuf;

use oxeon_runner::{compile, run};

/// A block: chapter, line, kind (`oxeon,program`), code, and the block
/// after it if it's `text,..`.
struct Block {
    chapter: String,
    line: usize,
    kind: String,
    code: String,
    after: Option<(String, String)>,
    /// `seed=N` after the kind: the seed for random numbers (42 if not).
    seed: u64,
}

fn blocks() -> Vec<Block> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../website/content/book");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("the book")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .collect();
    paths.sort();
    let mut out: Vec<Block> = Vec::new();
    for path in paths {
        let text = std::fs::read_to_string(&path).unwrap();
        let chapter = path.file_name().unwrap().to_string_lossy().into_owned();
        let lines: Vec<&str> = text.lines().collect();
        let mut i = 0;
        let mut found: Vec<(usize, String, String)> = Vec::new();
        while i < lines.len() {
            if let Some(kind) = lines[i].strip_prefix("```") {
                let start = i;
                let mut code = String::new();
                i += 1;
                while i < lines.len() && !lines[i].starts_with("```") {
                    code.push_str(lines[i]);
                    code.push('\n');
                    i += 1;
                }
                found.push((start + 1, kind.trim().to_owned(), code));
            }
            i += 1;
        }
        for (n, (line, info, code)) in found.iter().enumerate() {
            let mut words = info.split_whitespace();
            let kind = words.next().unwrap_or("").to_owned();
            if !kind.starts_with("oxeon,") {
                continue;
            }
            let seed = words
                .find_map(|w| w.strip_prefix("seed="))
                .map_or(42, |s| s.parse().expect("a seed"));
            let after = found
                .get(n + 1)
                .filter(|(_, k, _)| k.starts_with("text,"))
                .map(|(_, k, c)| (k.clone(), c.clone()));
            out.push(Block {
                chapter: chapter.clone(),
                line: *line,
                kind,
                code: code.clone(),
                after,
                seed,
            });
        }
    }
    out
}

#[test]
fn the_books_programs_run_as_shown() {
    let mut problems = Vec::new();
    let blocks = blocks();
    assert!(!blocks.is_empty(), "the book has its examples");
    for b in &blocks {
        let at = format!("{}:{}", b.chapter, b.line);
        match b.kind.as_str() {
            "oxeon,program" => match compile(&b.code) {
                Ok(compiled) => {
                    let notes: Vec<&str> = compiled
                        .warnings
                        .iter()
                        .map(|w| w.message.as_str())
                        .collect();
                    if !notes.is_empty() {
                        problems.push(format!("{at}: notes: {notes:?}"));
                    }
                    let output = run(&compiled, b.seed).output;
                    match &b.after {
                        Some((kind, expected)) if kind == "text,output" => {
                            if &output != expected {
                                problems.push(format!(
                                    "{at}: printed\n{output}but the book shows\n{expected}"
                                ));
                            }
                        }
                        _ if output.is_empty() => {}
                        _ => problems.push(format!(
                            "{at}: prints something, but no ```text,output block follows:\n{output}"
                        )),
                    }
                }
                Err(e) => problems.push(format!("{at}: doesn't compile:\n{e}")),
            },
            "oxeon,fail" => match compile(&b.code) {
                Ok(_) => problems.push(format!("{at}: compiles, but should fail")),
                Err(errors) => {
                    if let Some((kind, expected)) = &b.after
                        && kind == "text,error"
                    {
                        let first = expected.lines().next().unwrap_or("");
                        if !errors.lines().any(|l| l.starts_with(first)) {
                            problems.push(format!(
                                "{at}: the errors are\n{errors}\nbut the book shows\n{first}"
                            ));
                        }
                    }
                }
            },
            "oxeon,ignore" | "oxeon,fragment" => {}
            other => problems.push(format!("{at}: unknown block kind `{other}`")),
        }
    }
    assert!(problems.is_empty(), "\n{}", problems.join("\n\n"));
}
