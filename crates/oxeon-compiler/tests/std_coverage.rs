//! How much of Rust's standard library Oxeon has, as everyday uses of it
//! (`std_survey.tsv`, from docs/STD.md): each one marked `ok` must compile
//! and run, and each one marked `missing` must not, so the table on the
//! standard library page (generated from the file) is never out of date.
//! When a change makes a `missing` use work, mark it `ok`.

use oxeon_runtime::{Runtime, RuntimeConfig};

/// One use: its area, whether it works, the items it needs at the top of
/// the file, and the body of `main`.
struct Use<'a> {
    line: usize,
    area: &'a str,
    ok: bool,
    items: &'a str,
    body: &'a str,
}

fn survey() -> Vec<Use<'static>> {
    include_str!("std_survey.tsv")
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.is_empty() && !l.starts_with('#'))
        .map(|(i, l)| {
            let fields: Vec<&str> = l.split('\t').collect();
            let [area, status, items, body] = fields[..] else {
                panic!("std_survey.tsv:{}: expected 4 tab-separated fields", i + 1);
            };
            assert!(
                matches!(status, "ok" | "missing"),
                "std_survey.tsv:{}: status `{status}`",
                i + 1
            );
            Use {
                line: i + 1,
                area,
                ok: status == "ok",
                items,
                body,
            }
        })
        .collect()
}

/// Whether the use compiles with nothing left out, and its `main` runs.
fn works(runtime: &Runtime, u: &Use) -> Result<(), String> {
    let source = format!("{}\nfn main() {{\n    {}\n}}\n", u.items, u.body);
    let compiled = oxeon_compiler::compile(&source).map_err(|errors| {
        errors
            .first()
            .map_or_else(String::new, |e| e.message.clone())
    })?;
    if let Some(note) = compiled
        .warnings
        .iter()
        .find(|w| w.severity == oxeon_diagnostics::Severity::Note)
    {
        return Err(note.message.clone());
    }
    // A use of threads, sockets, processes or the clock runs as a program,
    // with a grant for them (a mod can't start threads, reach the network,
    // run programs or read the clock). The program it may run is `rustc`,
    // which is wherever the tests are: granted by its path in the toolchain
    // (children are found only in the system's folders, and get none of
    // rustup's variables).
    let mut instance = if u.body.contains("thread::")
        || u.body.contains("Instant::")
        || u.items.contains("std::net::UdpSocket")
        || u.items.contains("std::process::")
    {
        let loopback = vec!["127.0.0.1:*".to_owned()];
        let grants = oxeon_runtime::OsGrants {
            threads: 4,
            clock: true,
            connect: loopback.clone(),
            listen: loopback,
            process: vec![oxeon_runtime::ProcessGrant {
                name: "rustc".to_owned(),
                path: Some(rustc_path().to_owned()),
            }],
            ..Default::default()
        };
        let module = runtime
            .load_program(&compiled.wasm, &grants)
            .map_err(|e| e.to_string())?;
        runtime
            .instantiate_program(&module, &grants)
            .map_err(|e| e.to_string())?
    } else {
        let module = runtime.load(&compiled.wasm).map_err(|e| e.to_string())?;
        runtime.instantiate(&module).map_err(|e| e.to_string())?
    };
    instance
        .call("main", &[])
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Where the toolchain's `rustc` is, not rustup's proxy for it.
fn rustc_path() -> &'static std::path::Path {
    static PATH: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        let out = std::process::Command::new("rustc")
            .args(["--print", "sysroot"])
            .output()
            .expect("rustc runs");
        let sysroot = String::from_utf8(out.stdout).expect("a sysroot");
        std::path::Path::new(sysroot.trim())
            .join("bin")
            .join(format!("rustc{}", std::env::consts::EXE_SUFFIX))
    })
}

#[test]
fn the_survey_says_what_works() {
    let survey = survey();
    // The uses several at once, each thread with a runtime of its own.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    let mut wrong: Vec<(usize, String)> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                s.spawn(|| {
                    let runtime = Runtime::new(RuntimeConfig::default()).unwrap();
                    let mut wrong = Vec::new();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(u) = survey.get(i) else {
                            return wrong;
                        };
                        match (u.ok, works(&runtime, u)) {
                            (true, Err(why)) => wrong.push((
                                i,
                                format!(
                                    "std_survey.tsv:{} ({}) is marked ok but fails: {why}\n    {}",
                                    u.line, u.area, u.body
                                ),
                            )),
                            (false, Ok(())) => wrong.push((
                                i,
                                format!(
                                    "std_survey.tsv:{} ({}) works now: mark it `ok`\n    {}",
                                    u.line, u.area, u.body
                                ),
                            )),
                            _ => {}
                        }
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap())
            .collect()
    });
    wrong.sort_by_key(|(i, _)| *i);
    let wrong: Vec<String> = wrong.into_iter().map(|(_, w)| w).collect();
    assert!(wrong.is_empty(), "\n{}\n", wrong.join("\n"));
    let ok = survey.iter().filter(|u| u.ok).count();
    eprintln!("std coverage: {ok} of {} uses work", survey.len());
}
