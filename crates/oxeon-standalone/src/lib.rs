//! Standalone programs: `oxeon build` appends a compiled program to a
//! runner, `oxeon-standalone` (this crate's binary, without the compiler),
//! or to a copy of `oxeon` when there's none. When it starts, it finds the
//! program at its end and runs it in the sandbox.
//!
//! The end of the file:
//!
//! ```text
//! .. the runner ..
//! payload: the oxeon that built it and the platform its code is for, the
//!          module, its code compiled ahead of time, then the metadata
//!          (name, sandbox, log sites, grants, frames), then the files
//!          bundled with it; a game's, last, its window and assets
//! trailer: payload length (u64 LE), format version (u32 LE), MAGIC (8 bytes)
//! ```

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::ExitCode;

use std::sync::Arc;

pub mod game;
pub mod harness;

pub use oxeon_host;
// For `oxeon-game`, whose games carry grants.
use oxeon_host::Extension;
pub use oxeon_runtime;
use oxeon_runtime::{Capabilities, LoadedModule, OsGrants, Runtime, RuntimeConfig, RuntimeError};
use oxeon_syntax::format::{Level, Piece, Site};

const MAGIC: &[u8; 8] = b"OXEONRUN";
/// The payload's format. 3: the code compiled ahead of time, after the
/// module. 4: first, the version of oxeon that built it and the platform.
/// 5: last, its `[run]` frames. 6: where it can connect, after its
/// directories. 7: where it can listen, after that. 8: how many threads it
/// may start, after that. 9: last, the files bundled with it. 10: last,
/// the host extensions it's granted, then those it was compiled with, then
/// a test executable's tests. 11: last, a game's window and assets (it
/// runs on `oxeon-game`). 12: after a game's assets, the shared names of
/// its dependencies.
pub const VERSION: u32 = 12;
const TRAILER: u64 = 8 + 4 + 8;

/// What a runner says it is, in its file: `oxeon build` reads it without
/// running it (it may be for another platform). Its format number is
/// [`VERSION`] (a test checks), and its platform is [`platform`]'s.
pub const MARKER: &str = concat!(
    "OXEON-STANDALONE-RUNNER v",
    env!("CARGO_PKG_VERSION"),
    " format 12 for ",
    env!("OXEON_RUNNER_PLATFORM"),
    "\n"
);

/// What a runner's [`MARKER`] says.
#[derive(Debug, Clone, PartialEq)]
pub struct RunnerMarker {
    /// The version of `oxeon-standalone`.
    pub version: String,
    /// The payload format it reads ([`VERSION`]).
    pub format: u32,
    /// The platform it runs on (`x86_64-linux`); `None` for a runner
    /// older than 0.0.15, which didn't say.
    pub platform: Option<String>,
}

/// What the runner whose file is `bytes` says it is, if it is one.
pub fn runner_marker(bytes: &[u8]) -> Option<RunnerMarker> {
    // Made here, so that only a runner's file has the whole marker.
    marker_in(bytes, &["OXEON-STANDALONE", "-RUNNER v"].concat())
}

/// The marker that starts with `needle` in `bytes`, if there's one.
fn marker_in(bytes: &[u8], needle: &str) -> Option<RunnerMarker> {
    let at = bytes
        .windows(needle.len())
        .position(|w| w == needle.as_bytes())?
        + needle.len();
    let rest = &bytes[at..bytes.len().min(at + 96)];
    let line = std::str::from_utf8(&rest[..rest.iter().position(|b| *b == b'\n')?]).ok()?;
    let (version, rest) = line.split_once(" format ")?;
    let (format, platform) = match rest.split_once(" for ") {
        Some((format, platform)) => (format, Some(platform.to_owned())),
        None => (rest, None),
    };
    Some(RunnerMarker {
        version: version.to_owned(),
        format: format.parse().ok()?,
        platform,
    })
}

/// What starts the line in a runner's file that lists its host extensions
/// (docs/PROGRAMS.md, section 7): `OXEON-RUNNER-EXTENSIONS sqlite 0.1.0,
/// test 0.2.0`. A runner built with extensions has it, and `oxeon inspect`
/// reads it as it reads the [`MARKER`].
const EXTENSIONS_TAG: [&str; 2] = ["OXEON-RUNNER", "-EXTENSIONS "];

/// The line that lists `extensions` (by name and version) in a runner's
/// file, given to [`main_with`].
pub fn extensions_line(extensions: &[(String, String)]) -> String {
    let list: Vec<String> = extensions
        .iter()
        .map(|(name, version)| format!("{name} {version}"))
        .collect();
    format!("{}{}\n", EXTENSIONS_TAG.concat(), list.join(", "))
}

/// The host extensions, by name and version, that the line in the runner
/// whose file is `bytes` lists ([`extensions_line`]); `None` without one.
pub fn runner_extensions(bytes: &[u8]) -> Option<Vec<(String, String)>> {
    // Made here, so that only a runner's file has the whole tag.
    let needle = EXTENSIONS_TAG.concat();
    let at = bytes
        .windows(needle.len())
        .position(|w| w == needle.as_bytes())?
        + needle.len();
    let rest = &bytes[at..bytes.len().min(at + 4096)];
    let line = std::str::from_utf8(&rest[..rest.iter().position(|b| *b == b'\n')?]).ok()?;
    if line.is_empty() {
        return Some(Vec::new());
    }
    line.split(", ")
        .map(|e| {
            let (name, version) = e.split_once(' ')?;
            Some((name.to_owned(), version.to_owned()))
        })
        .collect()
}

/// The platforms `oxeon build --target` builds for, by target triple, with
/// each one's [`platform`] name.
pub const TARGETS: &[(&str, &str)] = &[
    ("x86_64-unknown-linux-gnu", "x86_64-linux"),
    ("aarch64-unknown-linux-gnu", "aarch64-linux"),
    ("x86_64-apple-darwin", "x86_64-macos"),
    ("aarch64-apple-darwin", "aarch64-macos"),
    ("x86_64-pc-windows-msvc", "x86_64-windows"),
];

/// A program to embed or run.
#[derive(Debug, Clone, PartialEq)]
pub struct Payload {
    /// The version of oxeon that built it.
    pub built_by: String,
    /// The platform its code was compiled for ([`platform`]).
    pub platform: String,
    pub name: String,
    pub wasm: Vec<u8>,
    /// `wasm` compiled ahead of time (`Runtime::precompile`), or empty.
    pub code: Vec<u8>,
    pub config: RuntimeConfig,
    pub log_sites: Vec<Site>,
    /// What it may reach of the operating system, by name.
    pub grants: ProgramGrants,
    /// Its `[run]`: a function called frame after frame, instead of `main`
    /// once.
    pub frames: Option<Frames>,
    /// The files bundled with it (`[package] include`).
    pub bundle: Bundle,
    /// The host extensions it was compiled with, by name and version: its
    /// runner must have each, at that version.
    pub extensions: Vec<(String, String)>,
    /// Its tests, for a test executable (as `cargo test` builds a test
    /// binary): it runs them instead of `main`, taking libtest's options.
    pub tests: Option<TestSuite>,
    /// A game's window and assets: it runs on `oxeon-game`, and `wasm` is
    /// its root module with its metadata.
    pub game: Option<GameInfo>,
}

/// What a game (a package with `[game]`) carries besides a program's.
#[derive(Debug, Clone, PartialEq)]
pub struct GameInfo {
    /// `[game]`'s: the window's title and size.
    pub title: String,
    pub width: u32,
    pub height: u32,
    /// The files of its `assets` folder, by their paths in it, which
    /// `AssetServer::load` reads.
    pub assets: Bundle,
    /// The names its dependencies' types are shared under
    /// (`common@0.1#9f3c..`), from `oxeon`'s compile: its module may use
    /// those, and no other (the module's own list isn't taken).
    pub shared: Vec<String>,
}

/// A test executable's tests: what they're from (`src/main.ox`), and each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestSuite {
    pub label: String,
    pub tests: Vec<harness::Test>,
}

/// Files bundled into a program (`[package] include`): each one's path from
/// the package's folder, with `/` between its parts, and its bytes. The
/// program reads them through `std::fs`, read-only, by those paths.
pub type Bundle = Vec<(String, Vec<u8>)>;

