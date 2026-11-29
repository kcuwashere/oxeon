//! `oxeon` command-line tool.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use oxeon_compiler::Diagnostic;

#[derive(Parser)]
#[command(name = "oxeon", version, about = "The Oxeon compiler")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print the tokens of a source file (debugging aid).
    Lex { file: PathBuf },
    /// Print the syntax tree of a source file (debugging aid).
    Parse { file: PathBuf },
    /// Check a source file for errors without producing output.
    Check { file: PathBuf },
    /// Compile a source file to a WebAssembly module.
    Build {
        file: PathBuf,
        /// Output path; defaults to the input path with a `.wasm` extension.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let file = match &cli.command {
        Command::Lex { file }
        | Command::Parse { file }
        | Command::Check { file }
        | Command::Build { file, .. } => file,
    };
    let source = match std::fs::read_to_string(file) {
        Ok(source) => source,
        Err(err) => {
            eprintln!("error: could not read {}: {err}", file.display());
            return ExitCode::FAILURE;
        }
    };
    let name = file.display().to_string();

    match cli.command {
        Command::Lex { .. } => {
            let (tokens, diagnostics) = oxeon_syntax::lex(&source);
            for token in &tokens {
                let (line, col) = oxeon_diagnostics::line_col(&source, token.span.start);
                println!("{line}:{col}\t{:?}\t{}", token.kind, token.text(&source));
            }
            report(&name, &source, &diagnostics)
        }
        Command::Parse { .. } => {
            let parsed = oxeon_syntax::parse(&source);
            println!("{:#?}", parsed.file);
            report(&name, &source, &parsed.diagnostics)
        }
        Command::Check { .. } => match oxeon_compiler::compile(&source) {
            Ok(compiled) => report(&name, &source, &compiled.warnings),
            Err(errors) => report(&name, &source, &errors),
        },
        Command::Build { file, output } => match oxeon_compiler::compile(&source) {
            Ok(compiled) => {
                print_diagnostics(&name, &source, &compiled.warnings);
                let output = output.unwrap_or_else(|| file.with_extension("wasm"));
                if let Err(err) = std::fs::write(&output, &compiled.wasm) {
                    eprintln!("error: could not write {}: {err}", output.display());
                    return ExitCode::FAILURE;
                }
                ExitCode::SUCCESS
            }
            Err(errors) => report(&name, &source, &errors),
        },
    }
}

/// Prints diagnostics to stderr.
fn print_diagnostics(name: &str, source: &str, diagnostics: &[Diagnostic]) {
    for diagnostic in diagnostics {
        eprintln!("{}", diagnostic.render_plain(name, source));
    }
}

/// Prints diagnostics and turns them into the process exit code.
fn report(name: &str, source: &str, diagnostics: &[Diagnostic]) -> ExitCode {
    print_diagnostics(name, source, diagnostics);
    let failed = diagnostics
        .iter()
        .any(|d| d.severity == oxeon_compiler::Severity::Error);
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
