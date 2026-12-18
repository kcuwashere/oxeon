//! Host extensions a package uses (`[extensions]`, docs/PROGRAMS.md section
//! 7): Rust crates that say they're extensions in their `Cargo.toml`, with
//! their Oxeon source in `oxeon/<name>.ox`. Only that file and the
//! `Cargo.toml` are read: nothing of the crate is compiled or run here.

use std::path::{Path, PathBuf};

use crate::GitOrigin;

/// An extension crate, as its `Cargo.toml` describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionInfo {
    /// Its name, as programs use it (`ext::sqlite`) and its sandbox grants
    /// it (`ext:sqlite`).
    pub name: String,
    /// Its crate's name (`oxeon-ext-sqlite`).
    pub crate_name: String,
    /// Its crate's version.
    pub version: String,
    /// The crate's folder, with its `Cargo.toml`.
    pub dir: PathBuf,
    /// Where it came from, for one from git.
    pub git: Option<GitOrigin>,
}

impl ExtensionInfo {
    /// Its Oxeon source: `oxeon/<name>.ox` in its crate.
    pub fn source(&self) -> PathBuf {
        self.dir.join("oxeon").join(format!("{}.ox", self.name))
    }

    /// Where its code comes from, as an approval pins it, in Cargo's
    /// spelling of a source: `git+<url>#<commit>`, or `path+<folder>` (the
    /// crate's folder, links followed).
    pub fn source_id(&self) -> String {
        match &self.git {
            Some(git) => format!("git+{}#{}", git.url, git.commit),
            None => format!("path+{}", self.dir.display()),
        }
    }

    /// Its source as an approval pins it: [`ExtensionInfo::source_id`],
    /// and for a `path` one the hash of its crate's files
    /// (`path+<folder>#sha256=<hex>`, [`content_hash`]), since its folder
    /// can change under the same path. A git one is pinned by its commit.
    pub fn pinned_source(&self) -> Result<String, String> {
        match &self.git {
            Some(_) => Ok(self.source_id()),
            None => Ok(format!(
                "{}#sha256={}",
                self.source_id(),
                content_hash(&self.dir)?
            )),
        }
    }

    /// Where its code comes from, as Cargo shows a crate's source when it
    /// compiles it: `<url>#<commit, short>`, or its folder.
    /// Control characters in it are escaped: a package names its own
    /// folders and URLs, and they mustn't send a terminal escape sequences.
    pub fn origin(&self) -> String {
        plain(&match &self.git {
            Some(git) => format!("{}#{}", git.url, &git.commit[..git.commit.len().min(8)]),
            None => self.dir.display().to_string(),
        })
    }
}

/// `text` as it's shown on a terminal: its control characters (a
/// terminal's escape sequences) escaped, since a package writes it.
pub fn plain(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() {
                c.escape_default().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// Whether `name` can be an extension's name: lowercase letters, digits
/// and `_`, starting with a letter (it's a module's name, and part of the
/// module its functions are imported from).
pub fn check_extension_name(name: &str) -> Result<(), String> {
    let ok = name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "`{name}` can't be an extension's name: use lowercase letters, digits and `_`, starting with a letter"
        ))
    }
}

