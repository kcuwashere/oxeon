//! `oxeon` command-line tool.

use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use oxeon_compiler::{Diagnostic, Severity};
use oxeon_diagnostics::RenderOptions;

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
    /// Print the MIR of each function (debugging aid).
    Mir { file: PathBuf },
    /// Compile a source file to a WebAssembly module.
    Build {
        file: PathBuf,
        /// Output path; defaults to the input path with a `.wasm` extension.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Compile a source file and call one of its functions in the sandbox.
    Run {
        file: PathBuf,
        /// The function to call, e.g. `fib` or `math::double`.
        function: String,
        /// Arguments, e.g. `10`, `2.5`, `true` or `'x'`.
        #[arg(allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let file = match &cli.command {
        Command::Lex { file }
        | Command::Parse { file }
        | Command::Check { file }
        | Command::Mir { file }
        | Command::Build { file, .. }
        | Command::Run { file, .. } => file,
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
        Command::Mir { .. } => match oxeon_compiler::mir(&source) {
            Ok(text) => {
                print!("{text}");
                ExitCode::SUCCESS
            }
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
        Command::Run { function, args, .. } => match oxeon_compiler::compile(&source) {
            Ok(compiled) => {
                print_diagnostics(&name, &source, &compiled.warnings);
                match run(&compiled, &function, &args) {
                    Ok(output) => {
                        if let Some(output) = output {
                            println!("{output}");
                        }
                        ExitCode::SUCCESS
                    }
                    Err(message) => {
                        eprintln!("error: {message}");
                        ExitCode::FAILURE
                    }
                }
            }
            Err(errors) => report(&name, &source, &errors),
        },
    }
}

/// Calls `function` with `args` (parsed according to its Oxeon parameter
/// types) and formats the result the same way.
fn run(
    compiled: &oxeon_compiler::Compiled,
    function: &str,
    args: &[String],
) -> Result<Option<String>, String> {
    use oxeon_runtime::{Runtime, RuntimeConfig, Value};
    let Some(info) = compiled.functions.iter().find(|f| f.name == function) else {
        let available: Vec<&str> = compiled.functions.iter().map(|f| f.name.as_str()).collect();
        return Err(if available.is_empty() {
            format!("`{function}` isn't a compiled function (nothing in this file is compiled yet)")
        } else {
            format!(
                "`{function}` isn't a compiled function; available: {}",
                available.join(", ")
            )
        });
    };
    if args.len() != info.params.len() {
        return Err(format!(
            "`{function}` takes {} argument(s) ({}) but {} were given",
            info.params.len(),
            info.params.join(", "),
            args.len()
        ));
    }
    let values = args
        .iter()
        .zip(&info.params)
        .map(|(arg, ty)| parse_value(arg, ty))
        .collect::<Result<Vec<Value>, String>>()?;
    let runtime = Runtime::new(RuntimeConfig::default()).map_err(|e| e.to_string())?;
    let module = runtime.load(&compiled.wasm).map_err(|e| e.to_string())?;
    let mut instance = runtime.instantiate(&module).map_err(|e| e.to_string())?;
    let results = instance
        .call(function, &values)
        .map_err(|e| e.to_string())?;
    Ok(match (results.first(), &info.result) {
        (Some(value), Some(ty)) => Some(format_value(*value, ty)),
        _ => None,
    })
}

fn parse_value(arg: &str, ty: &str) -> Result<oxeon_runtime::Value, String> {
    use oxeon_runtime::Value;
    let bad = || format!("`{arg}` isn't a valid `{ty}`");
    Ok(match ty {
        "bool" => Value::I32(match arg {
            "true" => 1,
            "false" => 0,
            _ => return Err(bad()),
        }),
        "char" => {
            let mut chars = arg.trim_matches('\'').chars();
            let c = chars.next().ok_or_else(bad)?;
            if chars.next().is_some() {
                return Err(bad());
            }
            Value::I32(c as i32)
        }
        "f32" => Value::F32(arg.parse().map_err(|_| bad())?),
        "f64" => Value::F64(arg.parse().map_err(|_| bad())?),
        "i64" => Value::I64(arg.parse().map_err(|_| bad())?),
        "u64" => Value::I64(arg.parse::<u64>().map_err(|_| bad())? as i64),
        "i8" | "i16" | "i32" | "isize" => {
            let v: i64 = arg.parse().map_err(|_| bad())?;
            let (min, max) = match ty {
                "i8" => (i8::MIN as i64, i8::MAX as i64),
                "i16" => (i16::MIN as i64, i16::MAX as i64),
                _ => (i32::MIN as i64, i32::MAX as i64),
            };
            if v < min || v > max {
                return Err(bad());
            }
            Value::I32(v as i32)
        }
        "u8" | "u16" | "u32" | "usize" => {
            let v: u64 = arg.parse().map_err(|_| bad())?;
            let max = match ty {
                "u8" => u8::MAX as u64,
                "u16" => u16::MAX as u64,
                _ => u32::MAX as u64,
            };
            if v > max {
                return Err(bad());
            }
            Value::I32(v as u32 as i32)
        }
        _ => return Err(format!("can't pass a `{ty}` from the command line")),
    })
}

fn format_value(value: oxeon_runtime::Value, ty: &str) -> String {
    use oxeon_runtime::Value;
    match (value, ty) {
        (Value::I32(v), "bool") => (v != 0).to_string(),
        (Value::I32(v), "char") => {
            char::from_u32(v as u32).map_or(v.to_string(), |c| format!("'{c}'"))
        }
        (Value::I32(v), "u8" | "u16" | "u32" | "usize") => (v as u32).to_string(),
        (Value::I32(v), _) => v.to_string(),
        (Value::I64(v), "u64") => (v as u64).to_string(),
        (Value::I64(v), _) => v.to_string(),
        (Value::F32(v), _) => v.to_string(),
        (Value::F64(v), _) => v.to_string(),
    }
}

/// Color only on a terminal, and never when NO_COLOR is set (https://no-color.org).
fn use_color() -> bool {
    std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
}

/// Prints diagnostics to stderr, with source snippets.
fn print_diagnostics(name: &str, source: &str, diagnostics: &[Diagnostic]) {
    let options = RenderOptions { color: use_color() };
    for diagnostic in diagnostics {
        eprintln!("{}", diagnostic.render(name, source, options));
    }
}

/// Prints diagnostics and turns them into the process exit code.
fn report(name: &str, source: &str, diagnostics: &[Diagnostic]) -> ExitCode {
    print_diagnostics(name, source, diagnostics);
    let errors = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .count();
    if errors > 0 {
        let summary = format!("{errors} error{}", if errors == 1 { "" } else { "s" });
        if use_color() {
            eprintln!("\x1b[1;31merror\x1b[0m\x1b[1m: {summary}\x1b[0m");
        } else {
            eprintln!("error: {summary}");
        }
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
