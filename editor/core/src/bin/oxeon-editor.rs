//! The editor's command line, headless: one command per line on standard
//! input, each answer as JSON on standard output (an error on standard
//! error, and the run goes on).

use std::io::{BufRead, Write};

fn main() {
    // Plugins are installed in `--config <folder>`, by default
    // `$OXEON_HOME/editor` (`~/.oxeon/editor`).
    let mut args = std::env::args().skip(1);
    let config: Option<std::path::PathBuf> = match (args.next().as_deref(), args.next()) {
        (Some("--config"), Some(dir)) if args.next().is_none() => Some(dir.into()),
        (None, _) => oxeon_package::git::oxeon_home()
            .ok()
            .map(|home| home.join("editor")),
        _ => {
            eprintln!("usage: oxeon-editor [--config <folder>]");
            std::process::exit(2);
        }
    };
    let mut editor = match config {
        Some(config) => oxeon_editor::Editor::with_config(config),
        None => oxeon_editor::Editor::new(),
    };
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
