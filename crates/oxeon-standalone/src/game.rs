//! A game for `oxeon-game`, the runner games written in Oxeon run on
//! (docs/PROGRAMS.md, section 8): what `oxeon run` gives it, in a file the
//! runner watches. `oxeon` writes the file again with each new version of
//! the game's module, and the runner reloads the game, as a mod reloads.
//! (A built game, `oxeon build`'s, carries its own in its payload, as a
//! program does: [`crate::GameInfo`].)
//!
//! The file:
//!
//! ```text
//! MAGIC (8 bytes), format (u32 LE), the oxeon that wrote it,
//! the game: its name, title, window size and assets folder,
//! its sandbox's settings, what it may reach of the operating system,
//! the shared names of its dependencies (as `oxeon` compiled it),
//! the module (with its metadata), its native code (compiled ahead of time),
//! the file's signature (HMAC-SHA256 of all of the above, 32 bytes)
//! ```
//!
//! The native code runs as it is, so the runner loads only a file signed
//! with the key `oxeon` gave it ([`RunKey`], in its environment, which it
//! then forgets): a game granted the folder the file is in can't write a
//! version of its own.
//!
//! The environment variables it may read are kept by name only: the runner
//! reads their values from its own environment, which it has from `oxeon`,
//! so no value is written to the disk.

use std::path::{Path, PathBuf};

use oxeon_runtime::{DirGrant, OsGrants, ProcessGrant, RuntimeConfig};
use sha2::{Digest, Sha256};

use crate::{Reader, RunnerMarker, Writer, read_config, write_config};

const MAGIC: &[u8; 8] = b"OXEONGAM";

/// The file's format. 2: the native code, then the signature, at its end.
/// 3: the shared names of its dependencies, before the module.
pub const FORMAT: u32 = 3;

/// What `oxeon-game` says it is, in its file, as `oxeon-standalone` says
/// it with [`crate::MARKER`]: `oxeon build` reads it to put a game on it.
/// Its format is the payload's ([`crate::VERSION`]; a test checks).
pub const MARKER: &str = concat!(
    "OXEON-GAME-RUNNER v",
    env!("CARGO_PKG_VERSION"),
    " format 12 for ",
    env!("OXEON_RUNNER_PLATFORM"),
    "\n"
);

/// What the game runner whose file is `bytes` says it is ([`MARKER`]), if
/// it is one.
pub fn runner_marker(bytes: &[u8]) -> Option<RunnerMarker> {
    // Made here, so that only a runner's file has the whole marker.
    crate::marker_in(bytes, &["OXEON-GAME", "-RUNNER v"].concat())
}

/// The environment variable `oxeon run` gives the runner the key in.
pub const KEY_VAR: &str = "OXEON_GAME_KEY";

/// The key a game's file is signed with: made by `oxeon run` for one run,
/// and given to the runner in [`KEY_VAR`].
#[derive(Clone, PartialEq, Eq)]
pub struct RunKey([u8; 32]);

impl std::fmt::Debug for RunKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RunKey(..)")
    }
}

