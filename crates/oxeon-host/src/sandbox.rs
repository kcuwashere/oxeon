//! What a program may reach, as an extension sees it (docs/PROGRAMS.md,
//! section 7, step 5): the directories its sandbox grants, named as the
//! program's `std::fs` names them, its memory limit and whether its fuel
//! is limited. An extension that opens files takes their places from
//! [`Sandbox::resolve`], so it opens nothing the program couldn't open
//! itself.

use std::path::{Component, Path, PathBuf};

/// A program's sandbox, given to [`crate::Extension::state`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sandbox {
    /// The directories it may use, each once (a directory granted for
    /// reading and for writing is one, for writing).
    pub dirs: Vec<SandboxDir>,
    /// The most memory the program may have, in bytes: what an extension
    /// keeps for it should stay within it too.
    pub max_memory: usize,
    /// Whether its fuel is limited (it isn't granted `fuel =
    /// "unlimited"`): fuel doesn't count an extension's work, so an
    /// extension bounds a long call itself then.
    pub fuel_limited: bool,
}

/// A directory a program may use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxDir {
    /// Where it is on the machine, canonical (no link on the way).
    pub host: PathBuf,
    /// The name the program uses for it (`data`, `.`).
    pub guest: String,
    pub write: bool,
}

/// Why a path was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// It isn't in a directory the program may use.
    Outside,
    /// It's in one the program may only read, and writing was asked for.
    ReadOnly,
    /// It names `..`, or something only another system's paths mean (`\`,
    /// a drive).
    Escapes,
    /// A link is on its way (or is the file itself).
    Link,
    /// For [`Sandbox::resolve_top`]: it isn't directly in a granted
    /// directory, or that directory is inside another the program may
    /// write.
    NotTop,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Refused::Outside => "outside the directories the program may use",
            Refused::ReadOnly => "in a directory the program may only read",
            Refused::Escapes => "a path that leaves its directory",
            Refused::Link => "a path through a link",
            Refused::NotTop => {
                "not directly in a granted directory (or in one inside another the program may write)"
            }
        })
    }
}

impl std::error::Error for Refused {}

impl SandboxDir {
    /// A directory as granted, with its place on the machine made
    /// canonical (an error if it can't be: it doesn't exist, say).
    pub fn new(host: &Path, guest: &str, write: bool) -> std::io::Result<SandboxDir> {
        Ok(SandboxDir {
            host: std::fs::canonicalize(host)?,
            guest: clean(guest).to_owned(),
            write,
        })
    }
}

/// `path` as the program's `std::fs` takes it: without leading `./`s and
/// trailing `/`s.
fn clean(path: &str) -> &str {
    let mut p = path;
    while let Some(rest) = p.strip_prefix("./") {
        p = rest;
    }
    while p.len() > 1 {
        match p.strip_suffix('/') {
            Some(rest) => p = rest,
            None => break,
        }
    }
    p
}

impl Sandbox {
    /// Where on the machine the program's `path` is, as its `std::fs` would
    /// open it: in the granted directory with the longest name `path` starts
    /// with. Refused: a path in none, one in a directory granted only for
    /// reading when `write` is asked for, `..` or an absolute path, and a
    /// path with a link on its way (the file itself included) as it is now.
    /// A file that doesn't exist yet is fine (to be made); what's checked is
    /// what exists.
    pub fn resolve(&self, path: &str, write: bool) -> Result<PathBuf, Refused> {
        self.find(path, write, true).map(|(_, p)| p)
    }

    /// As [`Sandbox::resolve`] for reading, but with links on the way
    /// left for the caller to follow and check (the result names the
    /// place as the program named it): for a place handed to something
    /// outside the sandbox, which follows them (a child's `current_dir`).
    pub fn resolve_followed(&self, path: &str) -> Result<PathBuf, Refused> {
        self.find(path, false, false).map(|(_, p)| p)
    }

    /// As [`Sandbox::resolve`], for a file opened by name more than once
    /// (a database and the files beside it, which SQLite opens itself):
    /// it must be directly in a granted directory, and that directory must
    /// not be inside another the program may write, so that no folder on
    /// its way is one the program could replace with a link in between.
    pub fn resolve_top(&self, path: &str, write: bool) -> Result<PathBuf, Refused> {
        let (dir, place) = self.find(path, write, true)?;
        if place.parent() != Some(dir.host.as_path()) {
            return Err(Refused::NotTop);
        }
        let inside_writable = self
            .dirs
            .iter()
            .any(|d| d.write && d.host != dir.host && dir.host.starts_with(&d.host));
        if inside_writable {
            return Err(Refused::NotTop);
        }
        Ok(place)
    }

