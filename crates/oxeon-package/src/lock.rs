//! `Oxeon.lock`: the exact commit of each git dependency, as `Cargo.lock`
//! keeps them, in the project's root. Written by oxeon, committed by
//! people: a build of the same project gets the same code.
//!
//! ```toml
//! version = 1
//!
//! [[package]]
//! name = "semver"
//! source = "git+https://github.com/x/semver?branch=dev"
//! commit = "4f1c.."
//! ```

use std::path::Path;

use serde::Deserialize;

use crate::Error;

/// The lock file's name.
pub const LOCK: &str = "Oxeon.lock";

/// Its format.
const VERSION: u32 = 1;

/// One locked dependency.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct Locked {
    pub name: String,
    /// The repository and reference ([`crate::git::GitSource::key`]).
    pub source: String,
    pub commit: String,
}

/// The contents of an `Oxeon.lock`.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    #[serde(default = "version")]
    pub version: u32,
    #[serde(default, rename = "package")]
    pub packages: Vec<Locked>,
}

fn version() -> u32 {
    VERSION
}

impl Lock {
    pub fn new(mut packages: Vec<Locked>) -> Lock {
        packages.sort();
        packages.dedup();
        Lock {
            version: VERSION,
            packages,
        }
    }

    pub fn parse(text: &str) -> Result<Lock, String> {
        let lock: Lock = toml::from_str(text).map_err(|e| e.message().to_owned())?;
        if lock.version != VERSION {
            return Err(format!(
                "it's of version {}, and this oxeon reads version {VERSION}",
                lock.version
            ));
        }
        if let Some(bad) = lock
            .packages
            .iter()
            .find(|p| !crate::git::is_commit_id(&p.commit))
        {
            return Err(format!(
                "`{}`'s commit `{}` isn't a commit id",
                bad.name, bad.commit
            ));
        }
        Ok(lock)
    }

    /// The `Oxeon.lock` at `path`, or an empty one if there's none.
    pub fn read(path: &Path) -> Result<Lock, Error> {
        match std::fs::read_to_string(path) {
            Ok(text) => Lock::parse(&text).map_err(|message| Error::at(path, message)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Lock::new(Vec::new())),
            Err(e) => Err(Error::at(path, format!("could not read it: {e}"))),
        }
    }

    /// The commit locked for the dependency `name` from `source`.
    pub fn commit(&self, name: &str, source: &str) -> Option<&str> {
        self.packages
            .iter()
            .find(|p| p.name == name && p.source == source)
            .map(|p| p.commit.as_str())
    }

    /// The file's text.
    pub fn to_text(&self) -> String {
        let mut out = String::from(
            "# Written by oxeon: the exact commit of each git dependency.\n# Commit it with the project, and change it with `oxeon update`.\n",
        );
        out += &format!("version = {VERSION}\n");
        for p in &self.packages {
            out += &format!(
                "\n[[package]]\nname = {}\nsource = {}\ncommit = {}\n",
                quoted(&p.name),
                quoted(&p.source),
                quoted(&p.commit)
            );
        }
        out
    }
}

/// `text` as a TOML string.
pub(crate) fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out += "\\\"",
            '\\' => out += "\\\\",
            c if c.is_control() => out += &format!("\\u{:04X}", c as u32),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let lock = Lock::new(vec![
            Locked {
                name: "zeta".to_owned(),
                source: "git+https://example.com/z?tag=v\"1\"".to_owned(),
                commit: "b".repeat(40),
            },
            Locked {
                name: "alpha".to_owned(),
                source: "git+https://example.com/a".to_owned(),
                commit: "a".repeat(40),
            },
        ]);
        // Sorted by name.
        assert_eq!(lock.packages[0].name, "alpha");
        let text = lock.to_text();
        assert!(text.starts_with("# Written by oxeon"), "{text}");
        assert_eq!(Lock::parse(&text), Ok(lock.clone()));
        assert_eq!(
            lock.commit("zeta", "git+https://example.com/z?tag=v\"1\""),
            Some("b".repeat(40).as_str())
        );
        assert_eq!(lock.commit("zeta", "git+https://example.com/z"), None);
    }

    #[test]
    fn bad_files() {
        assert!(
            Lock::parse("version = 2\n")
                .unwrap_err()
                .contains("version 2")
        );
        assert!(
            Lock::parse(
                "version = 1\n[[package]]\nname = \"a\"\nsource = \"git+x\"\ncommit = \"--evil\"\n"
            )
            .unwrap_err()
            .contains("isn't a commit id")
        );
        assert_eq!(Lock::parse(""), Ok(Lock::new(Vec::new())));
    }
}
