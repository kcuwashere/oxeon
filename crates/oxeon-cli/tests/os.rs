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

/// The `[sandbox]`'s folders are found from its `Oxeon.toml`, and
/// `--fs-read`'s from the current folder, together (the options used to
/// move the manifest's to the current folder too).
#[test]
fn manifest_and_option_folders_each_from_their_own_place() {
    let d = std::env::temp_dir().join(format!("oxeon-os-fs-bases-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("pkg/data")).unwrap();
    std::fs::create_dir_all(d.join("cwd/extra")).unwrap();
    std::fs::write(d.join("pkg/data/a.txt"), "from the package").unwrap();
    std::fs::write(d.join("cwd/extra/b.txt"), "from here").unwrap();
    std::fs::write(
        d.join("pkg/Oxeon.toml"),
        "[sandbox]\nfs = { read = [\"data\"] }\n",
    )
    .unwrap();
    std::fs::write(
        d.join("pkg/both.ox"),
        "fn main() {\n    println!(\"{:?} {:?}\", std::fs::read_to_string(\"data/a.txt\"), std::fs::read_to_string(\"extra/b.txt\"));\n}\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .current_dir(d.join("cwd"))
        .arg("run")
        .arg(d.join("pkg/both.ox"))
        .args(["--fs-read", "extra"])
        .output()
        .expect("oxeon runs");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "Ok(\"from the package\") Ok(\"from here\")\n"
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

/// `fs::write` of a byte string or an array (Rust's `AsRef<[u8]>` for
/// arrays), and names as text with `to_string_lossy`. As rustc's build
/// prints.
#[test]
fn byte_strings_and_names_as_text() {
    let d = std::env::temp_dir().join(format!("oxeon-os-bytes-{}", std::process::id()));
    std::fs::create_dir_all(d.join("out")).unwrap();
    std::fs::write(d.join("bytes.ox"), BYTES).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .args(["run", "--fs-write", "out"])
        .arg(d.join("bytes.ox"))
        .current_dir(&d)
        .output()
        .expect("oxeon runs");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "[97, 98, 0, 99] [1, 2, 3] [\"b.bin\", \"c.bin\"] out/c.bin\n"
    );
    std::fs::remove_dir_all(d).unwrap();
}

const BYTES: &str = r#"use std::fs;
fn main() {
    fs::write("out/b.bin", b"ab\x00c").unwrap();
    let arr = [1u8, 2, 3];
    fs::write("out/c.bin", &arr).unwrap();
    let mut names: Vec<String> = fs::read_dir("out")
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    let path = std::path::Path::new("out/c.bin");
    println!("{:?} {:?} {:?} {}", fs::read("out/b.bin").unwrap(), fs::read(path).unwrap(), names, path.to_string_lossy());
}
"#;

/// Calls into the operating system again and again, each kind more times
/// than 4 MiB could hold if it kept its buffers.
const BUSY: &str = r#"use std::io::Write;
use std::time::Instant;
fn main() {
    let start = Instant::now();
    let mut n = 0u64;
    for _ in 0..200000 {
        if start.elapsed().as_secs() < 1000 {
            n += 1;
        }
    }
    for _ in 0..50000 {
        n += std::env::args().count() as u64;
    }
    let mut file = std::fs::File::create("data/out.txt").unwrap();
    for _ in 0..100000 {
        file.write_all(b"x").unwrap();
    }
    drop(file);
    for _ in 0..50000 {
        n += std::fs::metadata("data/out.txt").unwrap().len() / 100000;
    }
    for _ in 0..100 {
        n += std::fs::read_to_string("data/out.txt").unwrap().len() as u64 / 100000;
    }
    for _ in 0..1000 {
        n += std::fs::read_dir("data").unwrap().count() as u64;
    }
    println!("{n}");
}
"#;

/// What `std` reads from or writes to the operating system goes through
/// buffers it frees: a long-running program that keeps asking the time,
/// its arguments or its files stays in the same memory.
#[test]
fn the_operating_system_takes_no_memory_for_good() {
    let d = std::env::temp_dir().join(format!("oxeon-os-busy-{}", std::process::id()));
    std::fs::create_dir_all(d.join("data")).unwrap();
    std::fs::write(d.join("busy.ox"), BUSY).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .current_dir(&d)
        .args([
            "run",
            "busy.ox",
            "--fuel",
            "unlimited",
            "--max-memory",
            "4MiB",
        ])
        .args(["--allow", "clock,log", "--fs-write", "data"])
        .output()
        .expect("oxeon runs");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "301100\n");
    std::fs::remove_dir_all(d).unwrap();
}

/// `std::thread::sleep` waits, on the monotonic clock: with the `clock`
/// capability, and refused before the program runs without it.
#[test]
fn sleeping() {
    let d = std::env::temp_dir().join(format!("oxeon-os-sleep-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("sleep.ox"),
        "use std::thread;\n\
         use std::time::{Duration, Instant};\n\
         fn main() {\n\
             let start = Instant::now();\n\
             for i in 0..4 {\n\
                 thread::sleep(Duration::from_millis(25));\n\
                 println!(\"tick {i}\");\n\
             }\n\
             thread::sleep(Duration::ZERO);\n\
             println!(\"{}\", start.elapsed() >= Duration::from_millis(100));\n\
         }\n",
    )
    .unwrap();
    let run = |allow: &str| {
        Command::new(env!("CARGO_BIN_EXE_oxeon"))
            .current_dir(&d)
            .args(["run", "sleep.ox", "--allow", allow])
            .output()
            .expect("oxeon runs")
    };
    let started = std::time::Instant::now();
    let out = run("clock,log");
    let took = started.elapsed();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "tick 0\ntick 1\ntick 2\ntick 3\ntrue\n"
    );
    assert!(took >= std::time::Duration::from_millis(100), "{took:?}");
    let out = run("log");
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("`clock`, which it needs for `std::time` and sleeping"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::remove_dir_all(d).unwrap();
}

const NET: &str = r#"use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::time::Duration;
fn main() {
    let port: u16 = std::env::args().nth(1).unwrap().parse().unwrap();
    let mut s = TcpStream::connect(("localhost", port)).unwrap();
    println!("peer {}", s.peer_addr().unwrap().port() == port);
    println!("zero {:?}", s.set_read_timeout(Some(Duration::ZERO)).map_err(|e| e.kind()));
    s.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
    let mut buf = [0u8; 4];
    println!("waited {:?}", s.read(&mut buf).map_err(|e| e.kind()));
    s.set_read_timeout(None).unwrap();
    s.write_all(b"ping").unwrap();
    s.shutdown(Shutdown::Write).unwrap();
    let mut reply = String::new();
    s.read_to_string(&mut reply).unwrap();
    println!("reply {}", reply);
    let dropped = TcpStream::connect(format!("localhost:{port}")).unwrap();
    drop(dropped);
    let ip = TcpStream::connect(format!("127.0.0.1:{port}"));
    println!("ip {:?}", ip.map_err(|e| e.kind()));
    println!("name {:?}", TcpStream::connect("example.com:80").map_err(|e| e.kind()));
}
"#;

/// A program connects where its sandbox lists (`localhost`, here), reads
/// and writes, times out, shuts down and closes as Rust's `TcpStream`
/// does; a host or an address it doesn't list is `PermissionDenied`
/// before anything is looked up.
#[test]
fn connections_where_the_sandbox_allows() {
    use std::io::Read;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        // The first: "ping" until the end, then "pong" back.
        let (mut s, _) = listener.accept().unwrap();
        let mut got = String::new();
        s.read_to_string(&mut got).unwrap();
        s.write_all(b"pong").unwrap();
        drop(s);
        // The second is dropped at once: the end, nothing in it.
        let (mut s, _) = listener.accept().unwrap();
        let mut rest = Vec::new();
        s.read_to_end(&mut rest).unwrap();
        (got, rest.len())
    });
    let d = dir(
        "net",
        Some(
            "[sandbox]\nallow = [\"log\", \"args\", \"clock\"]\nnet = { connect = [\"localhost:*\"] }\n",
        ),
    );
    std::fs::write(d.join("os.ox"), NET).unwrap();
    let port_text = port.to_string();
    let (ok, out, err) = run(&d, &["--", &port_text], "");
    assert!(ok, "{err}");
    // A read that times out is `WouldBlock` on Unix and `TimedOut` on
    // Windows, as Rust's `set_read_timeout` documents.
    let waited = if cfg!(windows) {
        "TimedOut"
    } else {
        "WouldBlock"
    };
    assert_eq!(
        out,
        format!(
            "peer true\nzero Err(InvalidInput)\nwaited Err({waited})\nreply pong\n\
             ip Err(PermissionDenied)\nname Err(PermissionDenied)\n"
        )
    );
    assert_eq!(server.join().unwrap(), ("ping".to_owned(), 0));
    // Without `net`, it's refused before it runs.
    std::fs::write(
        d.join("Oxeon.toml"),
        "[sandbox]\nallow = [\"log\", \"args\", \"clock\"]\n",
    )
    .unwrap();
    let (ok, out, err) = run(&d, &["--", &port_text], "");
    assert!(!ok && out.is_empty(), "{out}");
    assert!(
        err.contains("`net`, which it needs for `std::net`"),
        "{err}"
    );
    // `--net-connect` grants it too.
    let (ok, out, err) = run(&d, &["--net-connect", "localhost:1", "--", "1"], "");
    assert!(!ok, "{out}");
    assert!(err.contains("Connection refused"), "{err}");
}

/// Reading a file goes straight into the program's buffer, without copying
/// byte by byte: `read_to_end` reads into the list's own room. 1 MB, read
/// twice, in a million fuel (`read_to_end` alone took about 185 million).
#[test]
fn reading_takes_little_fuel() {
    let d = dir(
        "read",
        Some("[sandbox]\nfuel = 1_000_000\nallow = [\"log\"]\nfs = { read = [\"data\"] }\n"),
    );
    std::fs::create_dir_all(d.join("data")).unwrap();
    std::fs::write(d.join("data/big.txt"), "x".repeat(999_999) + "\n").unwrap();
    std::fs::write(
        d.join("os.ox"),
        "use std::io::Read;\nfn main() {\n    let mut bytes = Vec::new();\n    let n = std::fs::File::open(\"data/big.txt\").unwrap().read_to_end(&mut bytes).unwrap();\n    let mut f = std::fs::File::open(\"data/big.txt\").unwrap();\n    let mut buf = [0u8; 4096];\n    let mut total = 0;\n    loop {\n        let k = f.read(&mut buf).unwrap();\n        if k == 0 { break; }\n        total += k;\n    }\n    println!(\"{n} {} {} {total}\", bytes.len(), bytes[999_999] as char);\n}\n",
    )
    .unwrap();
    let (ok, out, err) = run(&d, &[], "");
    assert!(ok, "{err}");
    assert_eq!(out, "1000000 1000000 \n 1000000\n");
}

const LISTEN: &str = r#"use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
fn main() {
    println!("{:?}", TcpListener::bind("0.0.0.0:80").map_err(|e| e.kind()));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    println!("port {}", addr.port());
    for stream in listener.incoming() {
        let mut stream = stream.unwrap();
        let mut line = String::new();
        BufReader::new(&mut stream).read_line(&mut line).unwrap();
        writeln!(stream, "echo {}", line.trim()).unwrap();
        println!("served {}", line.trim());
        if line.trim() == "last" {
            break;
        }
    }
}
"#;

/// A program listens where its sandbox lists (`127.0.0.1`, any port) and
/// serves connections as Rust's `TcpListener` does; elsewhere is
/// `PermissionDenied`, and without a `listen` grant it's refused at load.
#[test]
fn listening_where_the_sandbox_allows() {
    use std::io::{BufRead, BufReader, Read};
    let d = dir(
        "listen",
        Some("[sandbox]\nallow = [\"log\"]\nnet = { listen = [\"127.0.0.1:*\"] }\n"),
    );
    std::fs::write(d.join("os.ox"), LISTEN).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .arg("run")
        .arg(d.join("os.ox"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("oxeon runs");
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    assert_eq!(line, "Err(PermissionDenied)\n");
    line.clear();
    out.read_line(&mut line).unwrap();
    let port: u16 = line
        .trim()
        .strip_prefix("port ")
        .expect(&line)
        .parse()
        .unwrap();
    for word in ["first", "last"] {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(format!("{word}\n").as_bytes()).unwrap();
        let mut reply = String::new();
        s.read_to_string(&mut reply).unwrap();
        assert_eq!(reply, format!("echo {word}\n"));
    }
    let mut rest = String::new();
    out.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "served first\nserved last\n");
    assert!(child.wait().unwrap().success());
    // Connecting isn't listening.
    std::fs::write(
        d.join("Oxeon.toml"),
        "[sandbox]\nallow = [\"log\"]\nnet = { connect = [\"127.0.0.1:*\"] }\n",
    )
    .unwrap();
    let (ok, _, err) = run(&d, &[], "");
    assert!(!ok);
    assert!(err.contains("a `listen` grant"), "{err}");
}

const UDP: &str = r#"use std::net::{SocketAddr, UdpSocket};
use std::thread;
use std::time::Duration;

fn main() {
    let a = UdpSocket::bind("127.0.0.1:0").unwrap();
    let b = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
    let a_addr = a.local_addr().unwrap();
    let b_addr = b.local_addr().unwrap();
    println!("bound {} {} {}", a_addr.ip(), a_addr.port() != 0, a_addr != b_addr);
    println!("unconnected {:?}", a.peer_addr().map_err(|e| e.kind()));

    let sent = a.send_to(b"hello there", b_addr).unwrap();
    let mut buf = [0u8; 64];
    let (n, from) = b.peek_from(&mut buf).unwrap();
    println!("peeked {} {:?} {}", n, String::from_utf8_lossy(&buf[..n]), from == a_addr);
    let mut small = [0u8; 5];
    match b.recv_from(&mut small) {
        Ok((n, from)) => println!("sent {} got {} {:?} {}", sent, n, String::from_utf8_lossy(&small[..n]), from == a_addr),
        // Windows fills the buffer and gives an error.
        Err(_) => println!("sent {} cut {:?}", sent, String::from_utf8_lossy(&small)),
    }

    b.send_to(b"back", format!("127.0.0.1:{}", a_addr.port())).unwrap();
    let (n, _) = a.recv_from(&mut buf).unwrap();
    println!("reply {:?}", String::from_utf8_lossy(&buf[..n]));

    a.connect(b_addr).unwrap();
    println!("peer {}", a.peer_addr().unwrap() == b_addr);
    a.send(b"connected").unwrap();
    let n = b.recv(&mut buf).unwrap();
    println!("recv {:?}", String::from_utf8_lossy(&buf[..n]));
    b.send_to(b"to a", a_addr).unwrap();
    let n = a.peek(&mut buf).unwrap();
    let m = a.recv(&mut buf).unwrap();
    println!("peek {} recv {} {:?}", n, m, String::from_utf8_lossy(&buf[..m]));

    println!("timeout {:?}", a.read_timeout().unwrap());
    println!("zero {:?}", a.set_read_timeout(Some(Duration::ZERO)).map_err(|e| e.kind()));
    a.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
    println!("timeout {:?}", a.read_timeout().unwrap());
    let waited = a.recv(&mut buf).map_err(|e| e.kind());
    println!("waited {:?}", waited);
    a.set_read_timeout(None).unwrap();
    a.set_nonblocking(true).unwrap();
    println!("nonblocking {:?}", a.recv(&mut buf).map_err(|e| e.kind()));
    a.set_nonblocking(false).unwrap();

    a.set_ttl(42).unwrap();
    a.set_broadcast(true).unwrap();
    println!("ttl {} broadcast {}", a.ttl().unwrap(), a.broadcast().unwrap());

    // An echo server on a thread of its own, answering whoever writes.
    let server = UdpSocket::bind("127.0.0.1:0").unwrap();
    let server_addr = server.local_addr().unwrap();
    let echo = thread::spawn(move || {
        let mut buf = [0u8; 256];
        let mut served = 0;
        loop {
            let (n, from) = server.recv_from(&mut buf).unwrap();
            if &buf[..n] == b"stop" {
                return served;
            }
            let mut reply = b"echo ".to_vec();
            reply.extend_from_slice(&buf[..n]);
            server.send_to(&reply, from).unwrap();
            served += 1;
        }
    });
    let client = UdpSocket::bind("127.0.0.1:0").unwrap();
    let reader = client.try_clone().unwrap();
    client.connect(server_addr).unwrap();
    for word in ["one", "two", "three"] {
        client.send(word.as_bytes()).unwrap();
        let n = reader.recv(&mut buf).unwrap();
        println!("{}", String::from_utf8_lossy(&buf[..n]));
    }
    client.send(b"stop").unwrap();
    println!("served {}", echo.join().unwrap());
    let any: SocketAddr = "0.0.0.0:0".parse().unwrap();
    println!("{}", any);
}
"#;

/// What `UDP` prints, as rustc's build prints it.
fn udp_expected() -> String {
    // A receive that times out is `WouldBlock` on Unix and `TimedOut` on
    // Windows, as Rust's `set_read_timeout` documents.
    let waited = if cfg!(windows) {
        "TimedOut"
    } else {
        "WouldBlock"
    };
    // A datagram longer than the buffer: cut to it, and on Windows an
    // error too, as Rust's `recv_from` documents.
    let cut = if cfg!(windows) {
        "cut \"hello\""
    } else {
        "got 5 \"hello\" true"
    };
    format!(
        "bound 127.0.0.1 true true\n\
         unconnected Err(NotConnected)\n\
         peeked 11 \"hello there\" true\n\
         sent 11 {cut}\n\
         reply \"back\"\n\
         peer true\n\
         recv \"connected\"\n\
         peek 4 recv 4 \"to a\"\n\
         timeout None\n\
         zero Err(InvalidInput)\n\
         timeout Some(50ms)\n\
         waited Err({waited})\n\
         nonblocking Err(WouldBlock)\n\
         ttl 42 broadcast true\n\
         echo one\n\
         echo two\n\
         echo three\n\
         served 3\n\
         0.0.0.0:0\n"
    )
}

/// `std::net::UdpSocket` as Rust's: datagrams sent and received, peeked
/// and cut to the buffer, a connected socket, timeouts, not blocking, its
/// options, a clone, and an echo server on a thread of its own.
#[test]
fn udp_as_rust() {
    let d = dir(
        "udp",
        Some(
            "[sandbox]\nallow = [\"log\"]\nthreads = 1\n\
             net = { listen = [\"127.0.0.1:*\"], connect = [\"127.0.0.1:*\"] }\n",
        ),
    );
    std::fs::write(d.join("os.ox"), UDP).unwrap();
    let (ok, out, err) = run(&d, &[], "");
    assert!(ok, "{err}");
    assert_eq!(out, udp_expected());
    // Built by rustc, it prints the same.
    #[cfg(unix)]
    {
        let exe = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("udp");
        let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_owned());
        let status = Command::new(&rustc)
            .args(["--edition", "2021", "-o"])
            .arg(&exe)
            .arg(d.join("os.ox"))
            .status()
            .expect("rustc runs");
        assert!(status.success(), "rustc failed on `udp`");
        let native = Command::new(&exe).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&native.stdout), udp_expected());
    }
}