    fn find(
        &self,
        path: &str,
        write: bool,
        no_links: bool,
    ) -> Result<(&SandboxDir, PathBuf), Refused> {
        let path = clean(path);
        let mut best: Option<(&SandboxDir, &str)> = None;
        for dir in &self.dirs {
            let rest = if dir.guest == "." {
                Some(path)
            } else if path == dir.guest {
                Some(".")
            } else {
                path.strip_prefix(dir.guest.as_str())
                    .and_then(|after| after.strip_prefix('/'))
            };
            if let Some(rest) = rest
                && best.is_none_or(|(b, _)| dir.guest.len() > b.guest.len())
            {
                best = Some((dir, rest));
            }
        }
        let (dir, rest) = best.ok_or(Refused::Outside)?;
        if write && !dir.write {
            return Err(Refused::ReadOnly);
        }
        // (Under `.`, an absolute path: the program's `std::fs` refuses it.)
        if rest.starts_with('/') {
            return Err(Refused::Escapes);
        }
        let mut place = dir.host.clone();
        for part in rest.split('/') {
            if part.is_empty() || part == "." {
                continue;
            }
            // Only a plain name: not `..`, and nothing another system reads
            // as a separator, a drive or a root (`a\..\b`, `C:x`).
            let plain = !part.contains(['\\', ':', '\0'])
                && matches!(
                    Path::new(part).components().collect::<Vec<_>>().as_slice(),
                    [Component::Normal(_)]
                );
            if !plain {
                return Err(Refused::Escapes);
            }
            place.push(part);
            if !no_links {
                continue;
            }
            match std::fs::symlink_metadata(&place) {
                Ok(meta) if meta.file_type().is_symlink() => return Err(Refused::Link),
                _ => {}
            }
        }
        Ok((dir, place))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("oxeon-sandbox-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sandbox(dirs: &[(&Path, &str, bool)]) -> Sandbox {
        Sandbox {
            dirs: dirs
                .iter()
                .map(|(h, g, w)| SandboxDir::new(h, g, *w).unwrap())
                .collect(),
            max_memory: 1 << 20,
            fuel_limited: true,
        }
    }

    #[test]
    fn names_paths_as_std_fs_does() {
        let root = temp("names");
        std::fs::create_dir_all(root.join("data/sub")).unwrap();
        let data = std::fs::canonicalize(root.join("data")).unwrap();
        let s = sandbox(&[(&root.join("data"), "data", true)]);
        assert_eq!(s.resolve("data/notes.db", true), Ok(data.join("notes.db")));
        assert_eq!(
            s.resolve("./data/sub/x", false),
            Ok(data.join("sub").join("x"))
        );
        assert_eq!(s.resolve("data/", false), Ok(data.clone()));
        assert_eq!(s.resolve("other/x", false), Err(Refused::Outside));
        assert_eq!(s.resolve("database", false), Err(Refused::Outside));
        assert_eq!(s.resolve("data/../x", false), Err(Refused::Escapes));
        assert_eq!(s.resolve("data/a\\..\\..\\x", false), Err(Refused::Escapes));
        assert_eq!(s.resolve("/etc/passwd", false), Err(Refused::Outside));
        // The longest granted name wins, with its own permission.
        let s = sandbox(&[(&root, ".", false), (&root.join("data"), "data", true)]);
        assert_eq!(s.resolve("data/x", true), Ok(data.join("x")));
        assert_eq!(s.resolve("x", true), Err(Refused::ReadOnly));
        assert_eq!(s.resolve("/etc/passwd", false), Err(Refused::Escapes));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links() {
        let root = temp("links");
        let outside = temp("links-outside");
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("data/out")).unwrap();
        std::os::unix::fs::symlink(outside.join("f"), root.join("data/f")).unwrap();
        let s = sandbox(&[(&root.join("data"), "data", true)]);
        assert_eq!(s.resolve("data/out/x", true), Err(Refused::Link));
        assert_eq!(s.resolve("data/f", false), Err(Refused::Link));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn top_files_only_where_no_folder_can_change() {
        let root = temp("top");
        std::fs::create_dir_all(root.join("data/sub")).unwrap();
        let data = std::fs::canonicalize(root.join("data")).unwrap();
        let s = sandbox(&[(&root.join("data"), "data", true)]);
        assert_eq!(
            s.resolve_top("data/notes.db", true),
            Ok(data.join("notes.db"))
        );
        assert_eq!(
            s.resolve_top("data/sub/notes.db", true),
            Err(Refused::NotTop)
        );
        // `data` inside `.`, which the program may write: it could put a
        // link in `data`'s place.
        let s = sandbox(&[(&root, ".", true), (&root.join("data"), "data", true)]);
        assert_eq!(s.resolve_top("data/notes.db", true), Err(Refused::NotTop));
        // Inside one it may only read, it can't.
        let s = sandbox(&[(&root, ".", false), (&root.join("data"), "data", true)]);
        assert_eq!(
            s.resolve_top("data/notes.db", true),
            Ok(data.join("notes.db"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
