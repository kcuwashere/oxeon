//! Standalone programs: `oxeon build` writes a copy of this executable with
//! a compiled program appended. When it starts, it finds the program at its
//! end and runs it in the sandbox instead of being the `oxeon` command.
//!
//! The end of the file:
//!
//! ```text
//! .. the oxeon executable ..
//! payload: the module, then the metadata (name, sandbox, log sites)
//! trailer: payload length (u64 LE), format version (u32 LE), MAGIC (8 bytes)
//! ```

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::ExitCode;

use oxeon_compiler::format::{Align, Kind, Level, Piece, Site, Spec};
use oxeon_runtime::{Capabilities, RuntimeConfig};

const MAGIC: &[u8; 8] = b"OXEONRUN";
const VERSION: u32 = 1;
const TRAILER: u64 = 8 + 4 + 8;

/// A program to embed or run.
#[derive(Debug, Clone, PartialEq)]
pub struct Payload {
    pub name: String,
    pub wasm: Vec<u8>,
    pub config: RuntimeConfig,
    pub log_sites: Vec<Site>,
}

/// Writes `payload` to `out`, after a copy of this executable. On Unix the
/// file is executable.
pub fn write(out: &Path, payload: &Payload) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let mut bytes = std::fs::read(&exe)?;
    // `oxeon build` run by a built program would copy its payload too.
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

/// The program embedded in this executable, if it's a built program.
pub fn embedded() -> Option<Result<Payload, String>> {
    let exe = std::env::current_exe().ok()?;
    let mut file = std::fs::File::open(&exe).ok()?;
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
    if version != VERSION {
        return Some(Err(format!(
            "this program was built by another version of oxeon (format {version}, expected {VERSION})"
        )));
    }
    if len + TRAILER > size {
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
    Some(decode(&bytes).ok_or_else(|| "the program embedded in this file is damaged".to_owned()))
}

/// Runs an embedded program: calls its `main` in its sandbox.
pub fn run(payload: Result<Payload, String>) -> ExitCode {
    let payload = match payload {
        Ok(p) => p,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(2);
        }
    };
    use oxeon_runtime::{HostCall, Runtime};
    let result = Runtime::new(payload.config)
        .and_then(|rt| {
            let module = rt.load(&payload.wasm)?;
            rt.instantiate(&module)
        })
        .map_err(|e| e.to_string())
        .and_then(|mut instance| {
            let result = instance.call("main", &[]);
            // What it logged, even if it then failed.
            let calls = instance.take_host_calls();
            for call in &calls {
                if let HostCall::Log { site, args } = call
                    && let Some(site) = payload.log_sites.get(*site as usize)
                {
                    crate::print_log(site, args);
                }
            }
            result.map_err(|e| crate::failure(&e, &calls, &payload.log_sites))
        });
    match result {
        Ok(_) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{}: {message}", payload.name);
            // As a Rust program that panics.
            ExitCode::from(101)
        }
    }
}

// ---- Encoding ------------------------------------------------------------

fn encode(p: &Payload) -> Vec<u8> {
    let mut w = Writer(Vec::new());
    w.bytes(&p.wasm);
    w.str(&p.name);
    w.u64(p.config.fuel_per_instance);
    w.u64(p.config.max_memory_bytes as u64);
    match p.config.random_seed {
        Some(seed) => {
            w.u8(1);
            w.u64(seed);
        }
        None => w.u8(0),
    }
    let mut caps = p.config.capabilities;
    let allowed: Vec<&str> = Capabilities::NAMES
        .into_iter()
        .filter(|n| caps.get_mut(n).is_some_and(|v| *v))
        .collect();
    w.u32(allowed.len() as u32);
    for name in allowed {
        w.str(name);
    }
    w.u32(p.log_sites.len() as u32);
    for site in &p.log_sites {
        w.u8(level_code(site.level));
        write_pieces(&mut w, &site.pieces);
    }
    w.0
}

fn decode(bytes: &[u8]) -> Option<Payload> {
    let mut r = Reader(bytes);
    let wasm = r.bytes()?.to_vec();
    let name = r.str()?;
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
    r.0.is_empty().then_some(Payload {
        name,
        wasm,
        config,
        log_sites,
    })
}

