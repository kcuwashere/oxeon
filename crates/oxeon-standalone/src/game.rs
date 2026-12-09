//! A game for `oxeon-game`, the runner games written in Oxeon run on
//! (docs/PROGRAMS.md, section 8): what `oxeon run` gives it, in a file the
//! runner watches. `oxeon` writes the file again with each new version of
//! the game's module, and the runner reloads the game, as a mod reloads.
//!
//! The file:
//!
//! ```text
//! MAGIC (8 bytes), format (u32 LE), the oxeon that wrote it,
//! the game: its name, title, window size and assets folder,
//! its sandbox's settings, what it may reach of the operating system,
//! the module (with its metadata)
//! ```
//!
//! The environment variables it may read are kept by name only: the runner
//! reads their values from its own environment, which it has from `oxeon`,
//! so no value is written to the disk.

use std::path::{Path, PathBuf};

use oxeon_runtime::{DirGrant, OsGrants, ProcessGrant, RuntimeConfig};

use crate::{Reader, Writer, read_config, write_config};

const MAGIC: &[u8; 8] = b"OXEONGAM";

/// The file's format.
pub const FORMAT: u32 = 1;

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
    /// The game's module, with its metadata
    /// (`oxeon_compiler::metadata::embed`).
    pub module: Vec<u8>,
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
    pub fn encode(&self) -> Result<Vec<u8>, String> {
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
        w.bytes(&self.module);
        Ok(w.0)
    }

    /// What [`GameRun::encode`] wrote, if this version of oxeon wrote it.
    pub fn decode(bytes: &[u8]) -> Result<GameRun, String> {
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
        let module = r.bytes()?.to_vec();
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
            },
            module,
        })
    }

    /// Writes it to `path`, replacing what's there all at once: the runner
    /// reading it never finds half a file.
    pub fn write(&self, path: &Path) -> Result<(), String> {
        let bytes = self.encode()?;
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

    /// The game in the file `path`.
    pub fn read(path: &Path) -> Result<GameRun, String> {
        let bytes =
            std::fs::read(path).map_err(|e| format!("could not read `{}`: {e}", path.display()))?;
        GameRun::decode(&bytes).map_err(|e| format!("`{}`: {e}", path.display()))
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
            module: vec![0, 97, 115, 109],
        }
    }

    /// A game reads back as it was written.
    #[test]
    fn round_trip() {
        let game = game();
        assert_eq!(GameRun::decode(&game.encode().unwrap()), Ok(game));
    }

    /// The environment's values aren't written: the runner reads them from
    /// its own environment.
    #[test]
    fn variables_by_name_only() {
        let mut game = game();
        game.os.env = vec![("OXEON_GAME_RUN_TEST_UNSET".to_owned(), "secret".to_owned())];
        let bytes = game.encode().unwrap();
        assert!(!bytes.windows(6).any(|w| w == b"secret"));
        assert!(GameRun::decode(&bytes).unwrap().os.env.is_empty());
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
        game().write(&file).unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "mine");
        assert_eq!(GameRun::read(&file), Ok(game()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Another version's file, or another kind of file, is refused, saying
    /// why.
    #[test]
    fn refused() {
        let mut game = game();
        game.built_by = "0.0.1".to_owned();
        let e = GameRun::decode(&game.encode().unwrap()).unwrap_err();
        assert!(e.contains("compiled by oxeon 0.0.1"), "{e}");
        assert!(GameRun::decode(b"OXEONRUN").is_err());
        let mut bytes = self::game().encode().unwrap();
        bytes.pop();
        assert_eq!(
            GameRun::decode(&bytes).unwrap_err(),
            "the game's file is damaged"
        );
    }
}