impl RunKey {
    /// A new key, from the system's randomness.
    pub fn random() -> Result<RunKey, String> {
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|e| format!("could not make a key for the game: {e}"))?;
        Ok(RunKey(key))
    }

    /// As [`KEY_VAR`] holds it: hexadecimal.
    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The key `text` ([`RunKey::to_hex`]'s) is.
    pub fn from_hex(text: &str) -> Option<RunKey> {
        let text = text.trim();
        if text.len() != 64 || !text.is_ascii() {
            return None;
        }
        let mut key = [0u8; 32];
        for (i, b) in key.iter_mut().enumerate() {
            *b = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(RunKey(key))
    }

    /// HMAC-SHA256 (RFC 2104) of `data` with this key.
    fn sign(&self, data: &[u8]) -> [u8; 32] {
        let mut block = [0u8; 64];
        block[..32].copy_from_slice(&self.0);
        let pad = |byte: u8| block.map(|b| b ^ byte);
        let inner = Sha256::new()
            .chain_update(pad(0x36))
            .chain_update(data)
            .finalize();
        Sha256::new()
            .chain_update(pad(0x5c))
            .chain_update(inner)
            .finalize()
            .into()
    }

    /// Whether `tag` is `data`'s signature, compared in constant time.
    fn verify(&self, data: &[u8], tag: &[u8]) -> bool {
        tag.len() == 32
            && self
                .sign(data)
                .iter()
                .zip(tag)
                .fold(0u8, |d, (a, b)| d | (a ^ b))
                == 0
    }
}

/// A game to run, as `oxeon run` hands it to `oxeon-game`.
#[derive(Debug, Clone, PartialEq)]
pub struct GameRun {
    /// The version of oxeon that wrote it, which the runner must be.
    pub built_by: String,
    /// The package's name.
    pub name: String,
    /// `[game]`'s: the window's title and size.
    pub title: String,
    pub width: u32,
    pub height: u32,
    /// The folder its assets are loaded from (`AssetServer::load`).
    pub assets: PathBuf,
    /// Its `[sandbox]`'s settings, for each call of its systems.
    pub config: RuntimeConfig,
    /// What it may reach of the operating system, found as `oxeon run`
    /// finds a program's.
    pub os: OsGrants,
    /// The names its dependencies' types are shared under
    /// (`common@0.1#9f3c..`), from `oxeon`'s compile: the module may use
    /// those, and no other (its own list isn't taken).
    pub shared: Vec<String>,
    /// The game's module, with its metadata
    /// (`oxeon_compiler::metadata::embed`).
    pub module: Vec<u8>,
    /// Its native code, compiled ahead of time with `config`'s settings
    /// (`Runtime::precompile`): the runner has no compiler.
    pub code: Vec<u8>,
}

/// A path, as the file keeps it: Unicode.
fn path_text<'p>(path: &'p Path, what: &str) -> Result<&'p str, String> {
    path.to_str().ok_or_else(|| {
        format!(
            "the {what} `{}` isn't a Unicode path, which `oxeon run` needs for games",
            path.display()
        )
    })
}

impl GameRun {
    /// The file, signed with `key`.
    pub fn encode(&self, key: &RunKey) -> Result<Vec<u8>, String> {
        let mut w = Writer(MAGIC.to_vec());
        w.u32(FORMAT);
        w.str(&self.built_by);
        w.str(&self.name);
        w.str(&self.title);
        w.u32(self.width);
        w.u32(self.height);
        w.str(path_text(&self.assets, "assets folder")?);
        write_config(&mut w, &self.config);
        let os = &self.os;
        let strs = |w: &mut Writer, list: &mut dyn Iterator<Item = &str>| {
            let list: Vec<&str> = list.collect();
            w.u32(list.len() as u32);
            for s in list {
                w.str(s);
            }
        };
        strs(&mut w, &mut os.args.iter().map(String::as_str));
        strs(&mut w, &mut os.env.iter().map(|(k, _)| k.as_str()));
        for flag in [os.stdin, os.clock, os.terminal] {
            w.u8(flag as u8);
        }
        w.u32(os.dirs.len() as u32);
        for d in &os.dirs {
            w.str(path_text(&d.host, "folder")?);
            w.str(&d.guest);
            w.u8(d.write as u8);
        }
        strs(&mut w, &mut os.connect.iter().map(String::as_str));
        strs(&mut w, &mut os.listen.iter().map(String::as_str));
        w.u32(os.threads as u32);
        w.u32(os.process.len() as u32);
        for p in &os.process {
            w.str(&p.name);
            match &p.path {
                None => w.u8(0),
                Some(path) => {
                    w.u8(1);
                    w.str(path_text(path, "program")?);
                }
            }
        }
        strs(&mut w, &mut os.extensions.iter().map(String::as_str));
        strs(&mut w, &mut self.shared.iter().map(String::as_str));
        w.bytes(&self.module);
        w.bytes(&self.code);
        let tag = key.sign(&w.0);
        w.0.extend_from_slice(&tag);
        Ok(w.0)
    }

    /// What [`GameRun::encode`] wrote, if this version of oxeon wrote it
    /// and signed it with `key`.
    pub fn decode(bytes: &[u8], key: &RunKey) -> Result<GameRun, String> {
        let Some(rest) = bytes.strip_prefix(MAGIC.as_slice()) else {
            return Err("this isn't a game `oxeon run` wrote".to_owned());
        };
        let mut r = Reader(rest);
        let damaged = || "the game's file is damaged".to_owned();
        let format = r.u32().ok_or_else(damaged)?;
        let built_by = r.str().ok_or_else(damaged)?;
        let ours = env!("CARGO_PKG_VERSION");
        if format != FORMAT || built_by != ours {
            return Err(format!(
                "the game was compiled by oxeon {built_by}, and this runner is oxeon-game {ours}: install the same version of both (`cargo install oxeon-cli oxeon-game`)"
            ));
        }
        // Nothing more is read from a file `oxeon` didn't sign.
        let Some(signed) = bytes.len().checked_sub(32) else {
            return Err(damaged());
        };
        if !key.verify(&bytes[..signed], &bytes[signed..]) {
            return Err(
                "the game's file isn't the one `oxeon run` wrote for this run: run the game with `oxeon run`"
                    .to_owned(),
            );
        }
        let mut r = Reader(&r.0[..r.0.len() - 32]);
        Self::decode_rest(&mut r, built_by).ok_or_else(damaged)
    }