/// The files `include` names, from the package's folder `root`: a folder
/// (`assets`, or `assets/**`) with everything in it, or a file in a folder
/// (`data/words.txt`). Paths stay inside `root`, and each is in a folder:
/// the program sees each top folder as a directory of its own.
pub fn collect_bundle(root: &Path, include: &[String]) -> Result<Bundle, String> {
    let mut out: Bundle = Vec::new();
    for entry in include {
        let rel = entry
            .trim_end_matches("/**")
            .trim_end_matches('/')
            .trim_start_matches("./");
        let parts: Vec<&str> = rel.split('/').collect();
        if rel.is_empty()
            || rel.starts_with('/')
            || parts
                .iter()
                .any(|p| p.is_empty() || *p == "." || *p == "..")
            || rel.contains('\\')
            || rel.contains(':')
        {
            return Err(format!(
                "`include` names `{entry}`: give a path inside the package, like `assets` or `data/words.txt`"
            ));
        }
        let path = root.join(rel);
        let meta = std::fs::metadata(&path)
            .map_err(|e| format!("`include` names `{entry}`, which can't be read: {e}"))?;
        // Where it really is: a link (`assets -> ../elsewhere`) mustn't
        // bundle files from outside the package. (`walk` skips the links
        // inside a folder.)
        let real = |p: &Path| {
            std::fs::canonicalize(p)
                .map_err(|e| format!("`include` names `{entry}`, which can't be read: {e}"))
        };
        if !real(&path)?.starts_with(real(root)?) {
            return Err(format!(
                "`include` names `{entry}`, which is a link to outside the package: include files that are in it"
            ));
        }
        if meta.is_dir() {
            walk(&path, rel, &mut out)?;
        } else if parts.len() == 1 {
            return Err(format!(
                "`include` names `{entry}`, a file at the package's root: put it in a folder (`assets/{entry}`), which the program reads it from"
            ));
        } else {
            let bytes = std::fs::read(&path)
                .map_err(|e| format!("could not read `{}`: {e}", path.display()))?;
            out.push((rel.to_owned(), bytes));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out.dedup_by(|a, b| a.0 == b.0);
    Ok(out)
}

/// The files of a game's assets folder `folder` (`[game] assets`) in the
/// package's folder `root`, by their paths in it (`player.png`,
/// `sounds/hit.ogg`): none if there's no such folder. The folder is in the
/// package, and so is each file (links are skipped, as `include` skips
/// them).
pub fn collect_assets(root: &Path, folder: &str) -> Result<Bundle, String> {
    let rel = folder.trim_end_matches('/').trim_start_matches("./");
    let parts: Vec<&str> = rel.split('/').collect();
    if rel.is_empty()
        || rel.starts_with('/')
        || parts
            .iter()
            .any(|p| p.is_empty() || *p == "." || *p == "..")
        || rel.contains('\\')
        || rel.contains(':')
    {
        return Err(format!(
            "`[game] assets` is `{folder}`: give a folder inside the package, like `assets`"
        ));
    }
    let path = root.join(rel);
    if std::fs::symlink_metadata(&path).is_err() {
        return Ok(Vec::new());
    }
    let real = |p: &Path| {
        std::fs::canonicalize(p)
            .map_err(|e| format!("could not read the assets folder `{}`: {e}", path.display()))
    };
    if !real(&path)?.starts_with(real(root)?) {
        return Err(format!(
            "`[game] assets` is `{folder}`, a link to outside the package: put the game's assets in it"
        ));
    }
    if !std::fs::metadata(&path).is_ok_and(|m| m.is_dir()) {
        return Err(format!(
            "`[game] assets` is `{folder}`, which isn't a folder"
        ));
    }
    let mut out = Vec::new();
    walk(&path, rel, &mut out)?;
    let prefix = format!("{rel}/");
    let mut out: Bundle = out
        .into_iter()
        .map(|(p, bytes)| (p.strip_prefix(&prefix).unwrap_or(&p).to_owned(), bytes))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Every file under `dir` (whose path is `rel`), into `out`.
fn walk(dir: &Path, rel: &str, out: &mut Bundle) -> Result<(), String> {
    let read = |e: std::io::Error| format!("could not read `{}`: {e}", dir.display());
    let mut entries: Vec<std::fs::DirEntry> = std::fs::read_dir(dir)
        .map_err(read)?
        .collect::<Result<_, _>>()
        .map_err(read)?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let child = format!("{rel}/{name}");
        let kind = entry.file_type().map_err(read)?;
        if kind.is_dir() {
            walk(&path, &child, out)?;
        } else if kind.is_file() {
            let bytes = std::fs::read(&path)
                .map_err(|e| format!("could not read `{}`: {e}", path.display()))?;
            out.push((child, bytes));
        }
    }
    Ok(())
}

/// A program's bundled files, written to a folder of their own for the
/// run, which is removed when this is dropped.
#[derive(Debug)]
pub struct Extracted {
    dir: std::path::PathBuf,
    /// The top folders, which the program sees.
    folders: Vec<String>,
}

impl Extracted {
    /// Writes `bundle` to a new folder in the system's temporary folder:
    /// `None` if there's nothing to write.
    pub fn new(bundle: &Bundle) -> Result<Option<Extracted>, String> {
        if bundle.is_empty() {
            return Ok(None);
        }
        let failed = |e: std::io::Error| format!("could not unpack the program's files: {e}");
        let dir = new_private_dir().map_err(failed)?;
        let mut extracted = Extracted {
            dir,
            folders: Vec::new(),
        };
        for (path, bytes) in bundle {
            // (Paths were checked when it was built; a damaged one is
            // skipped rather than written outside the folder.)
            if path.contains(['\\', ':'])
                || path
                    .split('/')
                    .any(|p| p.is_empty() || p == "." || p == "..")
            {
                continue;
            }
            let to = extracted.dir.join(path);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent).map_err(failed)?;
            }
            std::fs::write(&to, bytes).map_err(failed)?;
            let top = path.split('/').next().unwrap_or(path).to_owned();
            if !extracted.folders.contains(&top) {
                extracted.folders.push(top);
            }
        }
        Ok(Some(extracted))
    }

    /// Adds its folders to `os`, read-only, where the program names them
    /// (`assets`). A folder the grants map already is an error: which one
    /// the program would read is unclear.
    pub fn grant(&self, os: &mut OsGrants) -> Result<(), String> {
        for folder in &self.folders {
            if os.dirs.iter().any(|d| d.guest == *folder) {
                return Err(format!(
                    "`{folder}` is both bundled (`[package] include`) and granted (`fs`): use one"
                ));
            }
            os.dirs.push(oxeon_runtime::DirGrant {
                host: self.dir.join(folder),
                guest: folder.clone(),
                write: false,
            });
        }
        Ok(())
    }
}

/// A new folder in the system's temporary folder that only this user can
/// open, made here (never one that was there already: another user could
/// have made it, or a link by its name).
fn new_private_dir() -> std::io::Result<std::path::PathBuf> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    let mut tries = 0u32;
    loop {
        let dir = std::env::temp_dir().join(format!(
            "oxeon-bundle-{}-{stamp}-{tries}",
            std::process::id()
        ));
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && tries < 100 => tries += 1,
            Err(e) => return Err(e),
        }
    }
}

impl Drop for Extracted {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A function called frame after frame (`[run]`, or `oxeon run --frames`
/// and `--fps`), as a game calls a system: each frame with the whole fuel
/// budget, and a fresh heap unless the program keeps its memory (unlimited
/// fuel, with the freeing allocator).
#[derive(Debug, Clone, PartialEq)]
pub struct Frames {
    pub function: String,
    /// The type of its last parameter, the frame number (`u32`, `i64`,
    /// ..), if it takes one.
    pub frame_param: Option<String>,
    /// Frames a second, or as fast as they run.
    pub fps: Option<f64>,
    /// How many frames, or until it's stopped.
    pub count: Option<u64>,
}

impl std::fmt::Display for Frames {
    /// `` `frame` 30 times a second, until it's stopped ``.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "`{}`", text(&self.function))?;
        match self.fps {
            Some(fps) => write!(f, " {fps} times a second")?,
            None => write!(f, " as often as it runs")?,
        }
        match self.count {
            Some(1) => write!(f, ", once"),
            Some(n) => write!(f, ", {n} times"),
            None => write!(f, ", until it's stopped"),
        }
    }
}

/// The integer types a frame number can be passed as.
pub const FRAME_TYPES: [&str; 10] = [
    "u8", "u16", "u32", "u64", "usize", "i8", "i16", "i32", "i64", "isize",
];

/// The frame number `n` as an argument of type `ty`, one of
/// [`FRAME_TYPES`].
fn frame_arg(n: u64, ty: &str) -> Result<oxeon_runtime::Value, String> {
    use oxeon_runtime::Value;
    let most = match ty {
        "u8" => u64::from(u8::MAX),
        "i8" => i8::MAX as u64,
        "u16" => u64::from(u16::MAX),
        "i16" => i16::MAX as u64,
        "u32" | "usize" => u64::from(u32::MAX),
        "i32" | "isize" => i32::MAX as u64,
        "i64" => i64::MAX as u64,
        "u64" => u64::MAX,
        _ => return Err(format!("a frame number can't be a `{ty}`")),
    };
    if n > most {
        return Err(format!("frame {n} doesn't fit in a `{ty}`"));
    }
    Ok(match ty {
        "u64" | "i64" => Value::I64(n as i64),
        _ => Value::I32(n as u32 as i32),
    })
}

/// What a frame loop ran: its frames, the most fuel one used, and whether
/// Ctrl-C stopped it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FramesRan {
    pub frames: u64,
    pub most_fuel: u64,
    pub interrupted: bool,
}

/// Calls `frames.function` (with `args`, then the frame number if it takes
/// one) frame after frame, at its rate, until it has run its count, Ctrl-C
/// stops it between frames, or a frame fails. `budget` is each frame's
/// fuel.
pub fn run_frames(
    instance: &mut oxeon_runtime::ModInstance,
    sites: &[Site],
    frames: &Frames,
    args: &[oxeon_runtime::Value],
    budget: u64,
) -> Result<FramesRan, Stop> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    // The heap starts where it started for the first frame (but a program
    // with the free-list allocator keeps its memory).
    let heap = if instance.keeps_heap() {
        None
    } else {
        instance.global_i32("oxeon_heap")
    };
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    // Without a handler (one is set already), Ctrl-C ends the process.
    let _ = ctrlc::set_handler(move || s.store(true, Ordering::SeqCst));
    let period = frames.fps.map(|fps| Duration::from_secs_f64(1.0 / fps));
    let start = Instant::now();
    let mut ran = FramesRan {
        frames: 0,
        most_fuel: 0,
        interrupted: false,
    };
    while frames.count.is_none_or(|n| ran.frames < n) {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let frame = ran.frames;
        if frame > 0 {
            instance.refuel().map_err(|e| e.to_string())?;
            if let Some(heap) = heap {
                instance.reset_heap(heap);
            }
        }
        let mut values = args.to_vec();
        if let Some(ty) = &frames.frame_param {
            values.push(frame_arg(frame, ty)?);
        }
        let results = instance.call(&frames.function, &values);
        ran.most_fuel = ran
            .most_fuel
            .max(budget.saturating_sub(instance.remaining_fuel()));
        let calls = instance.take_host_calls();
        outcome(results, &calls, sites).map_err(|stop| match stop {
            Stop::Failed(m) => Stop::Failed(format!("frame {frame}: {m}")),
            Stop::Panicked(m) => Stop::Panicked(format!("frame {frame}: {m}")),
            other => other,
        })?;
        ran.frames += 1;
        if let Some(period) = period {
            let due = start + period.mul_f64(ran.frames as f64);
            let now = Instant::now();
            if due > now && !stop.load(Ordering::SeqCst) {
                std::thread::sleep(due - now);
            }
        }
    }
    ran.interrupted = stop.load(Ordering::SeqCst);
    if ran.interrupted && std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        // Undo colors and a hidden cursor, which animations often leave.
        println!("\x1b[0m\x1b[?25h");
        let _ = std::io::Write::flush(&mut std::io::stdout());
    }
    Ok(ran)
}