const UDP_SERVER: &str = r#"use std::net::UdpSocket;
fn main() {
    println!("{:?}", UdpSocket::bind("0.0.0.0:0").map_err(|e| e.kind()));
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let other = UdpSocket::bind("127.0.0.1:0").unwrap();
    let to_other = socket.send_to(b"hi", other.local_addr().unwrap());
    println!("{:?}", to_other.map_err(|e| e.kind()));
    println!("{:?}", socket.send_to(b"hi", "example.com:53").map_err(|e| e.kind()));
    println!("port {}", socket.local_addr().unwrap().port());
    let mut buf = [0u8; 64];
    let (n, from) = socket.recv_from(&mut buf).unwrap();
    let mut reply = b"echo ".to_vec();
    reply.extend_from_slice(&buf[..n]);
    socket.send_to(&reply, from).unwrap();
    socket.connect(from).unwrap();
    socket.send(b"connected").unwrap();
    println!("served {}", String::from_utf8_lossy(&buf[..n]));
}
"#;

/// A UDP socket binds where the sandbox's `listen` lists and answers
/// whoever sends to it, without a `connect` grant; sending anywhere else
/// is `PermissionDenied`, before any name is looked up, and without a
/// `listen` grant it's refused at load.
#[test]
fn udp_where_the_sandbox_allows() {
    use std::io::{BufRead, BufReader, Read};
    let d = dir(
        "udp-listen",
        Some("[sandbox]\nallow = [\"log\"]\nnet = { listen = [\"127.0.0.1:*\"] }\n"),
    );
    std::fs::write(d.join("os.ox"), UDP_SERVER).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_oxeon"))
        .arg("run")
        .arg(d.join("os.ox"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("oxeon runs");
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut lines = Vec::new();
    let port: u16 = loop {
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        if let Some(port) = line.trim().strip_prefix("port ") {
            break port.parse().unwrap();
        }
        assert!(!line.is_empty(), "{lines:?}");
        lines.push(line);
    };
    assert_eq!(
        lines.concat(),
        "Err(PermissionDenied)\nErr(PermissionDenied)\nErr(PermissionDenied)\n"
    );
    let me = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    me.send_to(b"ping", ("127.0.0.1", port)).unwrap();
    let mut buf = [0u8; 64];
    let (n, from) = me.recv_from(&mut buf).unwrap();
    assert_eq!((&buf[..n], from.port()), (&b"echo ping"[..], port));
    let (n, _) = me.recv_from(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"connected");
    let mut rest = String::new();
    out.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "served ping\n");
    assert!(child.wait().unwrap().success());
    // Sending isn't binding.
    std::fs::write(
        d.join("Oxeon.toml"),
        "[sandbox]\nallow = [\"log\"]\nnet = { connect = [\"127.0.0.1:*\"] }\n",
    )
    .unwrap();
    let (ok, _, err) = run(&d, &[], "");
    assert!(!ok);
    assert!(
        err.contains("`std::net::UdpSocket::bind` (a `listen` grant)"),
        "{err}"
    );
}
