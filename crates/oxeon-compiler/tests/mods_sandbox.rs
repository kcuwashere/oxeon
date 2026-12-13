//! Mods don't reach the operating system (docs/STD.md, "Keeping mods
//! sandboxed"): compiled for a mod (`Target::Mod`), naming `std::fs`,
//! `std::env`, `std::net`, `std::thread`, `std::process`, standard input
//! and output or the clocks is an error where it's named. Programs keep
//! them.

use oxeon_compiler::{Options, Reach, Target};

fn errors(src: &str, target: Target) -> Vec<String> {
    let options = Options {
        target,
        ..Options::default()
    };
    match oxeon_compiler::compile_with_options(src, "", &options) {
        Ok(_) => Vec::new(),
        Err(e) => e
            .into_iter()
            .map(|d| {
                let at = &src[d.span.start as usize..d.span.end as usize];
                format!("{} [{at}]", d.message)
            })
            .collect(),
    }
}

/// Each part of the operating system, refused to a mod where it's first
/// named, and kept for a program.
#[test]
fn mods_are_refused_the_operating_system() {
    let refused = |item: &str| {
        format!(
            "`std::{item}` isn't available to mods: they reach the game only through its systems"
        )
    };
    for (src, item, at) in [
        (
            "use std::fs;\npub fn f() -> usize { fs::read_to_string(\"a\").map(|s| s.len()).unwrap_or(0) }",
            "fs",
            "fs",
        ),
        (
            "pub fn f() -> usize { std::env::args().count() }",
            "env",
            "env",
        ),
        (
            "pub fn f() -> bool { std::net::TcpStream::connect(\"a:1\").is_ok() }",
            "net",
            "net",
        ),
        (
            "pub fn f() { std::thread::sleep(std::time::Duration::from_millis(1)); }",
            "thread",
            "thread",
        ),
        (
            "pub fn f() { std::process::exit(1); }",
            "process",
            "process",
        ),
        (
            "pub fn f() -> bool { std::process::Command::new(\"git\").status().is_ok() }",
            "process",
            "process",
        ),
        (
            "pub fn f() -> usize { let mut s = String::new(); std::io::stdin().read_line(&mut s).unwrap_or(0) }",
            "io::stdin",
            "stdin",
        ),
        (
            "use std::io::Write;\npub fn f() { std::io::stdout().write_all(b\"x\").unwrap(); }",
            "io::stdout",
            "stdout",
        ),
        (
            "use std::time::{Duration, Instant};\npub fn f() -> u128 { let t = Instant::now(); (t.elapsed() + Duration::from_millis(1)).as_millis() }",
            "time::Instant",
            "Instant",
        ),
        (
            "pub fn f() -> bool { std::path::Path::new(\"a\").exists() }",
            "path::Path::exists",
            "exists",
        ),
    ] {
        assert_eq!(
            errors(src, Target::Mod),
            [format!("{} [{at}]", refused(item))],
            "{src}"
        );
        assert_eq!(errors(src, Target::Program), Vec::<String>::new(), "{src}");
    }
}

/// TLS (`native_tls`, a crate Oxeon has built in) is the network too.
#[test]
fn mods_are_refused_tls() {
    let src = "pub fn f() -> bool { native_tls::TlsConnector::new().is_ok() }";
    assert_eq!(
        errors(src, Target::Mod),
        [
            "`native_tls` isn't available to mods: they reach the game only through its systems [native_tls]"
        ]
    );
    assert_eq!(errors(src, Target::Program), Vec::<String>::new());
}

/// The terminal (`crossterm`, built in) is the operating system too.
#[test]
fn mods_are_refused_the_terminal() {
    let src = "pub fn f() -> bool { crossterm::terminal::enable_raw_mode().is_ok() }";
    assert_eq!(
        errors(src, Target::Mod),
        [
            "`crossterm` isn't available to mods: they reach the game only through its systems [crossterm]"
        ]
    );
    assert_eq!(errors(src, Target::Program), Vec::<String>::new());
    let program = oxeon_compiler::compile(src).expect("compiles as a program");
    let imports = oxeon_compiler::sandbox::os_imports(&program.wasm);
    assert!(
        imports.contains(&"oxeon_term::raw".to_owned()),
        "{imports:?}"
    );
    assert!(oxeon_compiler::sandbox::refuse_os_imports(&program.wasm).is_some());
}

