// Counts the lines, words and bytes of the files named on the command line,
// or of standard input, as `wc` does.
//
//     oxeon run wc.ox -- data/poem.txt data/list.txt

use std::env;
use std::fs;
use std::io::{self, Read};
use std::process;

struct Counts {
    lines: usize,
    words: usize,
    bytes: usize,
}

fn count(text: &str) -> Counts {
    Counts {
        lines: text.lines().count(),
        words: text.split_whitespace().count(),
        bytes: text.len(),
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut total = Counts { lines: 0, words: 0, bytes: 0 };
    if args.is_empty() {
        let mut text = String::new();
        if let Err(e) = io::stdin().read_to_string(&mut text) {
            eprintln!("wc: {e}");
            process::exit(1);
        }
        let c = count(&text);
        println!("{:>7} {:>7} {:>7}", c.lines, c.words, c.bytes);
        return;
    }
    let mut failed = false;
    for path in &args {
        match fs::read_to_string(path) {
            Ok(text) => {
                let c = count(&text);
                println!("{:>7} {:>7} {:>7} {}", c.lines, c.words, c.bytes, path);
                total.lines += c.lines;
                total.words += c.words;
                total.bytes += c.bytes;
            }
            Err(e) => {
                eprintln!("wc: {path}: {e}");
                failed = true;
            }
        }
    }
    if args.len() > 1 {
        println!("{:>7} {:>7} {:>7} total", total.lines, total.words, total.bytes);
    }
    if failed {
        process::exit(1);
    }
}
