//! `oxeon-editor`: command lines on standard input, answers on standard
//! output, errors on standard error, and the run goes on after one.

use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn reads_lines_and_goes_on_after_an_error() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_oxeon-editor"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b":get #player\n\n:help core.get\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(stderr, "error[no_session]: not attached to a game\n");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let help: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(help["name"], "core.get");
}