/// What isn't the operating system stays: `println!` (the game's log),
/// `Duration`, `Path` as text, `std::io`'s traits, and a mod's own module
/// named like one of `std`'s.
#[test]
fn mods_keep_the_rest_of_std() {
    for src in [
        "pub fn f() { println!(\"hi\"); eprintln!(\"there\"); }",
        "pub fn f() -> u128 { std::time::Duration::from_secs(2).as_millis() }",
        "pub fn f() -> usize { std::path::Path::new(\"a/b\").join(\"c\").to_str().unwrap().len() }",
        "use std::io::Write;\npub fn f() -> usize { let mut v: Vec<u8> = Vec::new(); v.write_all(b\"ab\").unwrap(); v.len() }",
        "mod fs { pub fn read() -> u8 { 1 } }\npub fn f() -> u8 { fs::read() }",
    ] {
        assert_eq!(errors(src, Target::Mod), Vec::<String>::new(), "{src}");
    }
}

/// The backstop: a module that imports the operating system, compiled for
/// a program, is one a mod can't be.
#[test]
fn os_imports_are_found() {
    let program = oxeon_compiler::compile("pub fn f() -> usize { std::env::args().count() }")
        .expect("compiles as a program");
    let imports = oxeon_compiler::sandbox::os_imports(&program.wasm);
    assert!(
        imports.contains(&"wasi_snapshot_preview1::args_get".to_owned()),
        "{imports:?}"
    );
    assert!(oxeon_compiler::sandbox::refuse_os_imports(&program.wasm).is_some());
    let runs = oxeon_compiler::compile(
        "pub fn f() -> bool { std::process::Command::new(\"git\").status().is_ok() }",
    )
    .expect("compiles as a program");
    assert!(
        oxeon_compiler::sandbox::os_imports(&runs.wasm)
            .contains(&"oxeon_process::spawn".to_owned())
    );
    let game = oxeon_compiler::compile("pub fn f() -> u32 { 1 }").unwrap();
    assert!(oxeon_compiler::sandbox::os_imports(&game.wasm).is_empty());
}

/// An editor plugin's machine grants (`Options::reach`): what it's granted
/// compiles, its imports included; the rest of the operating system stays
/// refused, each part where it's named.
#[test]
fn a_mod_reaches_only_what_it_was_granted() {
    let compile = |src: &str, reach: Reach| {
        let options = Options {
            target: Target::Mod,
            reach,
            ..Options::default()
        };
        oxeon_compiler::compile_with_options(src, "", &options).map_err(|e| {
            e.into_iter()
                .map(|d| d.message)
                .collect::<Vec<_>>()
                .join("\n")
        })
    };
    let fs = "pub fn f() -> usize { std::fs::read_to_string(\"a\").map(|s| s.len()).unwrap_or(0) }";
    let net = "pub fn f() -> bool { std::net::TcpStream::connect(\"a:1\").is_ok() }";
    let process = "pub fn f() -> bool { std::process::Command::new(\"git\").status().is_ok() }";
    // TLS wraps a connection: `net` lets a plugin name `native_tls` too.
    let tls = "pub fn f() -> bool { match std::net::TcpStream::connect(\"a:1\") { Ok(s) => native_tls::TlsConnector::new().unwrap().connect(\"a\", s).is_ok(), Err(_) => false } }";
    let all = Reach {
        fs: true,
        net: true,
        process: true,
    };
    for (src, reach) in [
        (
            fs,
            Reach {
                fs: true,
                ..Reach::default()
            },
        ),
        (
            net,
            Reach {
                net: true,
                ..Reach::default()
            },
        ),
        (
            process,
            Reach {
                process: true,
                ..Reach::default()
            },
        ),
        (
            tls,
            Reach {
                net: true,
                ..Reach::default()
            },
        ),
    ] {
        let compiled = compile(src, reach).unwrap_or_else(|e| panic!("{src}: {e}"));
        assert!(
            !oxeon_compiler::sandbox::os_imports(&compiled.wasm).is_empty(),
            "{src}"
        );
        // Granted something else, it's refused.
        let other = Reach {
            fs: !reach.fs,
            net: !reach.net,
            process: !reach.process,
        };
        let Err(e) = compile(src, other) else {
            panic!("{src}: compiled")
        };
        assert!(e.contains("isn't available to mods"), "{src}: {e}");
    }
    for src in [
        "pub fn f() -> usize { std::env::args().count() }",
        "pub fn f() { std::thread::sleep(std::time::Duration::from_millis(1)); }",
        "pub fn f() -> bool { std::time::Instant::now().elapsed().as_secs() > 1 }",
        "pub fn f() { let mut s = String::new(); let _ = std::io::stdin().read_line(&mut s); }",
    ] {
        let Err(e) = compile(src, all) else {
            panic!("{src}: compiled")
        };
        assert!(e.contains("isn't available to mods"), "{src}: {e}");
    }
}
