//! The host extensions the user approved (`oxeon extensions approve`), for
//! each package: `oxeon` builds a package's extensions only once they're
//! approved, since building one runs its code on this machine (build
//! scripts, procedural macros) and its code runs outside the sandbox.
//!
//! Approvals are the user's, in `$OXEON_HOME` (`~/.oxeon`), never the
//! project's: a package writes its own `Oxeon.toml` and `Oxeon.lock`, so
//! nothing in them can say it's trusted. Each is pinned to the extension's
//! source, the git commit or the crate's folder: another needs approving
//! again.
//!
//! ```toml
//! version = 1
//!
//! [[approved]]
//! package = "/home/ada/notes"
//! name = "sqlite"
//! crate = "oxeon-ext-sqlite"
//! source = "git+https://github.com/x/oxeon-ext-sqlite#4f1c.."
//! ```

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::lock::quoted;
use crate::{Error, ExtensionInfo};

/// The file's name, in `$OXEON_HOME`.
pub const APPROVALS: &str = "approved-extensions.toml";

/// Its format.
const VERSION: u32 = 1;

/// One extension a package may build and run.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    /// The package's folder (links followed).
    pub package: String,
    /// The extension's name in the package's `[extensions]`.
    pub name: String,
    /// Its crate's name.
    #[serde(rename = "crate")]
    pub crate_name: String,
    /// Its source ([`ExtensionInfo::pinned_source`]: a `path` one's with
    /// the hash of its files).
    pub source: String,
}

impl Approval {
    /// The approval of `ext` as it is now for the package in `package`
    /// (a `path` one's files are read and hashed).
    pub fn of(package: &Path, ext: &ExtensionInfo) -> Result<Approval, String> {
        Ok(Approval::with_source(package, ext, ext.pinned_source()?))
    }

    /// The approval of `ext` from `source` for the package in `package`.
    pub fn with_source(package: &Path, ext: &ExtensionInfo, source: String) -> Approval {
        Approval {
            package: package.display().to_string(),
            name: ext.name.clone(),
            crate_name: ext.crate_name.clone(),
            source,
        }
    }
}

/// The contents of the approvals file.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Approvals {
    #[serde(default = "version")]
    pub version: u32,
    #[serde(default)]
    pub approved: Vec<Approval>,
}

fn version() -> u32 {
    VERSION
}

impl Default for Approvals {
    fn default() -> Approvals {
        Approvals {
            version: VERSION,
            approved: Vec::new(),
        }
    }
}

impl Approvals {
    /// Its place: `$OXEON_HOME/approved-extensions.toml`.
    pub fn path() -> Result<PathBuf, String> {
        Ok(crate::git::oxeon_home()?.join(APPROVALS))
    }

    pub fn parse(text: &str) -> Result<Approvals, String> {
        let mut approvals: Approvals = toml::from_str(text).map_err(|e| e.message().to_owned())?;
        if approvals.version != VERSION {
            return Err(format!(
                "it's of version {}, and this oxeon reads version {VERSION}",
                approvals.version
            ));
        }
        approvals.approved.sort();
        Ok(approvals)
    }

    /// The file at `path`, or no approvals if there's none.
    pub fn read(path: &Path) -> Result<Approvals, Error> {
        match std::fs::read_to_string(path) {
            Ok(text) => Approvals::parse(&text).map_err(|message| Error::at(path, message)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Approvals::default()),
            Err(e) => Err(Error::at(path, format!("could not read it: {e}"))),
        }
    }

    /// Whether `approval` (an extension as it is now, [`Approval::of`])
    /// was approved: for the same package, crate and source.
    pub fn allows(&self, approval: &Approval) -> bool {
        self.approved.contains(approval)
    }

    /// Approves `new`, in place of what was approved for its package and
    /// name before. Whether it wasn't approved already.
    pub fn approve(&mut self, new: Approval) -> bool {
        if self.approved.contains(&new) {
            return false;
        }
        self.approved
            .retain(|a| !(a.package == new.package && a.name == new.name));
        self.approved.push(new);
        self.approved.sort();
        true
    }

    /// The file's text.
    pub fn to_text(&self) -> String {
        let mut out = String::from(
            "# Written by `oxeon extensions approve`: the host extensions each package may\n# build and run on this machine, pinned to their source. Yours, not a project's.\n",
        );
        out += &format!("version = {VERSION}\n");
        for a in &self.approved {
            out += &format!(
                "\n[[approved]]\npackage = {}\nname = {}\ncrate = {}\nsource = {}\n",
                quoted(&a.package),
                quoted(&a.name),
                quoted(&a.crate_name),
                quoted(&a.source)
            );
        }
        out
    }