    fn decode_rest(r: &mut Reader, built_by: String) -> Option<GameRun> {
        let name = r.str()?;
        let title = r.str()?;
        let width = r.u32()?;
        let height = r.u32()?;
        let assets = PathBuf::from(r.str()?);
        let config = read_config(r)?;
        let strs =
            |r: &mut Reader| -> Option<Vec<String>> { (0..r.u32()?).map(|_| r.str()).collect() };
        let args = strs(r)?;
        // The values, from here: `oxeon` passed its environment on.
        let env = strs(r)?
            .into_iter()
            .filter_map(|k| std::env::var(&k).ok().map(|v| (k, v)))
            .collect();
        let [stdin, clock, terminal] = [r.u8()? != 0, r.u8()? != 0, r.u8()? != 0];
        let mut dirs = Vec::new();
        for _ in 0..r.u32()? {
            dirs.push(DirGrant {
                host: PathBuf::from(r.str()?),
                guest: r.str()?,
                write: r.u8()? != 0,
            });
        }
        let connect = strs(r)?;
        let listen = strs(r)?;
        let threads = r.u32()? as usize;
        let mut process = Vec::new();
        for _ in 0..r.u32()? {
            let name = r.str()?;
            let path = match r.u8()? {
                0 => None,
                1 => Some(PathBuf::from(r.str()?)),
                _ => return None,
            };
            process.push(ProcessGrant { name, path });
        }
        let extensions = strs(r)?;
        let shared = strs(r)?;
        let module = r.bytes()?.to_vec();
        let code = r.bytes()?.to_vec();
        r.0.is_empty().then_some(GameRun {
            built_by,
            name,
            title,
            width,
            height,
            assets,
            config,
            os: OsGrants {
                args,
                env,
                stdin,
                clock,
                dirs,
                connect,
                listen,
                threads,
                terminal,
                process,
                extensions,
                plugin: None,
            },
            shared,
            module,
            code,
        })
    }

