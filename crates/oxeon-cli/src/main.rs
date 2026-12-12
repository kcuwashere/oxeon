//! `oxeon` command-line tool.

use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::engine::{
    ArgValueCandidates, ArgValueCompleter, CompletionCandidate, PathCompleter,
};
use oxeon_compiler::{Diagnostic, Severity};
use oxeon_diagnostics::RenderOptions;

mod ext_runner;
mod game;
mod project;
mod runners;
mod standalone;
mod test;
use oxeon_standalone::{ProgramGrants, Stop, outcome, print_log};

#[derive(Parser)]
#[command(
    name = "oxeon",
    version,
    about = "The Oxeon compiler and package manager",
    long_about = "The Oxeon compiler and package manager.\n\n\
        In a package (a folder with an `Oxeon.toml`, made by `oxeon new`), `check`, `build`, \
        `run` and `fmt` work on the package, or on every package of a workspace. Given a \
        file, they work on that file and the modules it declares."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
    /// Enable experimental features (comma-separated), as `#![feature(..)]` does
    #[arg(long, global = true, value_delimiter = ',', value_name = "FEATURES")]
    experimental: Vec<String>,
}

/// `--experimental`, for every compile.
static EXPERIMENTAL: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// Compile options: the features `--experimental` and `extra` enable.
fn options(extra: &[String]) -> oxeon_compiler::Options {
    let mut experimental = EXPERIMENTAL.get().cloned().unwrap_or_default();
    for f in extra {
        if !experimental.contains(f) {
            experimental.push(f.clone());
        }
    }
    oxeon_compiler::Options {
        experimental,
        ..Default::default()
    }
}

/// Compile options for a program that runs in the sandbox `config`: one
/// with unlimited fuel gets memory that's reused when freed (the free-list
/// allocator), and its memory may grow to the sandbox's limit.
fn program_options(
    config: &oxeon_runtime::RuntimeConfig,
    extra: &[String],
) -> oxeon_compiler::Options {
    oxeon_compiler::Options {
        free_list: config.fuel_per_instance == oxeon_runtime::UNLIMITED_FUEL,
        max_memory_bytes: Some(config.max_memory_bytes),
        ..options(extra)
    }
}

