// Adds up the numbers on standard input in a `u8`, to show integer overflow.
// As in a Rust debug build, a plain `+` that overflows panics (an executable
// exits with 101). With `--checked` the program asks `checked_add` instead and says
// where it stopped; with `--wrapping` it wraps around, as a release build
// does.
//
//     echo 100 100 60 | oxeon run tally.ox -- --checked

use std::env;
use std::io::{self, Read};
use std::process;

fn main() {
    let mode = env::args().nth(1).unwrap_or_default();
    let mut text = String::new();
    io::stdin().read_to_string(&mut text).unwrap();
    let mut total: u8 = 0;
    for word in text.split_whitespace() {
        let n: u8 = match word.parse() {
            Ok(n) => n,
            Err(e) => {
                println!("{word}: {e}");
                process::exit(1);
            }
        };
        match mode.as_str() {
            "--checked" => match total.checked_add(n) {
                Some(sum) => total = sum,
                None => {
                    println!("overflow after {total}, adding {n}");
                    process::exit(1);
                }
            },
            "--wrapping" => total = total.wrapping_add(n),
            _ => total += n,
        }
    }
    println!("total {total}");
}