    /// Writes the file at `path`, whole or not at all. Not locked: of two
    /// `oxeon extensions approve` at once (each reads, changes, writes),
    /// the later rename wins and the other's approval is lost, which only
    /// refuses a build until it's approved again.
    pub fn write(&self, path: &Path) -> Result<(), Error> {
        let fail = |e: std::io::Error| Error::at(path, format!("could not write it: {e}"));
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(fail)?;
        }
        let part = path.with_extension(format!("{}.part", std::process::id()));
        // A new file, never through a link left in its place.
        let _ = std::fs::remove_file(&part);
        {
            // Closed at the end of this block, before the rename.
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&part)
                .map_err(fail)?;
            std::io::Write::write_all(&mut file, self.to_text().as_bytes()).map_err(fail)?;
        }
        std::fs::rename(&part, path).map_err(|e| {
            let _ = std::fs::remove_file(&part);
            fail(e)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GitOrigin;

    /// `ext`'s approval by its source id, without reading its folder.
    fn of(package: &Path, ext: &ExtensionInfo) -> Approval {
        Approval::with_source(package, ext, ext.source_id())
    }

    fn ext(name: &str, git: Option<&str>) -> ExtensionInfo {
        ExtensionInfo {
            name: name.to_owned(),
            crate_name: format!("oxeon-ext-{name}"),
            version: "0.1.0".to_owned(),
            dir: PathBuf::from(format!("/src/{name}")),
            git: git.map(|commit| GitOrigin {
                url: "https://example.com/\"x\"".to_owned(),
                commit: commit.to_owned(),
            }),
        }
    }

    #[test]
    fn round_trip() {
        let app = Path::new("/home/ada/app");
        let mut approvals = Approvals::default();
        let sqlite = ext("sqlite", Some(&"a".repeat(40)));
        assert!(!approvals.allows(&of(app, &sqlite)));
        assert!(approvals.approve(of(app, &sqlite)));
        assert!(approvals.approve(of(app, &ext("test", None))));
        assert!(!approvals.approve(of(app, &sqlite)));
        let text = approvals.to_text();
        assert!(
            text.starts_with("# Written by `oxeon extensions approve`"),
            "{text}"
        );
        assert!(
            text.contains(&format!(
                "name = \"sqlite\"\ncrate = \"oxeon-ext-sqlite\"\nsource = \"git+https://example.com/\\\"x\\\"#{}\"\n",
                "a".repeat(40)
            )),
            "{text}"
        );
        assert!(text.contains("source = \"path+/src/test\"\n"), "{text}");
        let read = Approvals::parse(&text).unwrap();
        assert_eq!(read, approvals);
        assert!(read.allows(&of(app, &sqlite)) && read.allows(&of(app, &ext("test", None))));
        // Another package, commit, folder or crate isn't approved.
        assert!(!read.allows(&of(Path::new("/home/ada/other"), &sqlite)));
        let moved = ext("sqlite", Some(&"b".repeat(40)));
        assert!(!read.allows(&of(app, &moved)));
        let elsewhere = ExtensionInfo {
            dir: PathBuf::from("/elsewhere/test"),
            ..ext("test", None)
        };
        assert!(!read.allows(&of(app, &elsewhere)));
        let renamed = ExtensionInfo {
            crate_name: "oxeon-ext-other".to_owned(),
            ..ext("test", None)
        };
        assert!(!read.allows(&of(app, &renamed)));
        // Approving the new commit replaces the old.
        let mut again = read.clone();
        assert!(again.approve(of(app, &moved)));
        assert_eq!(again.approved.len(), 2);
        assert!(again.allows(&of(app, &moved)) && !again.allows(&of(app, &sqlite)));
    }

    #[test]
    fn shown_sources() {
        let git = ext("sqlite", Some(&"a".repeat(40)));
        assert_eq!(git.origin(), "https://example.com/\"x\"#aaaaaaaa");
        let path = ExtensionInfo {
            dir: PathBuf::from("/src/a\u{1b}[2Jb"),
            ..ext("test", None)
        };
        assert_eq!(path.origin(), "/src/a\\u{1b}[2Jb");
        assert_eq!(path.source_id(), "path+/src/a\u{1b}[2Jb");
    }

    #[test]
    fn files() {
        assert_eq!(Approvals::parse(""), Ok(Approvals::default()));
        assert!(
            Approvals::parse("version = 2\n")
                .unwrap_err()
                .contains("version 2")
        );
        assert!(Approvals::parse("[[approved]]\nname = \"x\"\n").is_err());
        let dir = std::env::temp_dir().join(format!("oxeon-approvals-{}", std::process::id()));
        let path = dir.join("home").join(APPROVALS);
        assert_eq!(Approvals::read(&path), Ok(Approvals::default()));
        let mut approvals = Approvals::default();
        approvals.approve(of(Path::new("/p"), &ext("test", None)));
        approvals.write(&path).unwrap();
        assert_eq!(Approvals::read(&path), Ok(approvals));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn content_hash() {
        let dir = std::env::temp_dir().join(format!("oxeon-ext-hash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\n").unwrap();
        std::fs::write(dir.join("src/lib.rs"), "").unwrap();
        let hash = |d: &Path| crate::extension::content_hash(d).unwrap();
        let first = hash(&dir);
        assert_eq!(first.len(), 64);
        assert_eq!(hash(&dir), first);
        // `target/` and `.git/` at the top don't count.
        std::fs::create_dir_all(dir.join("target/debug")).unwrap();
        std::fs::write(dir.join("target/debug/x"), "x").unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join(".git/HEAD"), "x").unwrap();
        assert_eq!(hash(&dir), first);
        // A changed, new or moved file does.
        std::fs::write(dir.join("build.rs"), "fn main() {}").unwrap();
        let built = hash(&dir);
        assert_ne!(built, first);
        std::fs::write(dir.join("build.rs"), "fn main() { }").unwrap();
        assert_ne!(hash(&dir), built);
        std::fs::remove_file(dir.join("build.rs")).unwrap();
        assert_eq!(hash(&dir), first);
        std::fs::create_dir_all(dir.join("src/target")).unwrap();
        std::fs::write(dir.join("src/target/a.rs"), "").unwrap();
        assert_ne!(hash(&dir), first);
        std::fs::remove_dir_all(dir.join("src/target")).unwrap();
        std::fs::rename(dir.join("src/lib.rs"), dir.join("src/main.rs")).unwrap();
        assert_ne!(hash(&dir), first);
        // A symbolic link is refused.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/hostname", dir.join("src/link.rs")).unwrap();
            let err = crate::extension::content_hash(&dir).unwrap_err();
            assert!(err.contains("is a symbolic link"), "{err}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