/// The extension crate in `dir`, which must be the extension `name`.
pub fn read_extension(dir: &Path, name: &str) -> Result<ExtensionInfo, String> {
    let path = dir.join("Cargo.toml");
    let shown = path.display();
    let text =
        std::fs::read_to_string(&path).map_err(|e| format!("could not read `{shown}`: {e}"))?;
    let toml: toml::Table = text
        .parse()
        .map_err(|e: toml::de::Error| format!("`{shown}`: {}", e.message()))?;
    let package = toml
        .get("package")
        .and_then(|p| p.as_table())
        .ok_or_else(|| format!("`{shown}` has no `[package]`: it isn't a crate"))?;
    let crate_name = package
        .get("name")
        .and_then(|n| n.as_str())
        .ok_or_else(|| format!("`{shown}` has no package `name`"))?
        .to_owned();
    // It goes into the runner's `Cargo.toml` and `main.rs`: Cargo's rule.
    let crate_ok = crate_name.starts_with(|c: char| c.is_ascii_alphabetic())
        && crate_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !crate_ok {
        return Err(format!("`{shown}`: `{crate_name}` isn't a crate's name"));
    }
    let says = package
        .get("metadata")
        .and_then(|m| m.get("oxeon"))
        .and_then(|o| o.get("extension"))
        .and_then(|e| e.as_str());
    match says {
        Some(n) if n == name => {}
        Some(n) => {
            return Err(format!(
                "`{crate_name}` is the extension `{n}`, not `{name}`: name it `{n}` in `[extensions]`"
            ));
        }
        None => {
            return Err(format!(
                "`{crate_name}` isn't a host extension: its `Cargo.toml` has no `[package.metadata.oxeon] extension = \"{name}\"`"
            ));
        }
    }
    let version = match package.get("version") {
        Some(toml::Value::String(v)) => v.clone(),
        Some(v) if v.get("workspace").and_then(|w| w.as_bool()) == Some(true) => {
            workspace_version(dir).ok_or_else(|| {
                format!("`{crate_name}` takes its version from its workspace, which has none")
            })?
        }
        // Cargo's default.
        None => "0.0.0".to_owned(),
        Some(_) => return Err(format!("`{shown}`: `version` isn't a version")),
    };
    // It goes into the line that lists a runner's extensions: a version's
    // characters only.
    let version_ok = !version.is_empty()
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b));
    if !version_ok {
        return Err(format!("`{shown}`: `{version}` isn't a version"));
    }
    let info = ExtensionInfo {
        name: name.to_owned(),
        crate_name,
        version,
        dir: dir.to_owned(),
        git: None,
    };
    if !info.source().is_file() {
        return Err(format!(
            "`{}` has no Oxeon source: `{}` isn't there",
            info.crate_name,
            info.source().display()
        ));
    }
    Ok(info)
}

/// `[workspace.package] version` of the workspace the crate in `dir` is
/// in: the nearest `Cargo.toml` above it with a `[workspace]`.
fn workspace_version(dir: &Path) -> Option<String> {
    for above in dir.ancestors().skip(1) {
        let Ok(text) = std::fs::read_to_string(above.join("Cargo.toml")) else {
            continue;
        };
        let toml: toml::Table = text.parse().ok()?;
        if let Some(ws) = toml.get("workspace") {
            return ws
                .get("package")
                .and_then(|p| p.get("version"))
                .and_then(|v| v.as_str())
                .map(str::to_owned);
        }
    }
    None
}

/// The folder of the extension crate `name` in the repository checked out
/// in `root`: the one `Cargo.toml` (outside `.git` and `target`) that says
/// it's that extension.
pub(crate) fn extension_in(root: &Path, name: &str) -> Result<PathBuf, String> {
    let mut found = Vec::new();
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        if dir.join("Cargo.toml").is_file() && read_extension(&dir, name).is_ok() {
            found.push(dir.clone());
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            if entry.file_type().is_ok_and(|t| t.is_dir())
                && file_name != ".git"
                && file_name != "target"
            {
                dirs.push(entry.path());
            }
        }
    }
    found.sort();
    match found.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(format!(
            "the repository has no crate that is the extension `{name}`"
        )),
        more => Err(format!(
            "the repository has {} crates that are the extension `{name}`",
            more.len()
        )),
    }
}