// (Parsed once, so the size of the largest command doesn't matter.)
#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
enum Command {
    /// Create a package in a new folder
    New {
        /// The folder to create; its name is the package's.
        #[arg(value_hint = clap::ValueHint::DirPath)]
        path: PathBuf,
        /// A library (`src/lib.ox`) instead of a program (`src/main.ox`).
        #[arg(long)]
        lib: bool,
        /// The package's name, if not the folder's.
        #[arg(long)]
        name: Option<String>,
    },
    /// Create a package in an existing folder
    Init {
        /// The folder [default: the current one].
        #[arg(value_hint = clap::ValueHint::DirPath, default_value = ".")]
        path: PathBuf,
        /// A library (`src/lib.ox`) instead of a program (`src/main.ox`).
        #[arg(long)]
        lib: bool,
        /// The package's name, if not the folder's.
        #[arg(long)]
        name: Option<String>,
    },
    /// Print the tokens of a source file (debugging aid).
    Lex {
        #[arg(add = ox_files())]
        file: PathBuf,
    },
    /// Print the syntax tree of a source file (debugging aid).
    Parse {
        #[arg(add = ox_files())]
        file: PathBuf,
    },
    /// Check the package, or a file, for errors without producing output
    Check {
        /// A file to check instead of the package.
        #[arg(add = ox_files())]
        file: Option<PathBuf>,
        /// The package to check, in a workspace.
        #[arg(short, long, value_name = "NAME")]
        package: Option<String>,
    },
    /// Print the MIR of each function (debugging aid).
    Mir {
        #[arg(add = ox_files())]
        file: PathBuf,
    },
    /// Build the package's programs as executables, or a file to a WebAssembly module
    ///
    /// In a package, each program becomes `target/<name>` (`.exe` on
    /// Windows): a standalone executable that runs it in the sandbox its
    /// `[sandbox]` describes, with nothing else installed; each mod
    /// (`kind = "mod"`), `target/<name>.wasm`, the module a game loads.
    /// Libraries are checked.
    Build {
        /// A file to compile instead of the package.
        #[arg(add = ox_files())]
        file: Option<PathBuf>,
        /// For a file: where to write the module [default: the file's path with `.wasm`].
        #[arg(short, long, value_hint = clap::ValueHint::FilePath, requires = "file")]
        output: Option<PathBuf>,
        /// For a mod (a file, or a package with `kind = "mod"`): the game's
        /// bindings file (`oxeon-bindings.ox`), so the module uses its types
        /// and loads in that game without compiling [default for a package:
        /// `oxeon-bindings.ox` in its folder or the one above]
        #[arg(long, value_name = "FILE", value_hint = clap::ValueHint::FilePath)]
        bindings: Option<PathBuf>,
        /// For a file: print the module as WebAssembly text instead of
        /// writing it (a debugging aid)
        #[arg(long, requires = "file")]
        wat: bool,
        /// The package to build, in a workspace.
        #[arg(short, long, value_name = "NAME", conflicts_with = "file")]
        package: Option<String>,
        /// In a package: write `target/<name>.wasm` (the WebAssembly module) instead of an executable.
        #[arg(long, conflicts_with = "file")]
        wasm: bool,
        /// The runner to put the program on [default: `oxeon-standalone` next to `oxeon`, or else
        /// `oxeon` itself; for another platform, the one released with this version].
        #[arg(long, value_name = "PATH", value_hint = clap::ValueHint::FilePath, conflicts_with_all = ["file", "wasm"])]
        runner: Option<PathBuf>,
        /// Build the executables for another platform, into `target/<TRIPLE>/`:
        /// `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-apple-darwin`,
        /// `aarch64-apple-darwin` or `x86_64-pc-windows-msvc` [default: this one]. For another
        /// platform than this one, the runner released with this version is downloaded into
        /// `~/.oxeon/runners/` and checked against the SHA-256 oxeon carries, or give one with
        /// `--runner`.
        #[arg(long, value_name = "TRIPLE", conflicts_with_all = ["file", "wasm"])]
        target: Option<String>,
    },
    /// Run the package's program, or call a file's function, in the sandbox
    ///
    /// Without a file, compiles the package's `src/main.ox` and calls `main`.
    /// With a file, calls FUNCTION (default `main`) with ARGS.
    ///
    /// The sandbox's settings come from, in order: the defaults, a
    /// `[sandbox]` table in an `Oxeon.toml` (the package's, or for a file,
    /// one next to it or in a folder above, or the one `--config` names),
    /// and these options:
    ///
    ///     [sandbox]
    ///     fuel = 5000000
    ///     max_memory = "16MiB"
    ///     seed = 42
    ///     allow = ["log", "random"]   # or: deny = ["random"]
    ///
    /// With `--frames` or `--fps`, FUNCTION is called again and again, as a
    /// game calls a system: each call gets the whole fuel budget and a fresh
    /// heap. If FUNCTION takes one more integer than ARGS gives, it gets the
    /// frame number (0, 1, 2, ...). Ctrl-C stops between frames.
    Run {
        /// A file to run instead of the package.
        #[arg(add = ox_files())]
        file: Option<PathBuf>,
        /// The function to call, e.g. `fib` or `math::double` [default: main].
        #[arg(add = ArgValueCandidates::new(function_candidates))]
        function: Option<String>,
        /// Arguments, e.g. `10`, `2.5`, `true` or `'x'`.
        #[arg(allow_hyphen_values = true, add = ArgValueCandidates::new(argument_candidates))]
        args: Vec<String>,
        /// The package to run, in a workspace.
        #[arg(short, long, value_name = "NAME", conflicts_with = "file")]
        package: Option<String>,
        #[command(flatten)]
        sandbox: SandboxArgs,
        #[command(flatten)]
        frames: FrameArgs,
        /// After `--`: the function's arguments if it takes any, or else the
        /// program's own (`std::env::args`, with the `args` capability).
        #[arg(last = true, value_name = "PROGRAM_ARGS")]
        program_args: Vec<String>,
    },
    /// Move git dependencies to the newest commits of their branches or tags
    ///
    /// A git dependency stays at the commit `Oxeon.lock` names until it's
    /// updated: this fetches each one (or those named) again and locks it
    /// to what its `branch`, `tag` or `rev` (or the default branch) names
    /// now.
    Update {
        /// The dependencies to update [default: all of them].
        names: Vec<String>,
    },
    /// Approve the package's host extensions, which oxeon builds and runs only once approved
    ///
    /// A host extension (`[extensions]` in `Oxeon.toml`) is a Rust crate:
    /// building it runs its code on this machine (build scripts,
    /// procedural macros), and its code runs outside the sandbox.
    /// `oxeon run`, `build` and `test` refuse to build one until it's
    /// approved for the package, at its source: a git extension at the
    /// commit `Oxeon.lock` names, a `path` one in its folder with its files as they
    /// are (any change needs approving again). Approvals are
    /// yours, in `~/.oxeon` (or `$OXEON_HOME`), never in the project.
    Extensions {
        #[command(subcommand)]
        command: ExtensionsCommand,
    },
    /// Say what an executable `oxeon build` made carries, without running it
    ///
    /// Prints the program's name, the version of oxeon that built it and
    /// the platform its code is for, the runner it's on (`oxeon-standalone`
    /// or a copy of `oxeon`), and its sandbox: fuel, memory, the
    /// capabilities it's allowed, and the environment variables and
    /// directories it may reach. Nothing in the file is run or loaded.
    /// `OXEON_INSPECT=1 ./program` prints the same.
    Inspect {
        /// The executable.
        #[arg(value_hint = clap::ValueHint::FilePath)]
        executable: PathBuf,
    },
    /// Explain an error code: what's wrong, an example and how to fix it
    ///
    /// The codes are rustc's where the mistake is the same (`E0308`), and
    /// the error index on oxeon.dev lists them all.
    Explain {
        /// The code, like `E0308` (or `0308`).
        code: String,
    },
    /// Run the package's tests, or a file's
    ///
    /// Compiles with the `#[cfg(test)]` items and runs each `#[test]`
    /// function in an instance of its own, in the sandbox (the `[sandbox]`
    /// table and the options), as `cargo test` does: what a test prints is
    /// shown if it fails. `#[ignore]` skips a test, `#[should_panic]`
    /// expects it to panic, and a test that returns `Err` fails. The exit
    /// status is 101 if any test fails.
    Test {
        /// A file to test instead of the package (a path ending in `.ox`),
        /// then FILTER: only the tests whose names contain it. After `--`,
        /// the test options are taken too, as `cargo test -- --ignored`
        /// passes them.
        #[arg(value_name = "[FILE] FILTER")]
        args: Vec<String>,
        /// The package to test, in a workspace [default: all of them].
        #[arg(short, long, value_name = "NAME")]
        package: Option<String>,
        #[command(flatten)]
        tests: test::TestArgs,
        #[command(flatten)]
        sandbox: SandboxArgs,
    },
    /// Format the package's files, or the given ones, in place (only whitespace changes)
    ///
    /// With `--check`, nothing is written: the files that aren't formatted
    /// are listed, and the exit status is 1 if there are any.
    Fmt {
        /// Files to format instead of the package's.
        #[arg(add = ox_files())]
        files: Vec<PathBuf>,
        /// Report unformatted files instead of formatting them.
        #[arg(long)]
        check: bool,
    },
    /// Print the script that sets up Tab completion in your shell
    ///
    /// Load it from your shell's startup file:
    ///
    /// - bash (`~/.bashrc`): `source <(oxeon completions bash)`
    /// - zsh (`~/.zshrc`): `source <(oxeon completions zsh)`
    /// - fish (`~/.config/fish/config.fish`): `oxeon completions fish | source`
    /// - PowerShell (`$PROFILE`): `oxeon completions powershell | Out-String | Invoke-Expression`
    ///
    /// Completion knows the subcommands, `.ox` files, and for `oxeon run`
    /// the file's functions (with their signatures) and `true`/`false` for
    /// `bool` arguments.
    #[command(verbatim_doc_comment)]
    Completions {
        /// `bash`, `zsh`, `fish`, `elvish` or `powershell`.
        #[arg(value_parser = ["bash", "zsh", "fish", "elvish", "powershell"])]
        shell: String,
    },
}

/// `oxeon extensions`' subcommands.
#[derive(Subcommand)]
enum ExtensionsCommand {
    /// Approve host extensions: each one's crate and source is shown first
    ///
    /// Read an extension's code before approving it. Approving pins it to
    /// its source: after `oxeon update` moves it to another commit, or its
    /// `path` names another folder, it needs approving again.
    Approve {
        /// The extensions to approve [default: all the package's].
        names: Vec<String>,
        /// The package whose extensions to approve, in a workspace.
        #[arg(short, long, value_name = "NAME")]
        package: Option<String>,
    },
}

/// The stack the compiler runs on. Its passes recurse over the program and
/// the library, and some platforms' main threads are small (Windows gives
/// 1 MiB).
const STACK: usize = 64 << 20;

fn main() -> ExitCode {
    std::thread::Builder::new()
        .name("oxeon".to_owned())
        .stack_size(STACK)
        .spawn(oxeon)
        .expect("a thread for the compiler")
        .join()
        .unwrap_or(ExitCode::FAILURE)
}