fn write_pieces(w: &mut Writer, pieces: &[Piece]) {
    w.u32(pieces.len() as u32);
    for piece in pieces {
        match piece {
            Piece::Text(text) => {
                w.u8(0);
                w.str(text);
            }
            Piece::Arg(spec) => {
                w.u8(1);
                w.u32(spec.fill as u32);
                w.u8(match spec.align {
                    None => 0,
                    Some(Align::Left) => 1,
                    Some(Align::Center) => 2,
                    Some(Align::Right) => 3,
                });
                w.u8(spec.plus as u8 | (spec.alternate as u8) << 1 | (spec.zero as u8) << 2);
                w.opt(spec.width);
                w.opt(spec.precision);
                w.u8(kind_code(spec.kind));
            }
            Piece::Choice(choices) => {
                w.u8(2);
                w.u32(choices.len() as u32);
                for choice in choices {
                    write_pieces(w, choice);
                }
            }
        }
    }
}

/// Pieces, nested at most `depth` (an enum in an enum in ...) deep.
fn read_pieces(r: &mut Reader, depth: usize) -> Option<Vec<Piece>> {
    if depth > 64 {
        return None;
    }
    let mut pieces = Vec::new();
    for _ in 0..r.u32()? {
        pieces.push(match r.u8()? {
            0 => Piece::Text(r.str()?),
            1 => {
                let fill = char::from_u32(r.u32()?)?;
                let align = match r.u8()? {
                    0 => None,
                    1 => Some(Align::Left),
                    2 => Some(Align::Center),
                    3 => Some(Align::Right),
                    _ => return None,
                };
                let flags = r.u8()?;
                Piece::Arg(Spec {
                    fill,
                    align,
                    plus: flags & 1 != 0,
                    alternate: flags & 2 != 0,
                    zero: flags & 4 != 0,
                    width: r.opt()?,
                    precision: r.opt()?,
                    kind: kind_of(r.u8()?)?,
                })
            }
            2 => {
                let mut choices = Vec::new();
                for _ in 0..r.u32()? {
                    choices.push(read_pieces(r, depth + 1)?);
                }
                Piece::Choice(choices)
            }
            _ => return None,
        });
    }
    Some(pieces)
}

const LEVELS: [Level; 8] = [
    Level::Trace,
    Level::Debug,
    Level::Info,
    Level::Warn,
    Level::Error,
    Level::Print,
    Level::EPrint,
    Level::Panic,
];
const KINDS: [Kind; 8] = [
    Kind::Display,
    Kind::Debug,
    Kind::LowerHex,
    Kind::UpperHex,
    Kind::Binary,
    Kind::Octal,
    Kind::LowerExp,
    Kind::UpperExp,
];

fn level_code(level: Level) -> u8 {
    LEVELS.iter().position(|l| *l == level).unwrap_or(0) as u8
}

fn level_of(code: u8) -> Option<Level> {
    LEVELS.get(code as usize).copied()
}

fn kind_code(kind: Kind) -> u8 {
    KINDS.iter().position(|k| *k == kind).unwrap_or(0) as u8
}

fn kind_of(code: u8) -> Option<Kind> {
    KINDS.get(code as usize).copied()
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
    fn opt(&mut self, v: Option<usize>) {
        self.u64(v.map_or(0, |v| v as u64 + 1));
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
    fn opt(&mut self) -> Option<Option<usize>> {
        let v = self.u64()?;
        Some(if v == 0 {
            None
        } else {
            Some(usize::try_from(v - 1).ok()?)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            name: "asteroids".to_owned(),
            wasm: vec![0, 97, 115, 109, 1, 0, 0, 0],
            config,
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
        };
        let encoded = encode(&payload);
        assert_eq!(decode(&encoded), Some(payload));
        // Damage is noticed.
        assert_eq!(decode(&encoded[..encoded.len() - 1]), None);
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
}

#[cfg(test)]
mod schema_tests {
    /// `oxeon.toml`'s documented capabilities are the runtime's.
    #[test]
    fn capabilities_match_the_runtime() {
        let documented: Vec<&str> = oxeon_package::schema::CAPABILITIES
            .iter()
            .map(|c| c.0)
            .collect();
        assert_eq!(documented, oxeon_runtime::Capabilities::NAMES);
    }
}