/// This platform, as a payload names the one its code is for:
/// `x86_64-linux`, `aarch64-macos`, ...
pub fn platform() -> String {
    format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS)
}

/// Writes `payload` to `out`, after a copy of the runner `base` (whose
/// bytes, if it's a built program, lose their own payload). On Unix the
/// file is executable.
pub fn write(out: &Path, base: &Path, payload: &Payload) -> std::io::Result<()> {
    let mut bytes = std::fs::read(base)?;
    // A built program as the base would bring its payload too.
    if let Some(len) = payload_len(&bytes) {
        bytes.truncate(bytes.len() - (len + TRAILER) as usize);
    }
    let encoded = encode(payload);
    bytes.extend_from_slice(&encoded);
    bytes.extend_from_slice(&(encoded.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&VERSION.to_le_bytes());
    bytes.extend_from_slice(MAGIC);
    // Replace, rather than write into, a file that may be running.
    let _ = std::fs::remove_file(out);
    std::fs::write(out, &bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(out, std::fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(target_os = "macos")]
    resign(out);
    Ok(())
}

/// macOS refuses to run an arm64 executable whose signature doesn't match
/// its contents: sign it again (ad hoc), as the linker did.
#[cfg(target_os = "macos")]
fn resign(path: &Path) {
    let _ = std::process::Command::new("codesign")
        .args(["--force", "--sign", "-"])
        .arg(path)
        .output();
}

/// The payload length in `bytes`' trailer, if it has one.
fn payload_len(bytes: &[u8]) -> Option<u64> {
    let n = bytes.len();
    if (n as u64) < TRAILER || &bytes[n - 8..] != MAGIC {
        return None;
    }
    let len = u64::from_le_bytes(bytes[n - 20..n - 12].try_into().ok()?);
    (len + TRAILER <= n as u64).then_some(len)
}

/// The payload at the end of the file `path`, if it carries one: its
/// format and its bytes, or why they can't be read.
fn read_payload(path: &Path) -> Option<Result<(u32, Vec<u8>), String>> {
    let mut file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    if size < TRAILER {
        return None;
    }
    let mut trailer = [0u8; TRAILER as usize];
    file.seek(SeekFrom::End(-(TRAILER as i64))).ok()?;
    file.read_exact(&mut trailer).ok()?;
    if &trailer[12..] != MAGIC {
        return None;
    }
    let len = u64::from_le_bytes(trailer[..8].try_into().ok()?);
    let version = u32::from_le_bytes(trailer[8..12].try_into().ok()?);
    if len > size - TRAILER {
        return Some(Err(
            "the program embedded in this file is damaged".to_owned()
        ));
    }
    let mut bytes = vec![0u8; len as usize];
    if file.seek(SeekFrom::End(-((len + TRAILER) as i64))).is_err()
        || file.read_exact(&mut bytes).is_err()
    {
        return Some(Err(
            "could not read the program embedded in this file".to_owned()
        ));
    }
    Some(Ok((version, bytes)))
}

/// The program (or game) embedded in this executable, if it carries one.
pub fn embedded() -> Option<Result<Payload, String>> {
    embedded_in(&std::env::current_exe().ok()?)
}

/// The program embedded in the file `path`, if it carries one.
fn embedded_in(path: &Path) -> Option<Result<Payload, String>> {
    Some(read_payload(path)?.and_then(|(version, bytes)| {
        if version != VERSION {
            return Err(format!(
                "this program was built by another version of oxeon (format {version}, expected {VERSION})"
            ));
        }
        decode(&bytes, true)
            .map(|(payload, _)| payload)
            .ok_or_else(|| "the program embedded in this file is damaged".to_owned())
    }))
}

/// Whether `OXEON_INSPECT` asks a built program to say what it is instead
/// of running: set, and neither empty nor `0`.
fn inspect_requested() -> bool {
    std::env::var_os("OXEON_INSPECT").is_some_and(|v| !v.is_empty() && v != "0")
}

/// The stack programs run on: as `oxeon run` gives them, more than some
/// platforms' main threads have (Windows gives 1 MiB).
const STACK: usize = 64 << 20;

/// A runner's `main`: runs the program at the end of its file with the host
/// `extensions`, which `line` (from [`extensions_line`], kept in the file
/// for `oxeon inspect`) lists. `oxeon-standalone` is this with none, and a
/// runner `oxeon build` makes for a program's extensions (docs/PROGRAMS.md,
/// section 7) is this with them.
pub fn main_with(extensions: Vec<Arc<dyn Extension>>, line: &'static str) -> ExitCode {
    std::thread::Builder::new()
        .name("oxeon-standalone".to_owned())
        .stack_size(STACK)
        .spawn(move || runner_main(&extensions, line))
        .expect("a thread for the program")
        .join()
        .unwrap_or(ExitCode::FAILURE)
}

fn runner_main(extensions: &[Arc<dyn Extension>], line: &'static str) -> ExitCode {
    // The line says what the runner has: it must be true.
    let listed = if line.is_empty() {
        Some(Vec::new())
    } else {
        runner_extensions(line.as_bytes())
    };
    let has: Vec<(String, String)> = extensions
        .iter()
        .map(|e| (e.name().to_owned(), e.version().to_owned()))
        .collect();
    if listed.as_ref() != Some(&has) {
        eprintln!(
            "error: this runner's list of host extensions ({}) isn't the extensions it has ({})",
            line.trim_end(),
            extensions_line(&has).trim_end()
        );
        return ExitCode::from(2);
    }
    match start_with(load_precompiled, extensions) {
        Some(code) => code,
        None => {
            // What it is, for `oxeon build` (which reads this text from the
            // file) and for anyone who runs it by itself.
            eprint!("{MARKER}{line}");
            eprintln!(
                "This runs programs built by `oxeon build`, and has none: build one with `oxeon build`."
            );
            ExitCode::from(2)
        }
    }
}

/// Runs the program embedded in this executable, loading it with `load`,
/// or with `OXEON_INSPECT=1`, says what it is ([`inspect`]). `None` if this
/// executable carries no program.
pub fn start(load: Loader) -> Option<ExitCode> {
    start_with(load, &[])
}

/// [`start`], with host extensions.
pub fn start_with(load: Loader, extensions: &[Arc<dyn Extension>]) -> Option<ExitCode> {
    if let Some(code) = inspect_self() {
        return Some(code);
    }
    Some(run_with(embedded()?, load, extensions))
}

/// With `OXEON_INSPECT=1`, what this executable carries, said
/// ([`inspect`]): `None` if it isn't asked for, or if this executable
/// carries no program (`oxeon` itself goes on).
pub fn inspect_self() -> Option<ExitCode> {
    if !inspect_requested() {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    read_payload(&exe)?.ok();
    Some(match inspect(&exe) {
        Ok(inspection) => {
            print!("{inspection}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::from(2)
        }
    })
}

/// What an executable `oxeon build` made carries, read from its file
/// without running it or loading its code: [`inspect`] gives it, and its
/// `Display` is what `oxeon inspect` prints.
#[derive(Debug, Clone, PartialEq)]
pub struct Inspection {
    /// The `oxeon-standalone` it runs on, or `None` for a copy of `oxeon`.
    pub runner: Option<RunnerMarker>,
    /// The `oxeon-game` it runs on, for a game.
    pub game_runner: Option<RunnerMarker>,
    /// The host extensions its runner has, by name and version.
    pub runner_extensions: Vec<(String, String)>,
    /// Its program, without its module and code (`wasm` and `code` are
    /// empty), or the payload format it was built with if this version
    /// can't read that one. `None`: a runner by itself.
    pub program: Option<Result<Payload, u32>>,
    /// The sizes of the module, of its compiled code, and of the whole file.
    pub module_bytes: u64,
    pub code_bytes: u64,
    pub file_bytes: u64,
}

/// What the executable at `path` carries ([`Inspection`]), or why it isn't
/// one `oxeon build` made.
pub fn inspect(path: &Path) -> Result<Inspection, String> {
    let shown = path.display();
    let file_bytes = std::fs::metadata(path)
        .map_err(|e| format!("could not read `{shown}`: {e}"))?
        .len();
    let (program, payload_bytes, sizes) = match read_payload(path) {
        None => (None, 0, (0, 0)),
        Some(Err(message)) => return Err(format!("`{shown}`: {message}")),
        Some(Ok((version, bytes))) if version != VERSION => {
            (Some(Err(version)), bytes.len(), (0, 0))
        }
        Some(Ok((_, bytes))) => match decode(&bytes, false) {
            Some((payload, sizes)) => (Some(Ok(payload)), bytes.len(), sizes),
            None => {
                return Err(format!(
                    "`{shown}`: the program embedded in this file is damaged"
                ));
            }
        },
    };
    let mut bytes = std::fs::read(path).map_err(|e| format!("could not read `{shown}`: {e}"))?;
    // The runner is what's before the payload.
    if program.is_some() {
        bytes.truncate(bytes.len() - payload_bytes - TRAILER as usize);
    }
    let runner = runner_marker(&bytes);
    if program.is_none() && runner.is_none() && game::runner_marker(&bytes).is_none() {
        return Err(format!("`{shown}` isn't a program built by `oxeon build`"));
    }
    Ok(Inspection {
        runner_extensions: runner_extensions(&bytes).unwrap_or_default(),
        game_runner: game::runner_marker(&bytes),
        runner,
        program,
        module_bytes: sizes.0,
        code_bytes: sizes.1,
        file_bytes,
    })
}

impl std::fmt::Display for Inspection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let runner = match (&self.game_runner, &self.runner) {
            (
                Some(RunnerMarker {
                    version,
                    platform: Some(platform),
                    ..
                }),
                _,
            ) => format!("oxeon-game {}, for {}", text(version), text(platform)),
            (Some(m), _) => format!("oxeon-game {}", text(&m.version)),
            (None, runner) => match runner {
                Some(RunnerMarker {
                    version,
                    platform: Some(platform),
                    ..
                }) => format!("oxeon-standalone {}, for {}", text(version), text(platform)),
                Some(m) => format!("oxeon-standalone {}", text(&m.version)),
                None => "a copy of oxeon, with the compiler".to_owned(),
            },
        };
        let with = |list: &[(String, String)]| {
            list.iter()
                .map(|(n, v)| format!("{} {}", text(n), text(v)))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let runner = if self.runner_extensions.is_empty() {
            runner
        } else {
            format!(
                "{runner}, with the host extensions {}",
                with(&self.runner_extensions)
            )
        };
        let p = match &self.program {
            None => return writeln!(f, "{runner}, without a program"),
            Some(Err(format)) => {
                writeln!(
                    f,
                    "a program built by another version of oxeon (payload format {format}; this one reads format {VERSION})"
                )?;
                return writeln!(f, "runner:   {runner}");
            }
            Some(Ok(p)) => p,
        };
        match &p.game {
            Some(game) => writeln!(
                f,
                "game:     {} (`{}`, {}x{})",
                text(&p.name),
                text(&game.title),
                game.width,
                game.height
            )?,
            None => writeln!(f, "program:  {}", text(&p.name))?,
        }
        writeln!(
            f,
            "built by: oxeon {}, for {}",
            text(&p.built_by),
            text(&p.platform)
        )?;
        writeln!(f, "runner:   {runner}")?;
        if !p.extensions.is_empty() {
            writeln!(
                f,
                "uses:     the host extensions {} (native code, outside the sandbox)",
                with(&p.extensions)
            )?;
        }
        if let Some(frames) = &p.frames {
            writeln!(f, "runs:     {frames}")?;
        }
        if let Some(suite) = &p.tests {
            let n = suite.tests.len();
            writeln!(
                f,
                "tests:    {n} test{} of {} (a test executable)",
                if n == 1 { "" } else { "s" },
                text(&suite.label)
            )?;
        }
        writeln!(
            f,
            "size:     {} ({} module, {} compiled code)",
            size(self.file_bytes),
            size(self.module_bytes),
            size(self.code_bytes)
        )?;
        if let Some(game) = &p.game {
            let bytes: u64 = game.assets.iter().map(|(_, b)| b.len() as u64).sum();
            let n = game.assets.len();
            writeln!(
                f,
                "assets:   {n} file{} ({})",
                if n == 1 { "" } else { "s" },
                size(bytes)
            )?;
        }
        if !p.bundle.is_empty() {
            let bytes: u64 = p.bundle.iter().map(|(_, b)| b.len() as u64).sum();
            let mut folders: Vec<&str> = p
                .bundle
                .iter()
                .map(|(path, _)| path.split('/').next().unwrap_or(path))
                .collect();
            folders.dedup();
            let n = p.bundle.len();
            writeln!(
                f,
                "files:    {n} file{} ({}), read-only in {}",
                if n == 1 { "" } else { "s" },
                size(bytes),
                folders.into_iter().map(text).collect::<Vec<_>>().join(", ")
            )?;
        }
        let c = &p.config;
        let mut caps = c.capabilities;
        let mut allowed: Vec<&str> = Capabilities::NAMES
            .into_iter()
            .filter(|n| caps.get_mut(n).is_some_and(|v| *v))
            .collect();
        allowed.extend(p.grants.os.iter().map(String::as_str));
        let extension_grants: Vec<String> = p
            .grants
            .extensions
            .iter()
            .map(|n| format!("ext:{n}"))
            .collect();
        allowed.extend(extension_grants.iter().map(String::as_str));
        let list = |items: Vec<String>| {
            if items.is_empty() {
                "none".to_owned()
            } else {
                items.join(", ")
            }
        };
        writeln!(f, "sandbox:")?;
        writeln!(
            f,
            "  fuel:   {}",
            if c.fuel_per_instance == oxeon_runtime::UNLIMITED_FUEL {
                "unlimited".to_owned()
            } else {
                c.fuel_per_instance.to_string()
            }
        )?;
        writeln!(f, "  memory: up to {}", size(c.max_memory_bytes as u64))?;
        if let Some(seed) = c.random_seed {
            writeln!(f, "  seed:   {seed}")?;
        }
        writeln!(
            f,
            "  allow:  {}",
            list(allowed.into_iter().map(text).collect())
        )?;
        writeln!(
            f,
            "  env:    {}",
            list(p.grants.env.iter().map(|v| text(v)).collect())
        )?;
        let dirs = p
            .grants
            .fs_read
            .iter()
            .map(|d| format!("{} (read)", text(d)))
            .chain(
                p.grants
                    .fs_write
                    .iter()
                    .map(|d| format!("{} (read and write)", text(d))),
            )
            .collect();
        writeln!(f, "  fs:     {}", list(dirs))?;
        writeln!(
            f,
            "  net:    {}",
            list(
                p.grants
                    .net_connect
                    .iter()
                    .map(|a| format!("{} (connect)", text(a)))
                    .chain(
                        p.grants
                            .net_listen
                            .iter()
                            .map(|a| format!("{} (listen)", text(a)))
                    )
                    .collect()
            )
        )?;
        writeln!(
            f,
            "  threads: {}",
            match p.grants.threads {
                0 => "none".to_owned(),
                n => n.to_string(),
            }
        )?;
        writeln!(
            f,
            "  process: {}",
            list(
                p.grants
                    .process
                    .iter()
                    .chain(&p.grants.process_here)
                    .map(|n| text(n))
                    .collect()
            )
        )
    }
}

/// A name from a payload, as it's shown: anyone can write one, so control
/// characters (a terminal's escape sequences) are escaped.
fn text(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control() {
                c.escape_default().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// A size in bytes, as `16 MiB` or `1.5 KiB`.
fn size(bytes: u64) -> String {
    let units = [(1u64 << 30, "GiB"), (1 << 20, "MiB"), (1 << 10, "KiB")];
    for (unit, name) in units {
        if bytes >= unit {
            return if bytes.is_multiple_of(unit) {
                format!("{} {name}", bytes / unit)
            } else {
                format!("{:.1} {name}", bytes as f64 / unit as f64)
            };
        }
    }
    format!("{bytes} bytes")
}

/// How a program is loaded: from its code compiled ahead of time, or (with
/// a compiler) from its module.
pub type Loader = fn(&Runtime, &Payload, &OsGrants) -> Result<LoadedModule, String>;

/// Loads the code compiled ahead of time, which is all a runner without a
/// compiler can do.
pub fn load_precompiled(
    rt: &Runtime,
    payload: &Payload,
    os: &OsGrants,
) -> Result<LoadedModule, String> {
    match rt.load_program_precompiled(&payload.code, &payload.wasm, os) {
        Err(RuntimeError::Compile(why)) => Err(format!(
            "its compiled code doesn't run here ({why}): build it again with `oxeon build`"
        )),
        other => other.map_err(|e| e.to_string()),
    }
}

/// Runs an embedded program: calls its `main` in its sandbox, loading it
/// with `load`.
pub fn run(payload: Result<Payload, String>, load: Loader) -> ExitCode {
    run_with(payload, load, &[])
}

/// Why a runner with `extensions` can't run a program compiled with
/// `needed` (by name and version), if it can't.
pub fn missing_extension(
    needed: &[(String, String)],
    extensions: &[Arc<dyn Extension>],
) -> Option<String> {
    for (name, version) in needed {
        match extensions.iter().find(|e| e.name() == name) {
            None => {
                return Some(format!(
                    "the program uses the host extension `{}` {}, which this runner doesn't have: build it with `oxeon build`, which builds a runner with its extensions",
                    text(name),
                    text(version)
                ));
            }
            Some(e) if e.version() != version => {
                return Some(format!(
                    "the program was built with the host extension `{}` {}, and this runner has {}: build it again with `oxeon build`",
                    text(name),
                    text(version),
                    e.version()
                ));
            }
            Some(_) => {}
        }
    }
    None
}

/// [`run`], on a runtime with host `extensions`.
pub fn run_with(
    payload: Result<Payload, String>,
    load: Loader,
    extensions: &[Arc<dyn Extension>],
) -> ExitCode {
    let payload = match payload {
        Ok(p) => p,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(2);
        }
    };
    let name = payload.name.clone();
    if payload.game.is_some() {
        return Stop::Failed(
            "this is a game, which runs on oxeon-game, not on this runner: build it again with `oxeon build`"
                .to_owned(),
        )
        .report(&format!("{name}: "), 2);
    }
    if let Some(message) = missing_extension(&payload.extensions, extensions) {
        return Stop::Failed(message).report(&format!("{name}: "), 101);
    }
    // Its arguments are this command line's; a test executable's are the
    // tests', and the tests get none.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let program_args = if payload.tests.is_some() {
        &[][..]
    } else {
        &args[..]
    };
    // Its directories are found from where it runs; its own files are
    // unpacked for the run.
    let mut os = match payload
        .grants
        .os_grants(&name, program_args, Path::new("."))
    {
        Ok(os) => os,
        Err(message) => return Stop::Failed(message).report(&format!("{name}: "), 101),
    };
    let _bundle = match Extracted::new(&payload.bundle)
        .and_then(|e| e.map(|e| e.grant(&mut os).map(|()| e)).transpose())
    {
        Ok(extracted) => extracted,
        Err(message) => return Stop::Failed(message).report(&format!("{name}: "), 101),
    };
    let config = RuntimeConfig {
        backtraces: backtraces_wanted(),
        ..payload.config.clone()
    };
    if let Some(suite) = &payload.tests {
        return run_tests(suite, &payload, config, load, extensions, &os, &args);
    }
    let mut rt = match Runtime::new(config) {
        Ok(rt) => rt,
        Err(e) => return Stop::Failed(e.to_string()).report(&format!("{name}: "), 101),
    };
    for e in extensions {
        rt.add_extension(e.clone());
    }
    let module = match load(&rt, &payload, &os) {
        Ok(module) => module,
        Err(message) => return Stop::Failed(message).report(&format!("{name}: "), 101),
    };
    let result = rt
        .instantiate_program(&module, &os)
        .map_err(|e| Stop::Failed(e.to_string()))
        .and_then(|mut instance| {
            // What it logs is printed as it logs it, as `oxeon run` does.
            let sites = std::sync::Arc::new(payload.log_sites.clone());
            on_thread_failure(&mut instance, sites.clone(), format!("{name}: "), 101);
            let printing = sites.clone();
            instance.set_log_sink(Some(Box::new(move |site, args| {
                if let Some(site) = printing.get(site as usize) {
                    print_log(site, args);
                }
            })));
            match &payload.frames {
                Some(frames) => run_frames(
                    &mut instance,
                    &sites,
                    frames,
                    &[],
                    payload.config.fuel_per_instance,
                )
                .map(|_| Vec::new()),
                None => {
                    let result = instance.call("main", &[]);
                    let calls = instance.take_host_calls();
                    outcome(result, &calls, &sites)
                }
            }
        });
    oxeon_runtime::restore_terminal();
    match result {
        Ok(_) => ExitCode::SUCCESS,
        // A failure as a Rust program that panics: status 101.
        Err(stop) => stop.report(&format!("{name}: "), 101),
    }
}

/// A test executable's run: its tests, with libtest's options and filter
/// (`args`), as `oxeon test` runs them. Fails (101, as a test binary does)
/// if one fails.
fn run_tests(
    suite: &TestSuite,
    payload: &Payload,
    config: RuntimeConfig,
    load: Loader,
    extensions: &[Arc<dyn Extension>],
    os: &OsGrants,
    args: &[String],
) -> ExitCode {
    let mut options = harness::TestOptions::default();
    let filter = match harness::take_options(args, &mut options) {
        Ok(rest) if rest.len() <= 1 => rest.into_iter().next(),
        Ok(rest) => {
            eprintln!("error: expected a filter at most, found {}", rest.join(" "));
            return ExitCode::FAILURE;
        }
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    let loader = || {
        let mut rt = Runtime::new(config.clone()).map_err(|e| e.to_string())?;
        for e in extensions {
            rt.add_extension(e.clone());
        }
        let module = load(&rt, payload, os)?;
        Ok((rt, module))
    };
    match harness::run(
        &suite.label,
        &suite.tests,
        &payload.log_sites,
        &loader,
        os,
        filter.as_deref(),
        &options,
    ) {
        Ok(counts) if counts.failed == 0 => ExitCode::SUCCESS,
        Ok(_) => ExitCode::from(101),
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::from(101)
        }
    }
}

/// Makes a failure in one of the program's threads (running out of fuel or
/// memory, a stack overflow, a deadlock, `exit`) end the run as one in
/// `main` would: reported with `prefix`, with status `failed`.
pub fn on_thread_failure(
    instance: &mut oxeon_runtime::ModInstance,
    sites: std::sync::Arc<Vec<Site>>,
    prefix: String,
    failed: u8,
) {
    instance.set_thread_failure(std::sync::Arc::new(move |error, calls| {
        oxeon_runtime::restore_terminal();
        if let Err(stop) = outcome(Err(error), &calls, &sites) {
            let _ = stop.report(&prefix, failed);
        }
        std::process::exit(failed.into());
    }));
}

/// The status a panic ends a program with, as Rust's: 101. Executables and
/// `oxeon run` share it.
pub const PANIC_STATUS: u8 = 101;

/// How a program's run ended, other than by returning.
pub enum Stop {
    /// It failed (running out of fuel, ...), or couldn't run.
    Failed(String),
    /// It panicked: the panic's message, and its backtrace if the host
    /// recorded one ([`backtraces_wanted`]).
    Panicked(String),
    /// It called `std::process::exit(code)`.
    Exit(i32),
    /// It called `std::process::abort()`.
    Aborted,
    /// Its `main` returned `Err`: the error's `Debug` text.
    Error(String),
    /// It panicked, and its panic hook (`std::panic::set_hook`) showed the
    /// panic: its message, which isn't shown again.
    Hooked(String),
}

impl From<String> for Stop {
    fn from(message: String) -> Self {
        Stop::Failed(message)
    }
}

impl Stop {
    /// Says how it ended, as Rust's runtime does, and the status to exit
    /// with: [`PANIC_STATUS`] for a panic, `failed` for a failure (`prefix` before its message), 1 for
    /// `main`'s `Err`, and the program's own for `exit`.
    pub fn report(self, prefix: &str, failed: u8) -> ExitCode {
        use std::io::Write;
        // (A program that stops in raw mode leaves the terminal as it was.)
        oxeon_runtime::restore_terminal();
        let _ = std::io::stdout().flush();
        match self {
            Stop::Failed(message) => {
                eprintln!("{prefix}{message}");
                ExitCode::from(failed)
            }
            Stop::Panicked(message) => {
                eprintln!("{prefix}{message}");
                // How to see where it happened, as Rust's runtime says.
                if !backtraces_wanted() {
                    eprintln!(
                        "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace"
                    );
                }
                ExitCode::from(PANIC_STATUS)
            }
            Stop::Error(message) => {
                eprintln!("Error: {message}");
                ExitCode::from(1)
            }
            Stop::Hooked(_) => ExitCode::from(PANIC_STATUS),
            Stop::Exit(code) => std::process::exit(code),
            // As a Rust program aborts: `SIGABRT` (status 3 on Windows),
            // nothing printed.
            Stop::Aborted => std::process::abort(),
        }
    }
}

/// What a call's result means: what it returned, or how it stopped.
pub fn outcome(
    result: Result<Vec<oxeon_runtime::Value>, oxeon_runtime::RuntimeError>,
    calls: &[oxeon_runtime::HostCall],
    sites: &[oxeon_syntax::format::Site],
) -> Result<Vec<oxeon_runtime::Value>, Stop> {
    use oxeon_syntax::format::{Level, render};
    match result {
        Err(oxeon_runtime::RuntimeError::Exit(code)) => Err(Stop::Exit(code)),
        Err(oxeon_runtime::RuntimeError::Aborted) => Err(Stop::Aborted),
        Err(e) if oxeon_runtime::HostCall::panic_hooked(calls) => {
            Err(Stop::Hooked(failure(&e, calls, sites)))
        }
        Err(e) => {
            let message = failure(&e, calls, sites);
            // (Dividing by zero and the like are panics too.)
            let panicked = oxeon_runtime::HostCall::panic_in(calls).is_some()
                || matches!(&e, oxeon_runtime::RuntimeError::Trap(m) if m.starts_with("attempt to"));
            Err(if panicked {
                Stop::Panicked(message)
            } else {
                Stop::Failed(message)
            })
        }
        Ok(values) => {
            // `main` returned `Err`.
            let error = oxeon_runtime::HostCall::panic_in(calls)
                .and_then(|(site, args)| Some((sites.get(site as usize)?, args)))
                .filter(|(site, _)| site.level == Level::Failure)
                .map(|(site, args)| render(&site.pieces, args));
            match error {
                Some(message) => Err(Stop::Error(message)),
                None => Ok(values),
            }
        }
    }
}

/// Why a call failed: its panic's message, if it panicked, or the trap;
/// after a panic's, its backtrace, if the host recorded one.
fn failure(
    error: &oxeon_runtime::RuntimeError,
    calls: &[oxeon_runtime::HostCall],
    sites: &[oxeon_syntax::format::Site],
) -> String {
    use oxeon_runtime::HostCall;
    let mut message = HostCall::panic_in(calls)
        .and_then(|(site, args)| Some(((sites).get(site as usize)?, args)))
        .map_or_else(
            || error.to_string(),
            |(site, args)| oxeon_syntax::format::render(&site.pieces, args),
        );
    if let Some(backtrace) = HostCall::backtrace_in(calls) {
        message.push('\n');
        message.push_str(backtrace);
    }
    message
}

/// Whether panics show their backtraces: `RUST_BACKTRACE` is set, and not
/// to `0`, as Rust's runtime decides.
pub fn backtraces_wanted() -> bool {
    std::env::var_os("RUST_BACKTRACE").is_some_and(|v| v != "0")
}

/// A message the function logged: `print!` and `println!` to stdout as
/// they are (`println!`'s ends with its newline), everything else to stderr,
/// with its level.
pub fn print_log(site: &oxeon_syntax::format::Site, args: &[(u32, u64)]) {
    use oxeon_syntax::format::{Level, render};
    use std::io::Write;
    let text = render(&site.pieces, args);
    match site.level {
        Level::Print => {
            print!("{text}");
            let _ = std::io::stdout().flush();
        }
        Level::EPrint => eprint!("{text}"),
        level => eprintln!("{}: {text}", level.name()),
    }
}

/// What a program may reach of the operating system, by name: from its
/// `[sandbox]` (or `--config`'s), then the options. Kept by name in a built
/// executable, whose variables' values are read where it runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProgramGrants {
    /// `stdin`, `clock`, `args`, `terminal`.
    pub os: Vec<String>,
    /// The environment variables it can read.
    pub env: Vec<String>,
    /// The directories it can read, and those it can also write, each as
    /// the program names it and where it is (relative to the folder the
    /// grants were made in, or where a built executable runs).
    pub fs_read: Vec<String>,
    pub fs_write: Vec<String>,
    /// The directories given on the command line (`oxeon run --fs-read`,
    /// `--fs-write`), found from the current folder, not the `Oxeon.toml`'s.
    /// A built executable keeps them with the others, all found from where
    /// it runs.
    pub fs_read_here: Vec<String>,
    pub fs_write_here: Vec<String>,
    /// Where it can connect: `host:port` or `host:*`.
    pub net_connect: Vec<String>,
    /// Where it can listen, the same way.
    pub net_listen: Vec<String>,
    /// How many threads besides `main` it may run at once.
    pub threads: u32,
    /// The programs it may run (`std::process::Command`): a name found on
    /// the `PATH`, or a path (relative to the folder the grants were made
    /// in, or where a built executable runs).
    pub process: Vec<String>,
    /// Those given on the command line (`oxeon run --process`), a path
    /// found from the current folder, as `fs_read_here`'s are.
    pub process_here: Vec<String>,
    /// The host extensions it may use (`ext:<name>`), by name.
    pub extensions: Vec<String>,
}

impl ProgramGrants {
    /// The grants for a run named `name` with `args` (its arguments, given
    /// only with `args`), with the listed variables' values from here, the
    /// `[sandbox]`'s directories found from `base` and the command line's
    /// from the current folder. A `[sandbox]` directory that's a link to
    /// outside `base` is an error: the package's own files can't widen what
    /// it grants.
    pub fn os_grants(
        &self,
        name: &str,
        args: &[String],
        base: &std::path::Path,
    ) -> Result<oxeon_runtime::OsGrants, String> {
        let guest = |d: &String| d.trim_start_matches("./").trim_end_matches('/').to_owned();
        let real_base = std::fs::canonicalize(base).ok();
        let mut dirs = Vec::new();
        for (list, write) in [(&self.fs_read, false), (&self.fs_write, true)] {
            for d in list {
                let host = base.join(d);
                if let (Some(real), Some(real_base)) =
                    (std::fs::canonicalize(&host).ok(), &real_base)
                    && !real.starts_with(real_base)
                {
                    return Err(format!(
                        "`{d}` in `fs` is a link to `{}`, outside `{}`: a `[sandbox]` grants folders in its package (grant another with `--fs-read` or `--fs-write`)",
                        real.display(),
                        real_base.display()
                    ));
                }
                dirs.push(oxeon_runtime::DirGrant {
                    host,
                    guest: guest(d),
                    write,
                });
            }
        }
        for (list, write) in [(&self.fs_read_here, false), (&self.fs_write_here, true)] {
            dirs.extend(list.iter().map(|d| oxeon_runtime::DirGrant {
                host: std::path::PathBuf::from(d),
                guest: guest(d),
                write,
            }));
        }
        let has = |n: &str| self.os.iter().any(|o| o == n);
        let mut all_args = vec![name.to_owned()];
        if has("args") {
            all_args.extend(args.iter().cloned());
        }
        Ok(oxeon_runtime::OsGrants {
            plugin: None,
            args: all_args,
            env: self
                .env
                .iter()
                .filter_map(|k| std::env::var(k).ok().map(|v| (k.clone(), v)))
                .collect(),
            stdin: has("stdin"),
            clock: has("clock"),
            terminal: has("terminal"),
            dirs,
            connect: self.net_connect.clone(),
            listen: self.net_listen.clone(),
            extensions: self.extensions.clone(),
            threads: self.threads as usize,
            process: self
                .process
                .iter()
                .map(|p| (p, base))
                .chain(
                    self.process_here
                        .iter()
                        .map(|p| (p, std::path::Path::new(""))),
                )
                .map(|(p, base)| oxeon_runtime::ProcessGrant {
                    name: p.clone(),
                    path: is_path(p).then(|| base.join(p)),
                })
                .collect(),
        })
    }
}

/// Whether a `process` grant is a path (`./build.sh`, `/usr/bin/git`)
/// rather than a name to find on the `PATH`.
pub fn is_path(program: &str) -> bool {
    program.contains(['/', '\\'])
}

// ---- Encoding ------------------------------------------------------------

fn encode(p: &Payload) -> Vec<u8> {
    let mut w = Writer(Vec::new());
    w.str(&p.built_by);
    w.str(&p.platform);
    w.bytes(&p.wasm);
    w.bytes(&p.code);
    w.str(&p.name);
    write_config(&mut w, &p.config);
    w.u32(p.log_sites.len() as u32);
    for site in &p.log_sites {
        w.u8(level_code(site.level));
        write_pieces(&mut w, &site.pieces);
    }
    // A built executable finds every directory from where it runs.
    let fs_read: Vec<String> = p
        .grants
        .fs_read
        .iter()
        .chain(&p.grants.fs_read_here)
        .cloned()
        .collect();
    let fs_write: Vec<String> = p
        .grants
        .fs_write
        .iter()
        .chain(&p.grants.fs_write_here)
        .cloned()
        .collect();
    let process: Vec<String> = p
        .grants
        .process
        .iter()
        .chain(&p.grants.process_here)
        .cloned()
        .collect();
    for names in [
        &p.grants.os,
        &p.grants.env,
        &fs_read,
        &fs_write,
        &p.grants.net_connect,
        &p.grants.net_listen,
        &process,
    ] {
        w.u32(names.len() as u32);
        for name in names {
            w.str(name);
        }
    }
    w.u32(p.grants.threads);
    match &p.frames {
        None => w.u8(0),
        Some(frames) => {
            w.u8(1);
            w.str(&frames.function);
            w.str(frames.frame_param.as_deref().unwrap_or(""));
            w.u64(frames.fps.map_or(0, f64::to_bits));
            w.u64(frames.count.unwrap_or(0));
        }
    }
    w.u32(p.bundle.len() as u32);
    for (path, bytes) in &p.bundle {
        w.str(path);
        w.bytes(bytes);
    }
    w.u32(p.grants.extensions.len() as u32);
    for name in &p.grants.extensions {
        w.str(name);
    }
    w.u32(p.extensions.len() as u32);
    for (name, version) in &p.extensions {
        w.str(name);
        w.str(version);
    }
    match &p.tests {
        None => w.u8(0),
        Some(suite) => {
            w.u8(1);
            w.str(&suite.label);
            w.u32(suite.tests.len() as u32);
            for t in &suite.tests {
                w.str(&t.name);
                for attr in [&t.ignore, &t.should_panic] {
                    match attr {
                        None => w.u8(0),
                        Some(None) => w.u8(1),
                        Some(Some(text)) => {
                            w.u8(2);
                            w.str(text);
                        }
                    }
                }
            }
        }
    }
    match &p.game {
        None => w.u8(0),
        Some(game) => {
            w.u8(1);
            w.str(&game.title);
            w.u32(game.width);
            w.u32(game.height);
            w.u32(game.assets.len() as u32);
            for (path, bytes) in &game.assets {
                w.str(path);
                w.bytes(bytes);
            }
            w.u32(game.shared.len() as u32);
            for name in &game.shared {
                w.str(name);
            }
        }
    }
    w.0
}

/// The payload in `bytes`, and the sizes of its module and code; with
/// `with_code` false, without them (its `wasm` and `code` are empty).
fn decode(bytes: &[u8], with_code: bool) -> Option<(Payload, (u64, u64))> {
    let mut r = Reader(bytes);
    let built_by = r.str()?;
    let platform = r.str()?;
    let (wasm, code) = (r.bytes()?, r.bytes()?);
    let sizes = (wasm.len() as u64, code.len() as u64);
    let (wasm, code) = if with_code {
        (wasm.to_vec(), code.to_vec())
    } else {
        (Vec::new(), Vec::new())
    };
    let name = r.str()?;
    let config = read_config(&mut r)?;
    let mut log_sites = Vec::new();
    for _ in 0..r.u32()? {
        let level = level_of(r.u8()?)?;
        let pieces = read_pieces(&mut r, 0)?;
        log_sites.push(Site {
            level,
            pieces,
            span: None,
        });
    }
    let mut lists = [
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    ];
    for list in &mut lists {
        for _ in 0..r.u32()? {
            list.push(r.str()?);
        }
    }
    let [os, env, fs_read, fs_write, net_connect, net_listen, process] = lists;
    let threads = r.u32()?;
    let frames = match r.u8()? {
        0 => None,
        1 => {
            let function = r.str()?;
            let param = r.str()?;
            let frame_param = if param.is_empty() {
                None
            } else if FRAME_TYPES.contains(&param.as_str()) {
                Some(param)
            } else {
                return None;
            };
            let fps = match f64::from_bits(r.u64()?) {
                0.0 => None,
                fps if fps > 0.0 && fps <= 1000.0 => Some(fps),
                _ => return None,
            };
            let count = Some(r.u64()?).filter(|n| *n > 0);
            Some(Frames {
                function,
                frame_param,
                fps,
                count,
            })
        }
        _ => return None,
    };
    let mut bundle = Vec::new();
    for _ in 0..r.u32()? {
        let path = r.str()?;
        let bytes = r.bytes()?;
        bundle.push((path, bytes.to_vec()));
    }
    let mut granted = Vec::new();
    for _ in 0..r.u32()? {
        granted.push(r.str()?);
    }
    let mut extensions = Vec::new();
    for _ in 0..r.u32()? {
        extensions.push((r.str()?, r.str()?));
    }
    let tests = match r.u8()? {
        0 => None,
        1 => {
            let label = r.str()?;
            let mut tests = Vec::new();
            for _ in 0..r.u32()? {
                let name = r.str()?;
                let mut attr = || -> Option<Option<Option<String>>> {
                    Some(match r.u8()? {
                        0 => None,
                        1 => Some(None),
                        2 => Some(Some(r.str()?)),
                        _ => return None,
                    })
                };
                let ignore = attr()?;
                let should_panic = attr()?;
                tests.push(harness::Test {
                    name,
                    ignore,
                    should_panic,
                });
            }
            Some(TestSuite { label, tests })
        }
        _ => return None,
    };
    let game = match r.u8()? {
        0 => None,
        1 => {
            let title = r.str()?;
            let width = r.u32()?;
            let height = r.u32()?;
            let mut assets = Vec::new();
            for _ in 0..r.u32()? {
                let path = r.str()?;
                let bytes = r.bytes()?;
                assets.push((path, bytes.to_vec()));
            }
            let shared = (0..r.u32()?).map(|_| r.str()).collect::<Option<_>>()?;
            Some(GameInfo {
                title,
                width,
                height,
                assets,
                shared,
            })
        }
        _ => return None,
    };
    r.0.is_empty().then_some((
        Payload {
            built_by,
            platform,
            name,
            wasm,
            code,
            config,
            log_sites,
            grants: ProgramGrants {
                os,
                env,
                fs_read,
                fs_write,
                fs_read_here: Vec::new(),
                fs_write_here: Vec::new(),
                net_connect,
                net_listen,
                threads,
                process,
                process_here: Vec::new(),
                extensions: granted,
            },
            frames,
            bundle,
            extensions,
            tests,
            game,
        },
        sizes,
    ))
}

/// The sandbox's settings: fuel, memory, the seed and the capabilities.
fn write_config(w: &mut Writer, config: &RuntimeConfig) {
    w.u64(config.fuel_per_instance);
    w.u64(config.max_memory_bytes as u64);
    match config.random_seed {
        Some(seed) => {
            w.u8(1);
            w.u64(seed);
        }
        None => w.u8(0),
    }
    let mut caps = config.capabilities;
    let allowed: Vec<&str> = Capabilities::NAMES
        .into_iter()
        .filter(|n| caps.get_mut(n).is_some_and(|v| *v))
        .collect();
    w.u32(allowed.len() as u32);
    for name in allowed {
        w.str(name);
    }
}

/// What [`write_config`] wrote.
fn read_config(r: &mut Reader) -> Option<RuntimeConfig> {
    let mut config = RuntimeConfig {
        fuel_per_instance: r.u64()?,
        max_memory_bytes: usize::try_from(r.u64()?).ok()?,
        ..RuntimeConfig::default()
    };
    config.random_seed = match r.u8()? {
        0 => None,
        _ => Some(r.u64()?),
    };
    let mut caps = Capabilities::NONE;
    for _ in 0..r.u32()? {
        *caps.get_mut(&r.str()?)? = true;
    }
    config.capabilities = caps;
    Some(config)
}

fn write_pieces(w: &mut Writer, pieces: &[Piece]) {
    oxeon_syntax::format::encode_pieces(&mut w.0, pieces);
}

fn read_pieces(r: &mut Reader, _depth: usize) -> Option<Vec<Piece>> {
    oxeon_syntax::format::decode_pieces(&mut r.0)
}

/// Each level's code in the payload. New levels go at the end, so older
/// executables' codes keep their meaning.
const LEVELS: [Level; 10] = [
    Level::Trace,
    Level::Debug,
    Level::Info,
    Level::Warn,
    Level::Error,
    Level::Print,
    Level::EPrint,
    Level::Panic,
    Level::Format,
    Level::Failure,
];

fn level_code(level: Level) -> u8 {
    LEVELS.iter().position(|l| *l == level).unwrap_or(0) as u8
}

fn level_of(code: u8) -> Option<Level> {
    LEVELS.get(code as usize).copied()
}

struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn bytes(&mut self, b: &[u8]) {
        self.u64(b.len() as u64);
        self.0.extend_from_slice(b);
    }
    fn str(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Some(head)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = usize::try_from(self.u64()?).ok()?;
        self.take(n)
    }
    fn str(&mut self) -> Option<String> {
        String::from_utf8(self.bytes()?.to_vec()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A runner's list of host extensions reads back as it was written,
    /// and a program runs only on a runner with its extensions, at their
    /// versions.
    #[test]
    fn extension_lists() {
        let list = vec![
            ("sqlite".to_owned(), "0.1.0".to_owned()),
            ("test".to_owned(), "0.2.0-rc.1".to_owned()),
        ];
        let line = extensions_line(&list);
        assert_eq!(
            line,
            "OXEON-RUNNER-EXTENSIONS sqlite 0.1.0, test 0.2.0-rc.1\n"
        );
        let file = [b"\0runner\0".as_slice(), line.as_bytes(), b"\0more"].concat();
        assert_eq!(runner_extensions(&file), Some(list));
        assert_eq!(
            runner_extensions(extensions_line(&[]).as_bytes()),
            Some(Vec::new())
        );
        assert_eq!(runner_extensions(b"OXEON-STANDALONE-RUNNER v0.0.14"), None);

        struct Ext(&'static str);
        impl Extension for Ext {
            fn name(&self) -> &'static str {
                "test"
            }
            fn version(&self) -> &'static str {
                self.0
            }
            fn source(&self) -> &'static str {
                ""
            }
            fn functions(&self) -> &'static [oxeon_host::ExtFunction] {
                &[]
            }
            fn state(&self, _: &oxeon_host::Sandbox) -> oxeon_host::State {
                Box::new(())
            }
        }
        let needed = [("test".to_owned(), "0.1.0".to_owned())];
        let has: Vec<Arc<dyn Extension>> = vec![Arc::new(Ext("0.1.0"))];
        assert_eq!(missing_extension(&needed, &has), None);
        assert_eq!(missing_extension(&[], &[]), None);
        let other: Vec<Arc<dyn Extension>> = vec![Arc::new(Ext("0.2.0"))];
        let why = missing_extension(&needed, &other).unwrap();
        assert!(
            why.contains("built with the host extension `test` 0.1.0, and this runner has 0.2.0"),
            "{why}"
        );
        let why = missing_extension(&needed, &[]).unwrap();
        assert!(why.contains("which this runner doesn't have"), "{why}");
    }
    use oxeon_syntax::format::{Align, Kind, Spec};

    /// `include` names folders and files inside the package; each file is
    /// in a folder; what's bundled is unpacked read-only for a run, and
    /// removed after it.
    #[test]
    fn bundles_are_collected_and_unpacked() {
        let root = std::env::temp_dir().join(format!("oxeon-bundle-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("assets/sub")).unwrap();
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::write(root.join("assets/a.txt"), "a").unwrap();
        std::fs::write(root.join("assets/sub/b.txt"), "b").unwrap();
        std::fs::write(root.join("data/c.txt"), "c").unwrap();
        std::fs::write(root.join("data/skip.txt"), "no").unwrap();
        std::fs::write(root.join("top.txt"), "t").unwrap();
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let bundle =
            collect_bundle(&root, &list(&["assets/**", "data/c.txt", "./assets"])).unwrap();
        let paths: Vec<&str> = bundle.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths, ["assets/a.txt", "assets/sub/b.txt", "data/c.txt"]);
        for bad in ["top.txt", "../x", "/etc", "a//b", "missing"] {
            assert!(collect_bundle(&root, &list(&[bad])).is_err(), "{bad}");
        }
        let extracted = Extracted::new(&bundle).unwrap().unwrap();
        let mut os = OsGrants::default();
        extracted.grant(&mut os).unwrap();
        let guests: Vec<(&str, bool)> = os
            .dirs
            .iter()
            .map(|d| (d.guest.as_str(), d.write))
            .collect();
        assert_eq!(guests, [("assets", false), ("data", false)]);
        let at = os.dirs[0].host.clone();
        assert_eq!(std::fs::read_to_string(at.join("sub/b.txt")).unwrap(), "b");
        assert!(extracted.grant(&mut os).is_err(), "a folder granted twice");
        drop(extracted);
        assert!(!at.exists());
        assert!(Extracted::new(&Vec::new()).unwrap().is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A link can't bring files from outside the package into it: not an
    /// `include` entry that is one, nor a `[sandbox]` folder that is one.
    /// The command line's folders are found from the current folder; a
    /// built executable keeps them with the others. The folder a bundle is
    /// unpacked into is new and only the user's.
    #[cfg(unix)]
    #[test]
    fn links_stay_in_the_package() {
        let root = std::env::temp_dir().join(format!("oxeon-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let pkg = root.join("pkg");
        std::fs::create_dir_all(root.join("outside")).unwrap();
        std::fs::create_dir_all(pkg.join("data/real")).unwrap();
        std::fs::write(root.join("outside/secret.txt"), "secret").unwrap();
        std::fs::write(pkg.join("data/real/a.txt"), "a").unwrap();
        std::os::unix::fs::symlink("../outside", pkg.join("assets")).unwrap();
        std::os::unix::fs::symlink("../../outside", pkg.join("data/leak")).unwrap();
        std::os::unix::fs::symlink("real", pkg.join("data/same")).unwrap();

        for entry in ["assets", "assets/secret.txt", "data/leak/secret.txt"] {
            let err = collect_bundle(&pkg, &[entry.to_owned()]).expect_err(entry);
            assert!(
                err.contains("a link to outside the package"),
                "{entry}: {err}"
            );
        }
        // Links inside a folder are skipped; one that stays inside is fine.
        let bundle =
            collect_bundle(&pkg, &["data".to_owned(), "data/same/a.txt".to_owned()]).unwrap();
        let paths: Vec<&str> = bundle.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths, ["data/real/a.txt", "data/same/a.txt"]);
        // A game's assets the same way, by their paths in the folder; none
        // if there's no folder; a path out of the package, refused.
        let err = collect_assets(&pkg, "assets").unwrap_err();
        assert!(err.contains("a link to outside the package"), "{err}");
        let assets = collect_assets(&pkg, "data/").unwrap();
        let paths: Vec<&str> = assets.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths, ["real/a.txt"]);
        assert_eq!(collect_assets(&pkg, "art"), Ok(Vec::new()));
        for bad in ["../outside", "/tmp", "a\\b", ""] {
            let err = collect_assets(&pkg, bad).unwrap_err();
            assert!(
                err.contains("give a folder inside the package"),
                "{bad}: {err}"
            );
        }
        let err = collect_assets(&pkg, "data/real/a.txt").unwrap_err();
        assert!(err.contains("which isn't a folder"), "{err}");

        let grants = |read: &[&str]| ProgramGrants {
            fs_read: read.iter().map(|s| s.to_string()).collect(),
            fs_read_here: vec!["here".to_owned()],
            ..ProgramGrants::default()
        };
        let err = grants(&["assets"]).os_grants("p", &[], &pkg).unwrap_err();
        assert!(err.contains("is a link to"), "{err}");
        let os = grants(&["data/same"]).os_grants("p", &[], &pkg).unwrap();
        let dirs: Vec<(&Path, &str)> = os
            .dirs
            .iter()
            .map(|d| (d.host.as_path(), d.guest.as_str()))
            .collect();
        assert_eq!(
            dirs,
            [
                (pkg.join("data/same").as_path(), "data/same"),
                (Path::new("here"), "here")
            ]
        );
        let payload = Payload {
            built_by: String::new(),
            platform: platform(),
            name: "p".to_owned(),
            wasm: Vec::new(),
            code: Vec::new(),
            config: RuntimeConfig::default(),
            grants: grants(&["data"]),
            frames: None,
            log_sites: Vec::new(),
            bundle: Vec::new(),
            extensions: Vec::new(),
            tests: None,
            game: None,
        };
        let (decoded, _) = decode(&encode(&payload), true).unwrap();
        assert_eq!(decoded.grants.fs_read, ["data", "here"]);

        let extracted = Extracted::new(&vec![("assets/x.txt".to_owned(), b"x".to_vec())])
            .unwrap()
            .unwrap();
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&extracted.dir)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
        drop(extracted);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn payloads_round_trip() {
        let mut config = RuntimeConfig {
            fuel_per_instance: 1234,
            max_memory_bytes: 1 << 20,
            random_seed: Some(7),
            ..RuntimeConfig::default()
        };
        config.capabilities.random = false;
        let payload = Payload {
            bundle: vec![
                ("assets/a.txt".to_owned(), b"alpha".to_vec()),
                ("assets/sub/b.bin".to_owned(), vec![0, 255, 7]),
            ],
            extensions: vec![("test".to_owned(), "0.1.0".to_owned())],
            tests: Some(TestSuite {
                label: "src/main.ox".to_owned(),
                tests: vec![
                    harness::Test {
                        name: "tests::adds".to_owned(),
                        ignore: None,
                        should_panic: Some(Some("boom".to_owned())),
                    },
                    harness::Test {
                        name: "slow".to_owned(),
                        ignore: Some(None),
                        should_panic: Some(None),
                    },
                ],
            }),
            built_by: "0.0.14".to_owned(),
            platform: platform(),
            name: "asteroids".to_owned(),
            wasm: vec![0, 97, 115, 109, 1, 0, 0, 0],
            code: vec![1, 2, 3],
            config,
            grants: ProgramGrants {
                os: vec!["stdin".to_owned(), "args".to_owned()],
                env: vec!["HOME".to_owned()],
                fs_read: vec!["data".to_owned()],
                fs_write: vec!["out".to_owned()],
                net_connect: vec!["example.com:443".to_owned()],
                net_listen: vec!["127.0.0.1:8080".to_owned()],
                threads: 3,
                process: vec!["git".to_owned()],
                extensions: vec!["test".to_owned()],
                ..ProgramGrants::default()
            },
            frames: Some(Frames {
                function: "frame".to_owned(),
                frame_param: Some("u32".to_owned()),
                fps: Some(29.97),
                count: Some(300),
            }),
            log_sites: vec![Site {
                level: Level::Warn,
                pieces: vec![
                    Piece::Text("score: ".to_owned()),
                    Piece::Arg(Spec {
                        fill: '*',
                        align: Some(Align::Center),
                        plus: true,
                        zero: true,
                        width: Some(8),
                        precision: Some(0),
                        kind: Kind::LowerHex,
                        ..Spec::default()
                    }),
                    // An enum's `{:?}`: `None`, or `Some(..)` with its value.
                    Piece::Choice(vec![
                        vec![Piece::Text("None".to_owned())],
                        vec![
                            Piece::Text("Some(".to_owned()),
                            Piece::Arg(Spec::default()),
                            Piece::Text(")".to_owned()),
                        ],
                    ]),
                ],
                span: None,
            }],
            game: Some(GameInfo {
                title: "Asteroids!".to_owned(),
                width: 800,
                height: 600,
                assets: vec![("ship.png".to_owned(), vec![137, 80, 78, 71])],
                shared: vec!["common@0.1#3fa0c1d2e4b5a697".to_owned()],
            }),
        };
        let encoded = encode(&payload);
        assert_eq!(decode(&encoded, true), Some((payload.clone(), (8, 3))));
        let whole = payload.clone();
        // Without its module and code.
        let (without, sizes) = decode(&encoded, false).unwrap();
        assert_eq!(sizes, (8, 3));
        assert_eq!(
            without,
            Payload {
                wasm: Vec::new(),
                code: Vec::new(),
                ..payload
            }
        );
        // Damage is noticed.
        assert_eq!(decode(&encoded[..encoded.len() - 1], true), None);
        // Without frames, and with only some of their settings.
        for frames in [
            None,
            Some(Frames {
                function: "main".to_owned(),
                frame_param: None,
                fps: None,
                count: None,
            }),
        ] {
            let p = Payload {
                bundle: Vec::new(),
                frames,
                game: None,
                ..whole.clone()
            };
            assert_eq!(decode(&encode(&p), true), Some((p, (8, 3))));
        }
    }

    /// Frame numbers are passed as the type the function takes, if they
    /// fit, and `oxeon inspect` says how the frames run.
    #[test]
    fn frames() {
        use oxeon_runtime::Value;
        assert_eq!(frame_arg(7, "u8"), Ok(Value::I32(7)));
        assert_eq!(frame_arg(1 << 40, "u64"), Ok(Value::I64(1 << 40)));
        assert_eq!(frame_arg(u64::from(u32::MAX), "u32"), Ok(Value::I32(-1)));
        assert_eq!(
            frame_arg(256, "u8"),
            Err("frame 256 doesn't fit in a `u8`".to_owned())
        );
        assert!(frame_arg(1, "f32").is_err());
        let frames = |fps, count| Frames {
            function: "tick".to_owned(),
            frame_param: None,
            fps,
            count,
        };
        assert_eq!(
            frames(Some(30.0), None).to_string(),
            "`tick` 30 times a second, until it's stopped"
        );
        assert_eq!(
            frames(None, Some(100)).to_string(),
            "`tick` as often as it runs, 100 times"
        );
        assert_eq!(
            frames(Some(0.5), Some(1)).to_string(),
            "`tick` 0.5 times a second, once"
        );
    }

    #[test]
    fn trailers() {
        let mut file = b"executable".to_vec();
        assert_eq!(payload_len(&file), None);
        file.extend_from_slice(b"payload");
        file.extend_from_slice(&7u64.to_le_bytes());
        file.extend_from_slice(&VERSION.to_le_bytes());
        file.extend_from_slice(MAGIC);
        assert_eq!(payload_len(&file), Some(7));
    }

    /// A file whose payload is of another format is still inspected, and
    /// names in a payload can't send a terminal escape sequences.
    #[test]
    fn inspecting() {
        let dir = std::env::temp_dir().join(format!("oxeon-inspect-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, version: u32, payload: &[u8]| {
            let path = dir.join(name);
            let mut bytes = b"runner ".to_vec();
            bytes.extend_from_slice(MARKER.as_bytes());
            bytes.extend_from_slice(payload);
            bytes.extend_from_slice(&(payload.len() as u64).to_le_bytes());
            bytes.extend_from_slice(&version.to_le_bytes());
            bytes.extend_from_slice(MAGIC);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let old = inspect(&file("old", 3, b"whatever it was")).unwrap();
        assert_eq!(old.program, Some(Err(3)));
        assert_eq!(
            old.to_string(),
            format!(
                "a program built by another version of oxeon (payload format 3; this one reads format {VERSION})\nrunner:   oxeon-standalone {}, for {}\n",
                env!("CARGO_PKG_VERSION"),
                platform()
            )
        );
        let payload = Payload {
            bundle: Vec::new(),
            extensions: Vec::new(),
            tests: None,
            game: None,
            built_by: "0.0.14".to_owned(),
            platform: "x86_64-linux".to_owned(),
            name: "evil\u{1b}[2J".to_owned(),
            wasm: vec![0; 10],
            code: vec![0; 3000],
            config: RuntimeConfig::default(),
            log_sites: Vec::new(),
            grants: ProgramGrants {
                env: vec!["A\nB".to_owned()],
                net_connect: vec!["x\u{1b}[2J:1".to_owned()],
                ..ProgramGrants::default()
            },
            frames: Some(Frames {
                function: "frame\u{7}".to_owned(),
                frame_param: None,
                fps: Some(10.0),
                count: None,
            }),
        };
        let shown = inspect(&file("evil", VERSION, &encode(&payload))).unwrap();
        assert_eq!((shown.module_bytes, shown.code_bytes), (10, 3000));
        let text = shown.to_string();
        assert!(text.starts_with("program:  evil\\u{1b}[2J\n"), "{text}");
        assert!(text.contains("  env:    A\\nB\n"), "{text}");
        assert!(
            text.contains("  net:    x\\u{1b}[2J:1 (connect)\n"),
            "{text}"
        );
        assert!(
            text.contains("runs:     `frame\\u{7}` 10 times a second, until it's stopped\n"),
            "{text}"
        );
        assert!(!text.contains('\u{1b}'), "{text}");
        assert!(
            text.contains("(10 bytes module, 2.9 KiB compiled code)"),
            "{text}"
        );
        // Damage is an error, as is a file that's neither.
        assert!(inspect(&file("damaged", VERSION, b"short")).is_err());
        std::fs::write(dir.join("plain"), b"plain").unwrap();
        assert!(
            inspect(&dir.join("plain"))
                .unwrap_err()
                .contains("isn't a program")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The marker gives this version and format, and nothing else is one.
    #[test]
    fn markers() {
        let mut file = b"runner ".to_vec();
        file.extend_from_slice(MARKER.as_bytes());
        file.extend_from_slice(b"more");
        assert_eq!(
            runner_marker(&file),
            Some(RunnerMarker {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                format: VERSION,
                platform: Some(platform()),
            })
        );
        // A runner from before runners said their platform.
        assert_eq!(
            runner_marker(b"OXEON-STANDALONE-RUNNER v0.0.14 format 9\n"),
            Some(RunnerMarker {
                version: "0.0.14".to_owned(),
                format: 9,
                platform: None,
            })
        );
        assert_eq!(runner_marker(b"an oxeon binary"), None);
        // Each target's platform is the one its runner says.
        for (triple, platform) in TARGETS {
            let arch = triple.split('-').next().unwrap();
            assert!(platform.starts_with(&format!("{arch}-")), "{triple}");
        }
        assert!(TARGETS.iter().any(|(_, p)| *p == platform()));
    }
}