fn oxeon() -> ExitCode {
    // A program `oxeon build` made: run it (or with `OXEON_INSPECT=1`,
    // say what it is).
    if let Some(code) = oxeon_standalone::start(standalone::load) {
        return code;
    }
    // When a shell asks for completions (the `COMPLETE` variable is set),
    // answer and exit.
    clap_complete::CompleteEnv::with_factory(Cli::command).complete();
    let cli = Cli::parse();
    let _ = EXPERIMENTAL.set(cli.experimental.clone());
    if let Command::Completions { shell } = &cli.command {
        return completions(shell);
    }
    // Commands on the package the current folder is in.
    match &cli.command {
        Command::Fmt { files, check } if files.is_empty() => return project::fmt(*check),
        Command::Fmt { files, check } => return fmt(files, *check),
        Command::New { path, lib, name } => return project::new(path, *lib, name.as_deref()),
        Command::Init { path, lib, name } => return project::init(path, *lib, name.as_deref()),
        Command::Check {
            file: None,
            package,
        } => return project::check(package.as_deref()),
        Command::Build {
            file: None,
            package,
            bindings,
            wasm,
            runner,
            target,
            ..
        } => {
            return project::build(
                package.as_deref(),
                bindings.as_deref(),
                *wasm,
                runner.as_deref(),
                target.as_deref(),
            );
        }
        Command::Run {
            file: None,
            package,
            sandbox,
            frames,
            program_args,
            ..
        } => return project::run(package.as_deref(), sandbox, frames, program_args),
        Command::Test {
            args,
            package,
            tests,
            sandbox,
        } => return test_command(args, package.as_deref(), tests, sandbox),
        Command::Update { names } => return project::update(names),
        Command::Extensions {
            command: ExtensionsCommand::Approve { names, package },
        } => return project::approve_extensions(names, package.as_deref()),
        Command::Explain { code } => {
            return match oxeon_diagnostics::explanation(code) {
                Some(text) => {
                    print!("{text}");
                    ExitCode::SUCCESS
                }
                None => {
                    eprintln!(
                        "error: `{code}` isn't a code oxeon explains (codes look like `E0308`; the error index on oxeon.dev lists them)"
                    );
                    ExitCode::FAILURE
                }
            };
        }
        Command::Inspect { executable } => {
            return match oxeon_standalone::inspect(executable) {
                Ok(inspection) => {
                    print!("{inspection}");
                    ExitCode::SUCCESS
                }
                Err(message) => {
                    eprintln!("error: {message}");
                    ExitCode::FAILURE
                }
            };
        }
        _ => {}
    }
    let file = match &cli.command {
        Command::Lex { file } | Command::Parse { file } | Command::Mir { file } => file,
        Command::Check {
            file: Some(file), ..
        }
        | Command::Build {
            file: Some(file), ..
        }
        | Command::Run {
            file: Some(file), ..
        } => file,
        _ => unreachable!("handled above"),
    }
    .clone();
    let file = &file;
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
        Command::Check { .. } => {
            let program = load(file);
            // A game's file has Bevy's built-ins bound; its root module,
            // `src/main.ox`, is the game's `plugin`.
            let (prelude, target) = match game_root(file) {
                Some(root) => {
                    let is_root = oxeon_package::canonical(file).is_ok_and(|f| f == root);
                    let target = if is_root {
                        oxeon_compiler::Target::Game
                    } else {
                        oxeon_compiler::Target::Program
                    };
                    (oxeon_compiler::game_prelude(), target)
                }
                None => (String::new(), oxeon_compiler::Target::Program),
            };
            let options = oxeon_compiler::Options {
                target,
                ..options(&[])
            };
            match oxeon_compiler::check_program_with(&program, &prelude, &options) {
                Ok(compiled) => report_program(&program, &compiled.warnings),
                Err(errors) => report_program(&program, &errors),
            }
        }
        Command::Mir { .. } => match oxeon_compiler::mir(&source) {
            Ok(text) => {
                print!("{text}");
                ExitCode::SUCCESS
            }
            Err(errors) => report(&name, &source, &errors),
        },
        Command::Build {
            output,
            bindings,
            wat,
            ..
        } => {
            // A mod's host prelude: Bevy's types, then the game's.
            let host = match bindings {
                Some(path) => match std::fs::read_to_string(&path) {
                    Ok(text) => format!("{}{text}", oxeon_compiler::bevy_prelude()),
                    Err(err) => {
                        eprintln!("error: could not read {}: {err}", path.display());
                        return ExitCode::FAILURE;
                    }
                },
                None => String::new(),
            };
            let program = load(file);
            let options = oxeon_compiler::Options {
                overflow_wraps: overflow_wraps(file),
                ..options(&[])
            };
            match oxeon_compiler::compile_program_with(&program, &host, &options) {
                Ok(compiled) => {
                    print_program_diagnostics(&program, &compiled.warnings);
                    if wat {
                        return match wasmprinter::print_bytes(&compiled.wasm) {
                            Ok(text) => {
                                print!("{text}");
                                ExitCode::SUCCESS
                            }
                            Err(err) => {
                                eprintln!("error: {err}");
                                ExitCode::FAILURE
                            }
                        };
                    }
                    let output = output.unwrap_or_else(|| file.with_extension("wasm"));
                    let module = oxeon_compiler::metadata::embed(&compiled, &host);
                    if let Err(err) = std::fs::write(&output, module) {
                        eprintln!("error: could not write {}: {err}", output.display());
                        return ExitCode::FAILURE;
                    }
                    ExitCode::SUCCESS
                }
                Err(errors) => report_program(&program, &errors),
            }
        }
        Command::Run {
            function,
            args,
            sandbox,
            frames,
            program_args,
            ..
        } => {
            // The sandbox first: a program with unlimited fuel is compiled
            // with memory that's reused (the free-list allocator), and its
            // memory may grow to its `max_memory`.
            let (config, config_file) = match sandbox_config(file, &sandbox) {
                Ok(c) => c,
                Err(message) => {
                    eprintln!("error: {message}");
                    return ExitCode::FAILURE;
                }
            };
            match compile_file(file, &config) {
                Ok((program, compiled)) => {
                    print_program_diagnostics(&program, &compiled.warnings);
                    if sandbox.stats {
                        print_settings(&config, config_file.as_deref());
                    }
                    let function = function.as_deref().unwrap_or("main");
                    // After `--`: a function's arguments, if it takes any.
                    let takes_args = compiled
                        .functions
                        .iter()
                        .any(|f| f.name == function && !f.params.is_empty());
                    let (args, program_args) = if takes_args {
                        let mut all = args.clone();
                        all.extend(program_args.iter().cloned());
                        (all, Vec::new())
                    } else {
                        (args.clone(), program_args.clone())
                    };
                    let grants = match program_grants(file, &sandbox) {
                        Ok(g) => g,
                        Err(message) => {
                            eprintln!("error: {message}");
                            return ExitCode::FAILURE;
                        }
                    };
                    let name = file
                        .file_stem()
                        .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
                    // `[sandbox]`'s directories are from its file's folder; the
                    // options' from here.
                    let base = program_base(file, &sandbox);
                    let mut os = match grants.os_grants(&name, &program_args, &base) {
                        Ok(os) => os,
                        Err(message) => {
                            eprintln!("error: {message}");
                            return ExitCode::FAILURE;
                        }
                    };
                    // A file in a package: the package's bundled files, as
                    // `oxeon run` in the package gives them.
                    let _bundle = match bundled_for(file, &mut os) {
                        Ok(b) => b,
                        Err(message) => {
                            eprintln!("error: {message}");
                            return ExitCode::FAILURE;
                        }
                    };
                    match run(
                        &compiled,
                        function,
                        &args,
                        config,
                        Some(&os),
                        sandbox.stats,
                        &frames,
                    ) {
                        Ok(output) => {
                            if let Some(output) = output {
                                println!("{output}");
                            }
                            ExitCode::SUCCESS
                        }
                        Err(stop) => stop.report("error: ", 1),
                    }
                }
                Err((program, errors)) => report_program(&program, &errors),
            }
        }
        _ => unreachable!("handled above"),
    }
}

