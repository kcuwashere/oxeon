use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;

/// What one thread found in one file.
struct Report {
    path: String,
    lines: usize,
    words: usize,
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect()
}

fn main() {
    let paths: Vec<String> = std::env::args().skip(1).collect();
    if paths.is_empty() {
        eprintln!("usage: census FILE...");
        std::process::exit(2);
    }
    let totals: Arc<Mutex<HashMap<String, usize>>> = Arc::new(Mutex::new(HashMap::new()));
    let (tx, rx) = mpsc::channel();
    let mut handles = Vec::new();
    for path in paths {
        let tx = tx.clone();
        let totals = Arc::clone(&totals);
        handles.push(thread::spawn(move || {
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(err) => {
                    eprintln!("census: {path}: {err}");
                    return false;
                }
            };
            let found = words(&text);
            {
                let mut map = totals.lock().unwrap();
                for w in &found {
                    *map.entry(w.clone()).or_insert(0) += 1;
                }
            }
            tx.send(Report { path, lines: text.lines().count(), words: found.len() })
                .unwrap();
            true
        }));
    }
    drop(tx);

    let mut reports: Vec<Report> = rx.iter().collect();
    let mut failed = 0;
    for h in handles {
        if !h.join().unwrap() {
            failed += 1;
        }
    }
    reports.sort_by(|a, b| a.path.cmp(&b.path));
    for r in &reports {
        println!("{:>6} lines {:>6} words  {}", r.lines, r.words, r.path);
    }

    let map = totals.lock().unwrap();
    let mut top: Vec<(&String, &usize)> = map.iter().collect();
    top.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    println!("{} distinct words; most common:", map.len());
    for (w, n) in top.iter().take(3) {
        println!("{n:>6} {w}");
    }
    if failed > 0 {
        std::process::exit(1);
    }
}
