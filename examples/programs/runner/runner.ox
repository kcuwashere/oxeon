// Runs a tool with the arguments given and reports on it: how it exited, how
// much it printed on each stream, and the first word it said. A tool that
// can't be started is reported by the kind of the error.
//
//     oxeon run runner.ox -- rustc --version

use std::env;
use std::process::{self, Command};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        println!("usage: runner TOOL [ARGS]...");
        process::exit(2);
    }
    let output = match Command::new(&args[0]).args(&args[1..]).output() {
        Ok(output) => output,
        Err(e) => {
            println!("{}: could not start ({:?})", args[0], e.kind());
            process::exit(127);
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    let first = stdout.split_whitespace().next().unwrap_or("nothing");
    println!("{}: {}", args[0], output.status);
    println!("stdout: {} lines, first word {first}", stdout.lines().count());
    println!(
        "stderr: {}",
        if output.stderr.is_empty() { "empty" } else { "not empty" }
    );
    process::exit(output.status.code().unwrap_or(1));
}