/// The SHA-256 of a `path` extension's crate in `dir`: every file in it
/// (what Cargo could read: `Cargo.toml`, `build.rs`, `src/`, and anything
/// else), but `target/` and `.git/` at its top, each as its path from
/// `dir` (`/`-separated), its length and its bytes, in order of path.
/// A symbolic link, or anything but a file or a folder, is refused: what
/// it names could change without the folder changing.
pub fn content_hash(dir: &Path) -> Result<String, String> {
    fn walk(
        root: &Path,
        rel: &mut Vec<String>,
        files: &mut Vec<(String, PathBuf)>,
    ) -> Result<(), String> {
        let dir = rel.iter().fold(root.to_path_buf(), |d, c| d.join(c));
        let entries = std::fs::read_dir(&dir).map_err(|e| {
            format!(
                "could not read `{}`: {e}",
                plain(&dir.display().to_string())
            )
        })?;
        for entry in entries {
            let entry = entry.map_err(|e| {
                format!(
                    "could not read `{}`: {e}",
                    plain(&dir.display().to_string())
                )
            })?;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if rel.is_empty() && (name == "target" || name == ".git") {
                continue;
            }
            // Not followed: `file_type` is the entry's own.
            let kind = entry.file_type().map_err(|e| {
                format!(
                    "could not read `{}`: {e}",
                    plain(&path.display().to_string())
                )
            })?;
            rel.push(name);
            if kind.is_dir() {
                walk(root, rel, files)?;
            } else if kind.is_file() {
                files.push((rel.join("/"), path));
            } else {
                return Err(format!(
                    "`{}` is {} in the extension's folder: an extension approved by its contents holds only files and folders",
                    plain(&path.display().to_string()),
                    if kind.is_symlink() {
                        "a symbolic link"
                    } else {
                        "neither a file nor a folder"
                    }
                ));
            }
            rel.pop();
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(dir, &mut Vec::new(), &mut files)?;
    files_hash(files)
}

/// The SHA-256 of `files`, each a path (`/`-separated, from the folder
/// they're in) and the file to read: each as its path's length and bytes,
/// then its contents' length and bytes, in order of path. What
/// [`content_hash`] gives for a folder's files, and the editor for a
/// plugin's.
pub fn files_hash(files: Vec<(String, PathBuf)>) -> Result<String, String> {
    files_hash_within(files, u64::MAX, u64::MAX)
}

/// [`files_hash`], reading at most `max_file` bytes of any one file and
/// `max_total` of them all: a file past either is an error, found while
/// reading (a file growing after it was listed counts), so a large file
/// is never read whole. For a list of paths whoever gives them checks
/// are regular files: opening a FIFO waits for a writer.
pub fn files_hash_within(
    files: Vec<(String, PathBuf)>,
    max_file: u64,
    max_total: u64,
) -> Result<String, String> {
    // One file in memory at a time: an extension's folder may hold
    // large assets.
    let mut hash = FilesHash::default();
    read_each(files, max_file, max_total, |rel, bytes| {
        hash.add(&rel, &bytes)
    })?;
    Ok(hash.finish())
}

/// The contents of `files`, read once as [`files_hash_within`] reads
/// them (the same limits), in order of path: hash them with
/// [`bytes_hash`] and use the same bytes, so what is used is what was
/// hashed.
pub fn files_read_within(
    files: Vec<(String, PathBuf)>,
    max_file: u64,
    max_total: u64,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut read = Vec::with_capacity(files.len());
    read_each(files, max_file, max_total, |rel, bytes| {
        read.push((rel, bytes))
    })?;
    Ok(read)
}

/// Reads `files` in order of path within the limits, giving each one's
/// bytes to `each`.
fn read_each(
    mut files: Vec<(String, PathBuf)>,
    max_file: u64,
    max_total: u64,
    mut each: impl FnMut(String, Vec<u8>),
) -> Result<(), String> {
    use std::io::Read;
    files.sort();
    let mut total: u64 = 0;
    for (rel, path) in files {
        let shown = || plain(&path.display().to_string());
        let file =
            std::fs::File::open(&path).map_err(|e| format!("could not read `{}`: {e}", shown()))?;
        let room = max_file.min(max_total - total);
        let mut bytes = Vec::new();
        file.take(room.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|e| format!("could not read `{}`: {e}", shown()))?;
        if bytes.len() as u64 > room {
            return Err(if bytes.len() as u64 > max_file {
                format!("`{}` is larger than {max_file} bytes", shown())
            } else {
                format!("the files are larger than {max_total} bytes in all")
            });
        }
        total += bytes.len() as u64;
        each(rel, bytes);
    }
    Ok(())
}

/// The SHA-256 [`files_hash`] gives, of files already read (in order of
/// path, as [`files_read_within`] gives them).
pub fn bytes_hash(files: &[(String, Vec<u8>)]) -> String {
    let mut hash = FilesHash::default();
    for (rel, bytes) in files {
        hash.add(rel, bytes);
    }
    hash.finish()
}

/// The framing both hashes use: each file's name and bytes, length first.
#[derive(Default)]
struct FilesHash(sha2::Sha256);

impl FilesHash {
    fn add(&mut self, rel: &str, bytes: &[u8]) {
        use sha2::Digest;
        self.0.update((rel.len() as u64).to_le_bytes());
        self.0.update(rel.as_bytes());
        self.0.update((bytes.len() as u64).to_le_bytes());
        self.0.update(bytes);
    }

    fn finish(self) -> String {
        use sha2::Digest;
        self.0
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crate_in(dir: &Path, cargo: &str, source: Option<&str>) {
        std::fs::create_dir_all(dir.join("oxeon")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), cargo).unwrap();
        if let Some(name) = source {
            std::fs::write(dir.join("oxeon").join(format!("{name}.ox")), "").unwrap();
        }
    }

    #[test]
    fn extension_crates() {
        let tmp = std::env::temp_dir().join(format!("oxeon-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let one = tmp.join("one");
        crate_in(
            &one,
            "[package]\nname = \"oxeon-ext-one\"\nversion = \"0.2.0\"\n\n[package.metadata.oxeon]\nextension = \"one\"\n",
            Some("one"),
        );
        let info = read_extension(&one, "one").unwrap();
        assert_eq!(info.crate_name, "oxeon-ext-one");
        assert_eq!(info.version, "0.2.0");
        assert_eq!(info.source(), one.join("oxeon/one.ox"));
        let err = read_extension(&one, "two").unwrap_err();
        assert!(err.contains("is the extension `one`, not `two`"), "{err}");

        // A version from its workspace, in a repository's subfolder.
        std::fs::write(
            tmp.join("Cargo.toml"),
            "[workspace]\nmembers = [\"*\"]\n\n[workspace.package]\nversion = \"1.4.0\"\n",
        )
        .unwrap();
        let two = tmp.join("crates/two");
        crate_in(
            &two,
            "[package]\nname = \"two\"\nversion.workspace = true\n\n[package.metadata.oxeon]\nextension = \"two\"\n",
            Some("two"),
        );
        assert_eq!(read_extension(&two, "two").unwrap().version, "1.4.0");
        assert_eq!(extension_in(&tmp, "two").unwrap(), two);
        assert!(extension_in(&tmp, "three").is_err());

        // Not one, and one without its source.
        // Names and versions as Cargo has them.
        let odd = tmp.join("odd");
        crate_in(
            &odd,
            "[package]\nname = \"x = 1\"\n[package.metadata.oxeon]\nextension = \"odd\"\n",
            Some("odd"),
        );
        let err = read_extension(&odd, "odd").unwrap_err();
        assert!(err.contains("isn't a crate's name"), "{err}");
        crate_in(
            &odd,
            "[package]\nname = \"odd\"\nversion = \"1.0, evil 2\"\n[package.metadata.oxeon]\nextension = \"odd\"\n",
            Some("odd"),
        );
        let err = read_extension(&odd, "odd").unwrap_err();
        assert!(err.contains("isn't a version"), "{err}");

        let plain = tmp.join("plain");
        crate_in(&plain, "[package]\nname = \"plain\"\n", None);
        let err = read_extension(&plain, "plain").unwrap_err();
        assert!(err.contains("isn't a host extension"), "{err}");
        let bare = tmp.join("bare");
        crate_in(
            &bare,
            "[package]\nname = \"bare\"\n[package.metadata.oxeon]\nextension = \"bare\"\n",
            None,
        );
        let err = read_extension(&bare, "bare").unwrap_err();
        assert!(err.contains("has no Oxeon source"), "{err}");

        assert!(check_extension_name("sqlite3").is_ok());
        assert!(check_extension_name("Sqlite").is_err());
        assert!(check_extension_name("3d").is_err());
        assert!(check_extension_name("").is_err());
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn content_hash_is_unchanged() {
        // Pinned: approvals in users' `Oxeon.lock`s hold this value.
        let tmp = std::env::temp_dir().join(format!("oxeon-hash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("sub")).unwrap();
        std::fs::create_dir_all(tmp.join("target")).unwrap();
        std::fs::write(tmp.join("a.txt"), "one\n").unwrap();
        std::fs::write(tmp.join("sub/b.ox"), "fn main() {}\n").unwrap();
        std::fs::write(tmp.join("target/x"), "skipped").unwrap();
        assert_eq!(
            content_hash(&tmp).unwrap(),
            "84c621dfc39afbb5bbde3159c921d34937bb64a23a308b89a6bdc33e722528c2"
        );
        let files = vec![
            ("a.txt".to_string(), tmp.join("a.txt")),
            ("sub/b.ox".to_string(), tmp.join("sub/b.ox")),
        ];
        let err = files_hash_within(files.clone(), 4, 100).unwrap_err();
        assert!(err.contains("larger than 4 bytes"), "{err}");
        let err = files_hash_within(files.clone(), 100, 10).unwrap_err();
        assert!(err.contains("10 bytes in all"), "{err}");
        assert_eq!(
            files_hash_within(files, 13, 17).unwrap(),
            content_hash(&tmp).unwrap()
        );
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
