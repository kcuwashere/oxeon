// Prints each line that contains a pattern, in the files named on the
// command line and, for a directory, in every file under it, as
// `path:line:text`. Exits with 0 if a line matched, 1 if none did and 2 on
// an error, as grep does.
//
//     oxeon run grep.ox -- fox data
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process;

/// The files under `dir`, in order of their paths.
fn walk(dir: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir)? {
        entries.push(entry?.path());
    }
    entries.sort();
    for path in entries {
        if path.is_dir() {
            walk(&path, files)?;
        } else {
            files.push(path);
        }
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: grep PATTERN PATH...");
        process::exit(2);
    }
    let pattern = args[0].as_str();
    let mut files = Vec::new();
    for root in &args[1..] {
        let root = Path::new(root);
        if root.is_dir() {
            if let Err(e) = walk(root, &mut files) {
                eprintln!("grep: {}: {e}", root.display());
                process::exit(2);
            }
        } else {
            files.push(root.to_path_buf());
        }
    }
    let mut found = false;
    for file in &files {
        let text = match fs::read_to_string(file) {
            Ok(text) => text,
            Err(e) => {
                eprintln!("grep: {}: {e}", file.display());
                continue;
            }
        };
        for (i, line) in text.lines().enumerate() {
            if line.contains(pattern) {
                println!("{}:{}:{}", file.display(), i + 1, line);
                found = true;
            }
        }
    }
    process::exit(if found { 0 } else { 1 });
}
