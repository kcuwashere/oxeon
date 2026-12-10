//! The editor's command line, headless: one command per line on standard
//! input, each answer as JSON on standard output (an error on standard
//! error, and the run goes on).

use std::io::{BufRead, Write};

fn main() {
    let mut editor = oxeon_editor::Editor::new();
    let stdout = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        match editor.run_line(&line) {
            Ok(serde_json::Value::Null) => {}
            Ok(value) => {
                let pretty = serde_json::to_string_pretty(&value).unwrap_or_default();
                let _ = writeln!(stdout.lock(), "{pretty}");
            }
            Err(error) => eprintln!("error[{}]: {}", error.code, error.message),
        }
    }
}