    /// Writes it to `path`, signed with `key`, replacing what's there all
    /// at once: the runner reading it never finds half a file.
    pub fn write(&self, path: &Path, key: &RunKey) -> Result<(), String> {
        let bytes = self.encode(key)?;
        let part = path.with_extension("part");
        let failed = |e: std::io::Error| format!("could not write `{}`: {e}", part.display());
        // A new file, never what's there: a game granted this folder could
        // have left a link by that name, to a file of the user's.
        match std::fs::remove_file(&part) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(failed(e)),
            _ => {}
        }
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)
            .and_then(|mut f| std::io::Write::write_all(&mut f, &bytes))
            .map_err(failed)?;
        // Windows refuses to replace a file while the runner reads it: a
        // moment later, it can.
        let mut tries = 0;
        loop {
            match std::fs::rename(&part, path) {
                Ok(()) => return Ok(()),
                Err(_) if tries < 20 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(e) => return Err(format!("could not write `{}`: {e}", path.display())),
            }
        }
    }

    /// The game in the file `path`, signed with `key`.
    pub fn read(path: &Path, key: &RunKey) -> Result<GameRun, String> {
        let bytes =
            std::fs::read(path).map_err(|e| format!("could not read `{}`: {e}", path.display()))?;
        GameRun::decode(&bytes, key).map_err(|e| format!("`{}`: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game() -> GameRun {
        GameRun {
            built_by: env!("CARGO_PKG_VERSION").to_owned(),
            name: "dodge".to_owned(),
            title: "Dodge".to_owned(),
            width: 800,
            height: 600,
            assets: PathBuf::from("game").join("assets"),
            config: RuntimeConfig {
                fuel_per_instance: 1234,
                random_seed: Some(7),
                ..RuntimeConfig::default()
            },
            os: OsGrants {
                plugin: None,
                args: vec!["dodge".to_owned(), "--easy".to_owned()],
                env: Vec::new(),
                stdin: false,
                clock: true,
                dirs: vec![DirGrant {
                    host: PathBuf::from("game").join("data"),
                    guest: "data".to_owned(),
                    write: true,
                }],
                connect: vec!["example.com:443".to_owned()],
                listen: Vec::new(),
                threads: 0,
                terminal: false,
                process: vec![ProcessGrant {
                    name: "git".to_owned(),
                    path: None,
                }],
                extensions: Vec::new(),
            },
            shared: vec!["common@0.1#3fa0c1d2e4b5a697".to_owned()],
            module: vec![0, 97, 115, 109],
            code: vec![1, 2, 3],
        }
    }

    fn key() -> RunKey {
        RunKey::from_hex(&"07".repeat(32)).unwrap()
    }

    /// A game reads back as it was written.
    #[test]
    fn round_trip() {
        let game = game();
        assert_eq!(
            GameRun::decode(&game.encode(&key()).unwrap(), &key()),
            Ok(game)
        );
    }

    /// Only a file signed with the run's key is read: one changed after,
    /// or signed with another key, isn't.
    #[test]
    fn signed() {
        let bytes = game().encode(&key()).unwrap();
        let other = RunKey::random().unwrap();
        assert_ne!(other, key());
        let unsigned = "the game's file isn't the one `oxeon run` wrote for this run: run the game with `oxeon run`";
        assert_eq!(GameRun::decode(&bytes, &other).unwrap_err(), unsigned);
        let mut changed = bytes.clone();
        let at = changed.len() - 40;
        changed[at] ^= 1;
        assert_eq!(GameRun::decode(&changed, &key()).unwrap_err(), unsigned);
        assert_eq!(RunKey::from_hex(&key().to_hex()), Some(key()));
        assert_eq!(RunKey::from_hex("07"), None);
        assert_eq!(format!("{:?}", key()), "RunKey(..)");
        // HMAC-SHA256's, as RFC 4231 gives it (test case 1: a 20-byte key,
        // padded with zeros as ours is).
        let rfc = RunKey({
            let mut k = [0u8; 32];
            k[..20].fill(0x0b);
            k
        });
        let tag: String = rfc
            .sign(b"Hi There")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(
            tag,
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
    }

    /// The game runner's marker says this version and the payload's
    /// format, and isn't `oxeon-standalone`'s.
    #[test]
    fn marker() {
        let file = format!("runner {MARKER}more");
        assert_eq!(
            runner_marker(file.as_bytes()),
            Some(RunnerMarker {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                format: crate::VERSION,
                platform: Some(crate::platform()),
            })
        );
        assert_eq!(crate::runner_marker(file.as_bytes()), None);
        assert_eq!(runner_marker(crate::MARKER.as_bytes()), None);
    }

    /// The environment's values aren't written: the runner reads them from
    /// its own environment.
    #[test]
    fn variables_by_name_only() {
        let mut game = game();
        game.os.env = vec![("OXEON_GAME_RUN_TEST_UNSET".to_owned(), "secret".to_owned())];
        let bytes = game.encode(&key()).unwrap();
        assert!(!bytes.windows(6).any(|w| w == b"secret"));
        assert!(GameRun::decode(&bytes, &key()).unwrap().os.env.is_empty());
    }

    /// A link left where the file is written first isn't followed: the
    /// file it names stays as it was.
    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        let dir = std::env::temp_dir().join(format!("oxeon-game-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let victim = dir.join("victim.txt");
        std::fs::write(&victim, "mine").unwrap();
        std::os::unix::fs::symlink(&victim, dir.join("fall.part")).unwrap();
        let file = dir.join("fall.run");
        game().write(&file, &key()).unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "mine");
        assert_eq!(GameRun::read(&file, &key()), Ok(game()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Another version's file, or another kind of file, is refused, saying
    /// why.
    #[test]
    fn refused() {
        let mut game = game();
        game.built_by = "0.0.1".to_owned();
        let e = GameRun::decode(&game.encode(&key()).unwrap(), &key()).unwrap_err();
        assert!(e.contains("compiled by oxeon 0.0.1"), "{e}");
        assert!(GameRun::decode(b"OXEONRUN", &key()).is_err());
        assert_eq!(
            GameRun::decode(b"OXEONGAM\x02\0\0\0", &key()).unwrap_err(),
            "the game's file is damaged"
        );
    }
}