/// `oxeon fmt`: formats each file in place, or with `check`, lists the
/// ones that aren't formatted.
fn fmt(files: &[PathBuf], check: bool) -> ExitCode {
    let mut failed = false;
    let mut unformatted = false;
    for file in files {
        let source = match std::fs::read_to_string(file) {
            Ok(source) => source,
            Err(err) => {
                eprintln!("error: could not read {}: {err}", file.display());
                failed = true;
                continue;
            }
        };
        let formatted = match oxeon_syntax::fmt::format(&source) {
            Ok(formatted) => formatted,
            Err(err) => {
                eprintln!("error: {}: {err}", file.display());
                failed = true;
                continue;
            }
        };
        if formatted == source {
            continue;
        }
        if check {
            println!("{}", file.display());
            unformatted = true;
        } else if let Err(err) = std::fs::write(file, formatted) {
            eprintln!("error: could not write {}: {err}", file.display());
            failed = true;
        }
    }
    if failed || unformatted {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// Writes the shell's completion script: it calls this program back (with
/// `COMPLETE` set) each time you press Tab, so completions follow the files
/// on disk.
fn completions(shell: &str) -> ExitCode {
    let shells = clap_complete::env::Shells::builtins();
    let Some(shell) = shells.completer(shell) else {
        eprintln!("error: unknown shell `{shell}`");
        return ExitCode::FAILURE;
    };
    // The full path, so completion works even if `oxeon` isn't on PATH.
    let program = std::env::current_exe()
        .ok()
        .and_then(|p| p.to_str().map(str::to_owned))
        .unwrap_or_else(|| "oxeon".to_owned());
    let mut out = std::io::stdout().lock();
    match shell.write_registration("COMPLETE", "oxeon", "oxeon", &program, &mut out) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

/// Completes `.ox` files (and directories, to reach them).
fn ox_files() -> ArgValueCompleter {
    ArgValueCompleter::new(
        PathCompleter::any().filter(|p| p.is_dir() || p.extension().is_some_and(|e| e == "ox")),
    )
}

/// The command line being completed: the words after `--` (the shell
/// passes them to the completer like that).
fn completed_words() -> Vec<String> {
    let args: Vec<String> = std::env::args().collect();
    match args.iter().position(|a| a == "--") {
        Some(i) => args[i + 1..].to_vec(),
        None => Vec::new(),
    }
}

/// For `oxeon run FILE FUNCTION ARGS..`: the file's compiled functions, and
/// how many words come after the function.
fn run_target() -> Option<(oxeon_compiler::Compiled, Vec<String>)> {
    let words = completed_words();
    let run = words.iter().position(|w| w == "run")?;
    let after: Vec<String> = words[run + 1..]
        .iter()
        .filter(|w| !w.starts_with('-'))
        .cloned()
        .collect();
    let (_, compiled) =
        compile_file(std::path::Path::new(after.first()?), &Default::default()).ok()?;
    Some((compiled, after))
}

/// `oxeon run FILE <Tab>`: the functions it can call, with their
/// signatures as hints.
fn function_candidates() -> Vec<CompletionCandidate> {
    let Some((compiled, _)) = run_target() else {
        return Vec::new();
    };
    compiled
        .functions
        .iter()
        .map(|f| {
            let result = f
                .result
                .as_ref()
                .map_or(String::new(), |r| format!(" -> {r}"));
            let signature = format!("fn {}({}){result}", f.name, f.params.join(", "));
            CompletionCandidate::new(&f.name).help(Some(signature.into()))
        })
        .collect()
}

/// `oxeon run FILE FUNCTION <Tab>`: `true` and `false` for a `bool`
/// parameter; for the others, nothing to pick from, but the parameter's
/// type as a hint.
fn argument_candidates() -> Vec<CompletionCandidate> {
    let Some((compiled, after)) = run_target() else {
        return Vec::new();
    };
    let Some(function) = after.get(1) else {
        return Vec::new();
    };
    let Some(info) = compiled.functions.iter().find(|f| &f.name == function) else {
        return Vec::new();
    };
    // The words after FILE and FUNCTION are the arguments; the last one is
    // the one being completed.
    let index = after.len().saturating_sub(3);
    match info.params.get(index).map(String::as_str) {
        Some("bool") => ["true", "false"]
            .into_iter()
            .map(|v| CompletionCandidate::new(v).help(Some("bool".into())))
            .collect(),
        _ => Vec::new(),
    }
}

/// Calls `function` with `args` (parsed according to its Oxeon parameter
/// types) and formats the result the same way.
fn run(
    compiled: &oxeon_compiler::Compiled,
    function: &str,
    args: &[String],
    config: oxeon_runtime::RuntimeConfig,
    os: Option<&oxeon_runtime::OsGrants>,
    stats: bool,
    frames: &FrameArgs,
) -> Result<Option<String>, Stop> {
    use oxeon_runtime::{Runtime, Value};
    let Some(info) = compiled.functions.iter().find(|f| f.name == function) else {
        let available: Vec<&str> = compiled.functions.iter().map(|f| f.name.as_str()).collect();
        return Err(Stop::Failed(if available.is_empty() {
            format!("`{function}` isn't a compiled function (nothing in this file is compiled yet)")
        } else {
            format!(
                "`{function}` isn't a compiled function; available: {}",
                available.join(", ")
            )
        }));
    };
    // In frames, a last integer parameter without an argument is the frame
    // number.
    let frame_param = frames
        .enabled()
        .then(|| info.params.split_last())
        .flatten()
        .filter(|(last, rest)| rest.len() == args.len() && is_integer(last))
        .map(|(last, _)| last.clone());
    if args.len() != info.params.len() && frame_param.is_none() {
        return Err(Stop::Failed(format!(
            "`{function}` takes {} argument(s) ({}) but {} were given",
            info.params.len(),
            info.params.join(", "),
            args.len()
        )));
    }
    let values = args
        .iter()
        .zip(&info.params)
        .map(|(arg, ty)| parse_value(arg, ty))
        .collect::<Result<Vec<Value>, String>>()?;
    let budget = config.fuel_per_instance;
    let config = oxeon_runtime::RuntimeConfig {
        backtraces: oxeon_standalone::backtraces_wanted(),
        ..config
    };
    let runtime = Runtime::new(config).map_err(|e| e.to_string())?;
    // A program reaches the operating system as `os` allows.
    let mut instance = match os {
        Some(os) => {
            let module = runtime
                .load_program(&compiled.wasm, os)
                .map_err(|e| e.to_string())?;
            runtime
                .instantiate_program(&module, os)
                .map_err(|e| e.to_string())?
        }
        None => {
            let module = runtime.load(&compiled.wasm).map_err(|e| e.to_string())?;
            runtime.instantiate(&module).map_err(|e| e.to_string())?
        }
    };
    // What it logs is printed as it logs it.
    let sites = std::sync::Arc::new(compiled.log_sites.clone());
    oxeon_standalone::on_thread_failure(&mut instance, sites.clone(), "error: ".to_owned(), 1);
    instance.set_log_sink(Some(Box::new(move |site, args| {
        if let Some(site) = sites.get(site as usize) {
            print_log(site, args);
        }
    })));
    if !frames.enabled() {
        let results = instance.call(function, &values);
        if stats {
            let used = budget.saturating_sub(instance.remaining_fuel());
            eprintln!("fuel used: {used} of {}", fuel_text(budget));
        }
        let calls = instance.take_host_calls();
        let results = outcome(results, &calls, &compiled.log_sites)?;
        return Ok(match (results.first(), &info.result) {
            (Some(value), Some(ty)) => Some(format_value(*value, ty)),
            _ => None,
        });
    }
    let frames = oxeon_standalone::Frames {
        function: function.to_owned(),
        frame_param,
        fps: frames.fps,
        count: frames.frames,
    };
    let ran =
        oxeon_standalone::run_frames(&mut instance, &compiled.log_sites, &frames, &values, budget)?;
    if stats {
        eprintln!(
            "frames: {}; most fuel in one frame: {} of {}",
            ran.frames,
            ran.most_fuel,
            fuel_text(budget)
        );
    }
    Ok(None)
}

/// Whether an Oxeon type name is an integer's.
fn is_integer(ty: &str) -> bool {
    oxeon_standalone::FRAME_TYPES.contains(&ty)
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
    print_summary(diagnostics, None);
}

/// rustc's last line (`error: aborting due to 2 previous errors`), or, for
/// a package's `unit` (`` `app` (bin "app") ``), Cargo's (``error: could
/// not compile `app` (bin "app") due to 2 previous errors``), if there were
/// errors or warnings.
fn print_summary(diagnostics: &[Diagnostic], unit: Option<&str>) {
    let Some((severity, text)) = oxeon_diagnostics::summary(diagnostics, unit) else {
        return;
    };
    // Where the codes are explained, as rustc says it: after its own
    // summary, before Cargo's.
    let explained = explained_codes(diagnostics);
    if unit.is_some() {
        print_explained(&explained);
    }
    print_summary_line(severity, &text);
    if unit.is_none() && !explained.is_empty() {
        eprintln!();
        print_explained(&explained);
    }
}

/// The codes of `diagnostics`' errors that `oxeon explain` explains, in
/// order, each once.
fn explained_codes(diagnostics: &[Diagnostic]) -> Vec<&'static str> {
    let mut codes: Vec<&'static str> = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .filter_map(|d| d.code)
        .filter(|c| {
            oxeon_diagnostics::is_rust_code(c) && oxeon_diagnostics::explanation(c).is_some()
        })
        .collect();
    codes.sort_unstable();
    codes.dedup();
    codes
}

/// rustc's pointer to the codes' explanations.
fn print_explained(codes: &[&str]) {
    match codes {
        [] => {}
        [one] => eprintln!("For more information about this error, try `oxeon explain {one}`."),
        [first, ..] => {
            eprintln!(
                "Some errors have detailed explanations: {}.",
                codes.join(", ")
            );
            eprintln!("For more information about an error, try `oxeon explain {first}`.");
        }
    }
}

fn print_summary_line(severity: Severity, text: &str) {
    if use_color() {
        let color = if severity == Severity::Error {
            "1;31"
        } else {
            "1;33"
        };
        eprintln!("\x1b[{color}m{severity}\x1b[0m\x1b[1m: {text}\x1b[0m");
    } else {
        eprintln!("{severity}: {text}");
    }
}

/// `file` and the modules it declares with `mod name;`.
fn load(file: &std::path::Path) -> oxeon_compiler::sources::Program {
    oxeon_compiler::sources::load_file(file, &oxeon_compiler::sources::Disk)
}

type CompileResult = Result<
    (oxeon_compiler::sources::Program, oxeon_compiler::Compiled),
    (oxeon_compiler::sources::Program, Vec<Diagnostic>),
>;

/// Whether `file`'s arithmetic wraps on overflow: `[profile]
/// overflow-checks = false` in its package's manifest, or in its
/// workspace's when the package doesn't say.
fn overflow_wraps(file: &std::path::Path) -> bool {
    let Ok(start) = oxeon_package::canonical(file) else {
        return false;
    };
    // The nearest manifest's setting, or else its workspace's.
    for dir in start.ancestors().skip(1) {
        let Some(path) = oxeon_package::manifest_in(dir).ok().flatten() else {
            continue;
        };
        if !same_owner(&path, &start) {
            break;
        }
        let Some(m) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| oxeon_package::Manifest::parse(&text).ok())
        else {
            break;
        };
        if let Some(checks) = m.profile.overflow_checks {
            return !checks;
        }
        if m.workspace.is_some() {
            break;
        }
    }
    false
}

/// If `file` is in a game (its package's `Oxeon.toml` has `[game]`), the
/// game's root module: its package's `src/main.ox`.
fn game_root(file: &std::path::Path) -> Option<PathBuf> {
    let start = oxeon_package::canonical(file).ok()?;
    let dir = start
        .ancestors()
        .skip(1)
        .find(|d| oxeon_package::manifest_in(d).ok().flatten().is_some())?;
    let path = oxeon_package::manifest_in(dir).ok().flatten()?;
    if !same_owner(&path, &start) {
        return None;
    }
    let manifest = oxeon_package::Manifest::read(&path).ok()?;
    manifest.game.as_ref()?;
    Some(dir.join("src").join("main.ox"))
}

/// Loads and compiles `file`, a program to run in the sandbox `config`.
fn compile_file(file: &std::path::Path, config: &oxeon_runtime::RuntimeConfig) -> CompileResult {
    compile_file_with(file, config, false)
}

/// [`compile_file`], for tests with `test`.
fn compile_file_with(
    file: &std::path::Path,
    config: &oxeon_runtime::RuntimeConfig,
    test: bool,
) -> CompileResult {
    let program = load(file);
    let options = oxeon_compiler::Options {
        test,
        overflow_wraps: overflow_wraps(file),
        ..program_options(config, &[])
    };
    match oxeon_compiler::compile_program_with(&program, "", &options) {
        Ok(compiled) => Ok((program, compiled)),
        Err(errors) => Err((program, errors)),
    }
}

/// `oxeon test`: a file's tests (when the first argument ends in `.ox`),
/// or the project's.
fn test_command(
    args: &[String],
    package: Option<&str>,
    tests: &test::TestArgs,
    sandbox: &SandboxArgs,
) -> ExitCode {
    let (args, tests) = match test::harness_args(args, tests) {
        Ok(a) => a,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    let (args, tests) = (&args, &tests);
    let file = args
        .first()
        .filter(|a| a.ends_with(".ox"))
        .map(PathBuf::from);
    let filter = args.get(usize::from(file.is_some())).map(String::as_str);
    let Some(file) = file else {
        return project::test(package, filter, tests, sandbox);
    };
    if package.is_some() {
        eprintln!("error: `--package` tests a package, not a file");
        return ExitCode::FAILURE;
    }
    let (config, _) = match sandbox_config(&file, sandbox) {
        Ok(c) => c,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    let compiled = match compile_file_with(&file, &config, true) {
        Ok((program, compiled)) => {
            print_program_diagnostics(&program, &compiled.warnings);
            compiled
        }
        Err((program, errors)) => return report_program(&program, &errors),
    };
    let grants = match program_grants(&file, sandbox) {
        Ok(g) => g,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    let name = file
        .file_stem()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let os = match grants.os_grants(&name, &[], &program_base(&file, sandbox)) {
        Ok(os) => os,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    match test::run(
        &project::shown(&file),
        &compiled,
        config,
        &os,
        filter,
        tests,
    ) {
        Ok(counts) if counts.failed == 0 => ExitCode::SUCCESS,
        Ok(_) => ExitCode::from(101),
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

/// Prints diagnostics about a program, each with the file it's about, and
/// the summary.
fn print_program_diagnostics(
    program: &oxeon_compiler::sources::Program,
    diagnostics: &[Diagnostic],
) {
    print_program_diagnostics_for(program, diagnostics, None);
}

/// [`print_program_diagnostics`], with Cargo's summary for a package's
/// `unit` (`` `app` (bin "app") ``).
fn print_program_diagnostics_for(
    program: &oxeon_compiler::sources::Program,
    diagnostics: &[Diagnostic],
    unit: Option<&str>,
) {
    let options = RenderOptions { color: use_color() };
    for diagnostic in diagnostics {
        let (file, local) = program.map.locate(diagnostic);
        eprintln!(
            "{}",
            local.render(&project::shown(&file.path), &file.text, options)
        );
    }
    print_summary(diagnostics, unit);
}

/// Prints diagnostics about a program and turns them into the exit code.
fn report_program(
    program: &oxeon_compiler::sources::Program,
    diagnostics: &[Diagnostic],
) -> ExitCode {
    report_program_for(program, diagnostics, None)
}

/// [`report_program`] for a package's `unit`.
fn report_program_for(
    program: &oxeon_compiler::sources::Program,
    diagnostics: &[Diagnostic],
    unit: Option<&str>,
) -> ExitCode {
    print_program_diagnostics_for(program, diagnostics, unit);
    exit_code(diagnostics)
}

/// Prints diagnostics and turns them into the process exit code.
fn report(name: &str, source: &str, diagnostics: &[Diagnostic]) -> ExitCode {
    print_diagnostics(name, source, diagnostics);
    exit_code(diagnostics)
}

/// Failure if there are errors.
fn exit_code(diagnostics: &[Diagnostic]) -> ExitCode {
    if diagnostics.iter().any(|d| d.severity == Severity::Error) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// `oxeon run`'s sandbox options.
#[derive(clap::Args, Debug, Default)]
#[command(next_help_heading = "Sandbox")]
struct SandboxArgs {
    /// Fuel for the call: roughly, how many instructions it may run, or
    /// `unlimited` for a program that runs until it's done [default: 10000000]
    #[arg(long, value_name = "N")]
    fuel: Option<oxeon_package::Fuel>,
    /// The most memory the mod may use, like `16MiB` or `65536` [default: 64MiB]
    #[arg(long, value_name = "SIZE")]
    max_memory: Option<String>,
    /// Seed for random numbers, so a run can be repeated [default: a new one each run]
    #[arg(long, value_name = "N")]
    seed: Option<u64>,
    /// Allow only these capabilities (comma-separated); a program's
    /// operating system too: `stdin`, `clock`, `args`, `terminal`
    #[arg(long, value_delimiter = ',', value_name = "CAPS", value_parser = clap::builder::PossibleValuesParser::new(all_capability_names()))]
    allow: Option<Vec<String>>,
    /// Deny these capabilities (comma-separated)
    #[arg(long, value_delimiter = ',', value_name = "CAPS", value_parser = clap::builder::PossibleValuesParser::new(all_capability_names()))]
    deny: Vec<String>,
    /// An environment variable the program can read (repeatable)
    #[arg(long = "env", value_name = "NAME")]
    env: Vec<String>,
    /// A directory the program can read, from here (repeatable)
    #[arg(long = "fs-read", value_name = "DIR")]
    fs_read: Vec<String>,
    /// A directory the program can read and write, from here (repeatable)
    #[arg(long = "fs-write", value_name = "DIR")]
    fs_write: Vec<String>,
    /// Where the program can connect: `host:port`, or `host:*` (repeatable)
    #[arg(long = "net-connect", value_name = "HOST:PORT", value_parser = net_connect_arg)]
    net_connect: Vec<String>,
    /// Where the program can listen or bind a UDP socket: `host:port`, or `host:*` (repeatable)
    #[arg(long = "net-listen", value_name = "HOST:PORT", value_parser = net_connect_arg)]
    net_listen: Vec<String>,
    /// How many threads besides `main` the program may run at once
    #[arg(long, value_name = "N")]
    threads: Option<u32>,
    /// A program the program can run: a name found on the `PATH`, or a path from here (repeatable)
    #[arg(long = "process", value_name = "PROGRAM")]
    process: Vec<String>,
    /// Read sandbox settings from this file instead of looking for `Oxeon.toml`
    #[arg(long, value_name = "FILE", value_hint = clap::ValueHint::FilePath)]
    config: Option<PathBuf>,
    /// Print the fuel the call used, and the settings it ran with
    #[arg(long)]
    stats: bool,
}

/// `oxeon run`'s options for calling a function frame after frame.
#[derive(clap::Args, Debug, Default)]
#[command(next_help_heading = "Frames")]
struct FrameArgs {
    /// Call the function this many times [default: until Ctrl-C, with --fps]
    #[arg(long, value_name = "N")]
    frames: Option<u64>,
    /// Call the function this many times a second [default: as fast as it runs, with --frames]
    #[arg(long, value_name = "RATE", value_parser = parse_fps)]
    fps: Option<f64>,
    /// Frames even without either: a package's `[run]`.
    #[arg(skip)]
    always: bool,
}

impl FrameArgs {
    fn enabled(&self) -> bool {
        self.always || self.frames.is_some() || self.fps.is_some()
    }
}

fn parse_fps(s: &str) -> Result<f64, String> {
    match s.parse::<f64>() {
        Ok(fps) if fps > 0.0 && fps <= 1000.0 => Ok(fps),
        _ => Err("expected a rate from more than 0 to 1000".to_owned()),
    }
}

/// The `Oxeon.toml` for `file`: next to it, or in a folder above.
fn find_config(file: &std::path::Path) -> Option<PathBuf> {
    let start = oxeon_package::canonical(file).ok()?;
    start
        .ancestors()
        .skip(1)
        .filter_map(|d| oxeon_package::manifest_in(d).ok().flatten())
        .find(|m| same_owner(m, &start))
}

/// Whether `a` and `b` belong to the same user: an `Oxeon.toml` someone
/// else put in a folder above (`/tmp/Oxeon.toml`) doesn't grant a file
/// anything.
#[cfg(unix)]
fn same_owner(a: &std::path::Path, b: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.uid() == b.uid(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_owner(_: &std::path::Path, _: &std::path::Path) -> bool {
    true
}

/// The sandbox `oxeon run` uses for `file`, and where its settings came from.
fn sandbox_config(
    file: &std::path::Path,
    args: &SandboxArgs,
) -> Result<(oxeon_runtime::RuntimeConfig, Option<PathBuf>), String> {
    let path = args.config.clone().or_else(|| find_config(file));
    let from_file = match &path {
        Some(p) => {
            let text = std::fs::read_to_string(p)
                .map_err(|e| format!("could not read {}: {e}", p.display()))?;
            oxeon_package::Manifest::parse(&text)
                .map_err(|e| format!("{}: {e}", p.display()))?
                .sandbox
        }
        None => oxeon_package::Sandbox::default(),
    };
    sandbox_from(&from_file, path.as_deref(), args)
}

/// The bundled files (`[package] include`) of the package `file` is in,
/// unpacked and added to `os` as the package's executable has them: kept
/// while the run lasts. `None` for a file in no package, or one that
/// includes nothing.
fn bundled_for(
    file: &std::path::Path,
    os: &mut oxeon_runtime::OsGrants,
) -> Result<Option<oxeon_standalone::Extracted>, String> {
    let Some(manifest) = find_config(file) else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(&manifest)
        .map_err(|e| format!("could not read {}: {e}", manifest.display()))?;
    let parsed = oxeon_package::Manifest::parse(&text)
        .map_err(|e| format!("{}: {e}", manifest.display()))?;
    let include = parsed
        .package
        .as_ref()
        .map_or(&[][..], |p| p.include.as_slice());
    let root = manifest.parent().unwrap_or(std::path::Path::new("."));
    let extracted =
        oxeon_standalone::Extracted::new(&oxeon_standalone::collect_bundle(root, include)?)?;
    if let Some(e) = &extracted {
        e.grant(os)?;
    }
    Ok(extracted)
}

/// Where a file's `[sandbox]` `fs` grants are found from: its
/// `Oxeon.toml`'s folder, or here. (The options' are always from here.)
fn program_base(file: &std::path::Path, args: &SandboxArgs) -> PathBuf {
    args.config
        .clone()
        .or_else(|| find_config(file))
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// A file's program grants: from the `[sandbox]` its settings come from
/// (see [`sandbox_config`]), then the options.
fn program_grants(file: &std::path::Path, args: &SandboxArgs) -> Result<ProgramGrants, String> {
    let table = match args.config.clone().or_else(|| find_config(file)) {
        Some(p) => {
            let text = std::fs::read_to_string(&p)
                .map_err(|e| format!("could not read {}: {e}", p.display()))?;
            oxeon_package::Manifest::parse(&text)
                .map_err(|e| format!("{}: {e}", p.display()))?
                .sandbox
        }
        None => oxeon_package::Sandbox::default(),
    };
    let grants = grants_from(&table, args);
    // A file by itself has no host extensions.
    check_extension_grants(&grants, &[])?;
    Ok(grants)
}

/// The sandbox from a `[sandbox]` table (in the file at `path`), then the
/// options; `--config` replaces the table.
fn sandbox_from(
    table: &oxeon_package::Sandbox,
    path: Option<&std::path::Path>,
    args: &SandboxArgs,
) -> Result<(oxeon_runtime::RuntimeConfig, Option<PathBuf>), String> {
    use oxeon_runtime::{Capabilities, RuntimeConfig};
    let (from_file, path) = match &args.config {
        Some(p) if Some(p.as_path()) != path => {
            let text = std::fs::read_to_string(p)
                .map_err(|e| format!("could not read {}: {e}", p.display()))?;
            let m = oxeon_package::Manifest::parse(&text)
                .map_err(|e| format!("{}: {e}", p.display()))?;
            (m.sandbox, Some(p.clone()))
        }
        _ => (table.clone(), path.map(|p| p.to_owned())),
    };
    let mut config = RuntimeConfig::default();
    match args.fuel.or(from_file.fuel) {
        Some(oxeon_package::Fuel::Limit(n)) => config.fuel_per_instance = n,
        Some(oxeon_package::Fuel::Unlimited) => {
            config.fuel_per_instance = oxeon_runtime::UNLIMITED_FUEL;
        }
        None => {}
    }
    let memory = match (&args.max_memory, &from_file.max_memory) {
        (Some(s), _) => Some(oxeon_package::schema::parse_size(s)?),
        (None, Some(toml::Value::String(s))) => Some(oxeon_package::schema::parse_size(s)?),
        (None, Some(toml::Value::Integer(n))) => {
            Some(usize::try_from(*n).map_err(|_| "max_memory must be positive")?)
        }
        (None, Some(other)) => {
            return Err(format!(
                "max_memory must be a size like \"16MiB\", not {other}"
            ));
        }
        (None, None) => None,
    };
    if let Some(bytes) = memory {
        config.max_memory_bytes = bytes;
    }
    config.random_seed = args.seed.or(from_file.seed);
    let mut caps = Capabilities::ALL;
    let set = |caps: &mut Capabilities, names: &[String], value: bool| -> Result<(), String> {
        // (A program's operating system and its host extensions are
        // granted apart: `program_grants`.)
        for name in names.iter().filter(|n| !is_program_grant(n)) {
            *caps.get_mut(name).ok_or_else(|| {
                format!(
                    "unknown capability `{name}` (known: {})",
                    all_capability_names().join(", ")
                )
            })? = value;
        }
        Ok(())
    };
    // The file first, then the options.
    if let Some(allow) = &from_file.allow {
        caps = Capabilities::NONE;
        set(&mut caps, allow, true)?;
    }
    set(&mut caps, from_file.deny.as_deref().unwrap_or(&[]), false)?;
    if let Some(allow) = &args.allow {
        caps = Capabilities::NONE;
        set(&mut caps, allow, true)?;
    }
    set(&mut caps, &args.deny, false)?;
    config.capabilities = caps;
    Ok((config, path))
}

/// A program's operating-system capabilities, off unless granted:
/// `allow = ["stdin", "clock", "args", "terminal"]` (or `--allow`).
const OS_NAMES: [&str; 4] = ["stdin", "clock", "args", "terminal"];

/// What `allow = ["ext:sqlite"]` grants: the host extension `sqlite`.
const EXTENSION_GRANT: &str = "ext:";

/// Whether `allow` and `deny`'s `name` is a program's grant rather than a
/// capability: its operating system's, or a host extension's.
fn is_program_grant(name: &str) -> bool {
    OS_NAMES.contains(&name) || name.starts_with(EXTENSION_GRANT)
}

/// The capability names `allow` and `deny` take: mods' and programs'.
fn all_capability_names() -> Vec<&'static str> {
    oxeon_runtime::Capabilities::NAMES
        .into_iter()
        .chain(OS_NAMES)
        .chain(["ext:<name>"])
        .collect()
}

/// From a `[sandbox]` table and the options.
pub(crate) fn grants_from(table: &oxeon_package::Sandbox, args: &SandboxArgs) -> ProgramGrants {
    let mut os: Vec<String> = Vec::new();
    let grant = |names: &[String], allowed: bool, os: &mut Vec<String>| {
        for n in names.iter().filter(|n| is_program_grant(n)) {
            if allowed {
                if !os.contains(n) {
                    os.push(n.clone());
                }
            } else {
                os.retain(|o| o != n);
            }
        }
    };
    grant(table.allow.as_deref().unwrap_or(&[]), true, &mut os);
    grant(table.deny.as_deref().unwrap_or(&[]), false, &mut os);
    if let Some(allow) = &args.allow {
        os.retain(|o| allow.contains(o));
        grant(allow, true, &mut os);
    }
    grant(&args.deny, false, &mut os);
    // `ext:<name>`s are kept apart.
    let extensions: Vec<String> = os
        .iter()
        .filter_map(|n| n.strip_prefix(EXTENSION_GRANT))
        .map(str::to_owned)
        .collect();
    os.retain(|n| !n.starts_with(EXTENSION_GRANT));
    let mut env = table.env.clone().unwrap_or_default();
    env.extend(args.env.iter().cloned());
    env.dedup();
    let fs = table.fs.clone().unwrap_or_default();
    let net = table.net.clone().unwrap_or_default();
    let mut net_connect = net.connect;
    net_connect.extend(args.net_connect.iter().cloned());
    net_connect.dedup();
    let mut net_listen = net.listen;
    net_listen.extend(args.net_listen.iter().cloned());
    net_listen.dedup();
    ProgramGrants {
        os,
        env,
        fs_read: fs.read,
        fs_write: fs.write,
        fs_read_here: args.fs_read.clone(),
        fs_write_here: args.fs_write.clone(),
        net_connect,
        net_listen,
        threads: args.threads.or(table.threads).unwrap_or(0),
        process: table.process.clone().unwrap_or_default(),
        process_here: args.process.clone(),
        extensions,
    }
}

/// Checks that each host extension `grants` gives is one of `listed` (a
/// package's `[extensions]`).
pub(crate) fn check_extension_grants(
    grants: &ProgramGrants,
    listed: &[oxeon_package::ExtensionInfo],
) -> Result<(), String> {
    for name in &grants.extensions {
        if !listed.iter().any(|e| e.name == *name) {
            return Err(if listed.is_empty() {
                format!(
                    "`{EXTENSION_GRANT}{name}` grants the host extension `{name}`, but the program has none: name it in `[extensions]` in `Oxeon.toml`"
                )
            } else {
                format!(
                    "`{EXTENSION_GRANT}{name}` grants the host extension `{name}`, which `[extensions]` doesn't name"
                )
            });
        }
    }
    Ok(())
}

/// `--net-connect`'s and `--net-listen`'s value, checked as `net`'s are.
fn net_connect_arg(addr: &str) -> Result<String, String> {
    oxeon_package::check_connect(addr).map(|()| addr.to_owned())
}

/// `--stats`: the sandbox's settings, on stderr.
fn print_settings(config: &oxeon_runtime::RuntimeConfig, file: Option<&std::path::Path>) {
    let caps = config.capabilities;
    let allowed: Vec<&str> = oxeon_runtime::Capabilities::NAMES
        .iter()
        .copied()
        .filter(|n| *caps.clone().get_mut(n).expect("a known name"))
        .collect();
    if let Some(file) = file {
        eprintln!("sandbox settings from {}", file.display());
    }
    eprintln!(
        "fuel: {}; memory: up to {} KiB; seed: {}; allowed: {}",
        fuel_text(config.fuel_per_instance),
        config.max_memory_bytes >> 10,
        config
            .random_seed
            .map_or("new each run".to_owned(), |s| s.to_string()),
        if allowed.is_empty() {
            "nothing".to_owned()
        } else {
            allowed.join(", ")
        }
    );
}

/// A fuel budget as `--stats` shows it: the number, or `unlimited`.
fn fuel_text(fuel: u64) -> String {
    if fuel == oxeon_runtime::UNLIMITED_FUEL {
        "unlimited".to_owned()
    } else {
        fuel.to_string()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// An `Oxeon.toml` above a file counts only if its owner is the file's:
    /// a file of root's (`/etc/passwd`) isn't the same user's as one the
    /// tests make, when they don't run as root.
    #[test]
    fn manifests_above_need_the_same_owner() {
        let dir = std::env::temp_dir().join(format!("oxeon-owner-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("Oxeon.toml"), "[sandbox]\nenv = [\"HOME\"]\n").unwrap();
        std::fs::write(dir.join("sub/a.ox"), "fn main() {}\n").unwrap();
        let file = dir.join("sub/a.ox");
        assert!(same_owner(&dir.join("Oxeon.toml"), &file));
        let found = find_config(&file).expect("the manifest above");
        assert_eq!(
            oxeon_package::canonical(&found).unwrap(),
            oxeon_package::canonical(dir.join("Oxeon.toml")).unwrap()
        );
        use std::os::unix::fs::MetadataExt;
        let mine = std::fs::metadata(&file).unwrap().uid();
        if mine != 0 {
            assert!(!same_owner(std::path::Path::new("/etc/passwd"), &file));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
