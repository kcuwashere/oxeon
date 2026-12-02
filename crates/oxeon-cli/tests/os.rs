//! Programs' operating system, through WASI: arguments, environment
//! variables, input and output, and the clocks, each granted in `[sandbox]`
//! or by `oxeon run`'s options, and refused before the program runs when it
//! isn't.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const PROGRAM: &str = r#"use std::env;
use std::io::{self, BufRead, Write};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    println!("args {:?} home {:?} missing {:?}", args, env::var("GREETING"), env::var("NOPE").is_err());
    let start = Instant::now();
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() > 1_700_000_000;
    let mut total = 0;
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        total += line.trim().parse::<i32>().unwrap_or(0);
    }
    let mut out = io::stdout();
    writeln!(out, "total {total} {since} {}", start.elapsed().as_secs() < 5).unwrap();
}
"#;

fn dir(name: &str, manifest: Option<&str>) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("oxeon-os-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("os.ox"), PROGRAM).unwrap();
    if let Some(m) = manifest {
        std::fs::write(dir.join("Oxeon.toml"), m).unwrap();
    }
    dir
}

/// Runs `os.ox` with `args`, `input` on its stdin and `GREETING` set.
fn run(dir: &Path, args: &[&str], input: &str) -> (bool, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .arg("run")
        .arg(dir.join("os.ox"))
        .args(args)
        .env("GREETING", "hello")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("oxeon runs");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn granted_by_options() {
    let d = dir("options", None);
    let (ok, out, err) = run(
        &d,
        &[
            "--allow",
            "log,stdin,clock,args",
            "--env",
            "GREETING",
            "--",
            "x",
            "y",
        ],
        "3\n4\n",
    );
    assert!(ok, "{err}");
    assert_eq!(
        out,
        "args [\"x\", \"y\"] home Ok(\"hello\") missing true\ntotal 7 true true\n"
    );
    // Without `stdin`, the input is empty; without `args` or `--env`, the
    // arguments and the variable aren't there.
    let (ok, out, err) = run(&d, &["--allow", "log,clock", "--", "x"], "3\n");
    assert!(ok, "{err}");
    assert_eq!(
        out,
        "args [] home Err(NotPresent) missing true\ntotal 0 true true\n"
    );
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn refused_before_it_runs() {
    let d = dir("refused", None);
    let (ok, out, err) = run(&d, &[], "");
    assert!(!ok);
    assert!(out.is_empty(), "{out}");
    assert!(
        err.contains("`clock`, which it needs for `std::time`"),
        "{err}"
    );
    std::fs::remove_dir_all(d).unwrap();
}

/// A program that may read files runs without any granted: there's
/// nothing to open, so a file is `PermissionDenied`, saying how to grant it.
#[test]
fn files_without_a_grant_are_denied_when_used() {
    let d = std::env::temp_dir().join(format!("oxeon-os-nofs-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("in.txt"), "secret").unwrap();
    std::fs::write(
        d.join("nofs.ox"),
        r#"use std::io::Read;
fn main() {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).unwrap();
    println!("stdin {}", text.len());
    match std::fs::read_to_string("in.txt") {
        Ok(t) => println!("read {t}"),
        Err(e) => println!("{:?}: {e}", e.kind()),
    }
}
"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .current_dir(&d)
        .args(["run", "nofs.ox", "--allow", "log,stdin"])
        .output()
        .expect("oxeon runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.starts_with("stdin 0\nPermissionDenied: permission denied"),
        "{stdout}"
    );
    assert!(stdout.contains("--fs-read"), "{stdout}");
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn granted_by_the_manifest() {
    let d = dir(
        "manifest",
        Some("[sandbox]\nallow = [\"log\", \"clock\", \"stdin\"]\nenv = [\"GREETING\"]\n"),
    );
    let (ok, out, err) = run(&d, &[], "5\n");
    assert!(ok, "{err}");
    assert_eq!(
        out,
        "args [] home Ok(\"hello\") missing true\ntotal 5 true true\n"
    );
    std::fs::remove_dir_all(d).unwrap();
}

const FILES: &str = r#"use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
fn main() -> std::io::Result<()> {
    let text = fs::read_to_string("data/in.txt")?;
    let count = BufReader::new(File::open("data/in.txt")?).lines().count();
    fs::create_dir_all("out/sub/deeper")?;
    fs::write("out/sub/a.txt", format!("{} lines\n", count))?;
    let mut f = OpenOptions::new().append(true).open("out/sub/a.txt")?;
    writeln!(f, "more")?;
    drop(f);
    let back = fs::read_to_string("out/sub/a.txt")?;
    let meta = fs::metadata("out/sub/a.txt")?;
    println!("{:?} {:?} {} {} {:?}", text, back, meta.is_file(), meta.len(), fs::exists("out/nope.txt"));
    fs::rename("out/sub/a.txt", "out/b.txt")?;
    fs::remove_file("out/b.txt")?;
    println!("{:?}", fs::read_to_string("../secret.txt").unwrap_err().kind());
    println!("{:?}", fs::write("data/x.txt", "no").unwrap_err().kind());
    // Paths as Rust takes them: any reference to text.
    let (name, lit) = (String::from("data/in.txt"), "data/in.txt");
    println!("{} {} {} {}", fs::read_to_string(&name)?.len(), fs::read_to_string(&lit)?.len(), fs::read(&&name)?.len(), fs::read_to_string(name)?.len());
    Ok(())
}
"#;

/// `std::fs` in the directories `fs` maps in: reading, writing, appending,
/// directories, metadata, renaming and removing; a path outside them, or a
/// write into a read-only one, is `PermissionDenied`.
#[test]
fn files_in_the_granted_directories() {
    let d = std::env::temp_dir().join(format!("oxeon-os-fs-{}", std::process::id()));
    std::fs::create_dir_all(d.join("data")).unwrap();
    std::fs::create_dir_all(d.join("out")).unwrap();
    std::fs::write(d.join("data/in.txt"), "line one\nline two\n").unwrap();
    std::fs::write(d.join("fsprog.ox"), FILES).unwrap();
    std::fs::write(
        d.join("Oxeon.toml"),
        "[sandbox]\nfs = { read = [\"data\"], write = [\"out\"] }\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .arg("run")
        .arg(d.join("fsprog.ox"))
        .output()
        .expect("oxeon runs");
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(out.status.success(), "{stderr}");
    assert_eq!(
        stdout,
        "\"line one\\nline two\\n\" \"2 lines\\nmore\\n\" true 13 Ok(false)\nPermissionDenied\nPermissionDenied\n18 18 18 18\n"
    );
    assert!(d.join("out/sub/deeper").is_dir());
    assert!(!d.join("out/b.txt").exists());
    std::fs::remove_dir_all(d).unwrap();
}
