//! The plugin installer (`docs/EDITOR.md`, "The installer"): a plugin from
//! a folder or a git repository, what it asks for shown, and what the user
//! approves recorded in `Plugins.lock`, in the editor's configuration
//! folder. A plugin loaded from it has the grants approved, never more than
//! it declares, and is refused when it declares more than was approved.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use oxeon_package::{EditorGrant, GitRef, GitSource, Kind, MANIFEST, Manifest, git};
use serde::{Deserialize, Serialize};

use crate::{API_LEVEL, ApiError, Plugin};

/// The lockfile's name, in the editor's configuration folder.
pub const PLUGINS_LOCK: &str = "Plugins.lock";

/// The oldest API level this editor still supports.
pub const MIN_API_LEVEL: u32 = 0;

/// The lockfile's format.
const LOCK_VERSION: u32 = 1;

/// The name git plugins' cache folders start with: a plugin's name isn't
/// known until it's fetched.
const CACHE_NAME: &str = "plugin";

/// What a plugin asks for, as `core.inspect` shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Asks {
    pub name: String,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub api: u32,
    pub grants: Vec<GrantAsked>,
    /// The source at what was read: a git source at its commit
    /// (`?rev=..`), so what's installed is what was shown.
    pub pinned: String,
    /// The line installing it with every grant it asks for.
    pub install: String,
}

/// A grant a plugin asks for, and what it allows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GrantAsked {
    pub grant: EditorGrant,
    pub allows: &'static str,
}

/// An installed plugin: one entry of `Plugins.lock`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Installed {
    pub name: String,
    /// `path+<absolute path>`, or `git+<url>` with `?branch=..`, `?tag=..`
    /// or `?rev=..`.
    pub source: String,
    /// `[package] version`, if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The commit it loads from, for a git source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The API level it targets.
    pub api: u32,
    /// The grants it asked for when installed.
    pub asked: Vec<EditorGrant>,
    /// The grants the user approved.
    pub grants: Vec<EditorGrant>,
    /// In `core.install`'s answer: the source of the entry it replaced,
    /// when that was another. Never in the lockfile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LockFile {
    version: u32,
    #[serde(default)]
    plugin: Vec<Installed>,
}

enum Source {
    Folder(PathBuf),
    Git(GitSource),
}

impl Source {
    /// As typed: a folder, or `git+<url>[?branch=..|?tag=..|?rev=..]`.
    fn parse(text: &str) -> Result<Source, ApiError> {
        let bad = |message: String| ApiError::new("bad_argument", message);
        if let Some(rest) = text.strip_prefix("git+") {
            let (url, reference) = match rest.rsplit_once('?') {
                None => (rest, GitRef::DefaultBranch),
                Some((url, query)) => {
                    let reference = match query.split_once('=') {
                        Some(("branch", b)) => GitRef::Branch(b.to_owned()),
                        Some(("tag", t)) => GitRef::Tag(t.to_owned()),
                        Some(("rev", r)) => GitRef::Rev(r.to_owned()),
                        _ => {
                            return Err(bad(format!(
                                "`{text}`: after `?` comes `branch=..`, `tag=..` or `rev=..`"
                            )));
                        }
                    };
                    (url, reference)
                }
            };
            git::check_url(url).map_err(bad)?;
            return Ok(Source::Git(GitSource {
                url: url.to_owned(),
                reference,
            }));
        }
        let folder = text.strip_prefix("path+").unwrap_or(text);
        if folder.is_empty() {
            return Err(bad("give a plugin's folder or `git+<url>`".to_owned()));
        }
        std::path::absolute(folder)
            .map(Source::Folder)
            .map_err(|e| bad(format!("`{folder}`: {e}")))
    }

    /// As the lockfile names it.
    fn key(&self) -> String {
        match self {
            Source::Folder(path) => format!("path+{}", path.display()),
            Source::Git(git) => git.key(),
        }
    }

    /// As `core.install` takes it.
    fn typed(&self) -> String {
        let text = match self {
            Source::Folder(path) => path.display().to_string(),
            Source::Git(git) => git.key(),
        };
        if text.contains([' ', '"']) {
            format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
        } else {
            text
        }
    }
}

/// A plugin's `Oxeon.toml`, as far as the installer reads it.
struct Declared {
    name: String,
    version: Option<String>,
    api: u32,
    grants: Vec<EditorGrant>,
}

/// The plugin's files: its folder, and the commit for a git source.
struct Fetched {
    dir: PathBuf,
    commit: Option<String>,
}

/// What `source` asks for (`core.inspect`).
pub(crate) fn inspect(config: &Path, source: &str) -> Result<Asks, ApiError> {
    let source = Source::parse(source)?;
    let fetched = fetch(config, &source, None)?;
    let declared = read(&fetched.dir, &source)?;
    let pinned = match (&source, &fetched.commit) {
        (Source::Git(git), Some(commit)) => Source::Git(GitSource {
            url: git.url.clone(),
            reference: GitRef::Rev(commit.clone()),
        }),
        (Source::Folder(dir), _) => Source::Folder(dir.clone()),
        (Source::Git(_), None) => unreachable!("a git source is fetched at a commit"),
    };
    let mut install = format!(":install {}", pinned.typed());
    for grant in &declared.grants {
        install += &format!(" {grant}");
    }
    Ok(Asks {
        grants: declared
            .grants
            .iter()
            .map(|&grant| GrantAsked {
                grant,
                allows: grant.summary(),
            })
            .collect(),
        name: declared.name,
        source: source.key(),
        version: declared.version,
        commit: fetched.commit,
        api: declared.api,
        pinned: pinned.typed(),
        install,
    })
}

/// Installs `source` with the grants `approved` (`core.install`), each
/// one it asks for, replacing the plugin's entry if it has one.
pub(crate) fn install(
    config: &Path,
    source: &str,
    approved: &[EditorGrant],
) -> Result<Installed, ApiError> {
    let source = Source::parse(source)?;
    let fetched = fetch(config, &source, None)?;
    let declared = read(&fetched.dir, &source)?;
    let asked = given(&declared.grants);
    for &grant in approved {
        let asks = if grant == EditorGrant::Full {
            declared.grants.contains(&EditorGrant::Full)
        } else {
            asked.contains(&grant)
        };
        if !asks {
            return Err(ApiError::new(
                "bad_argument",
                format!(
                    "plugin `{}` doesn't ask for `{grant}`, so it can't be approved: it asks for {}",
                    declared.name,
                    names(&declared.grants)
                ),
            ));
        }
    }
    let mut lock = read_lock(config)?;
    let mut entry = Installed {
        name: declared.name,
        source: source.key(),
        version: declared.version,
        commit: fetched.commit,
        api: declared.api,
        asked: sorted(&declared.grants),
        grants: sorted(approved),
        replaced: None,
    };
    entry.replaced = lock
        .iter()
        .find(|p| p.name == entry.name && p.source != entry.source)
        .map(|p| p.source.clone());
    lock.retain(|p| p.name != entry.name);
    lock.push(entry.clone());
    lock.sort_by(|a, b| a.name.cmp(&b.name));
    write_lock(config, &lock)?;
    Ok(entry)
}

/// The installed plugins, by name.
pub(crate) fn installed(config: &Path) -> Result<Vec<Installed>, ApiError> {
    read_lock(config)
}

/// An installed plugin checked again ([`crate::Editor::plugin_package`]):
/// its grants, and the folder its package is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginPackage {
    /// The plugin, with the grants approved that it still asks for.
    pub plugin: Plugin,
    /// Its package's folder (with its `Oxeon.toml`): the folder installed,
    /// or a git plugin's checkout at its locked commit.
    pub dir: PathBuf,
}

/// The installed plugin `name`, with the grants approved that it still
/// asks for, and its package's folder.
pub(crate) fn load(config: &Path, name: &str) -> Result<PluginPackage, ApiError> {
    let lock = read_lock(config)?;
    let Some(entry) = lock.iter().find(|p| p.name == name) else {
        return Err(ApiError::new(
            "not_installed",
            format!("plugin `{name}` isn't installed: install it with `:install <source>`"),
        ));
    };
    let bad_lock = |message: String| {
        ApiError::new(
            "bad_lock",
            format!(
                "{}: `{name}`: {message}",
                config.join(PLUGINS_LOCK).display()
            ),
        )
    };
    let source = Source::parse(&entry.source).map_err(|e| bad_lock(e.message))?;
    let commit = match (&source, &entry.commit) {
        (Source::Git(_), Some(commit)) if git::is_commit_id(commit) => Some(commit.as_str()),
        (Source::Git(_), _) => return Err(bad_lock("a git plugin needs its `commit`".to_owned())),
        (Source::Folder(_), None) => None,
        (Source::Folder(_), Some(_)) => {
            return Err(bad_lock("a folder has no `commit`".to_owned()));
        }
    };
    let fetched = fetch(config, &source, commit)?;
    let declared = read(&fetched.dir, &source)?;
    if declared.name != entry.name {
        return Err(ApiError::new(
            "bad_plugin",
            format!(
                "the plugin at `{}` is now `{}`, not `{name}`: install it again",
                source.typed(),
                declared.name
            ),
        ));
    }
    let asked = given(&entry.asked);
    let mut grew: Vec<EditorGrant> = given(&declared.grants)
        .difference(&asked)
        .copied()
        .collect();
    // `full` is every grant at later levels too.
    if declared.grants.contains(&EditorGrant::Full) && !entry.asked.contains(&EditorGrant::Full) {
        grew.push(EditorGrant::Full);
    }
    if !grew.is_empty() {
        let line: Vec<&str> = declared.grants.iter().map(|g| g.name()).collect();
        return Err(ApiError::new(
            "grants_grew",
            format!(
                "plugin `{name}` now asks for {}, which wasn't approved: approve what it asks for with `:install {} {}` (see it with `:inspect`), or keep the version installed",
                names(&grew),
                source.typed(),
                line.join(" ")
            ),
        ));
    }
    let declared = given(&declared.grants);
    let grants = given(&entry.grants);
    Ok(PluginPackage {
        plugin: Plugin::new(name, grants.intersection(&declared).copied()),
        dir: fetched.dir,
    })
}

/// The grants `grants` give: `edit` gives `read`, `full` every one.
fn given(grants: &[EditorGrant]) -> BTreeSet<EditorGrant> {
    grants
        .iter()
        .flat_map(|g| g.gives().iter().copied())
        .collect()
}

fn sorted(grants: &[EditorGrant]) -> Vec<EditorGrant> {
    let set: BTreeSet<EditorGrant> = grants.iter().copied().collect();
    set.into_iter().collect()
}

/// `` `read`, `edit` ``, or `no grant`.
fn names(grants: &[EditorGrant]) -> String {
    if grants.is_empty() {
        return "no grant".to_owned();
    }
    let names: Vec<String> = grants.iter().map(|g| format!("`{g}`")).collect();
    names.join(", ")
}

/// The plugin's files. A git source's are fetched into the configuration
/// folder's cache (`git/`, laid out as oxeon's), at `commit` if given,
/// else at the commit its reference names now.
fn fetch(config: &Path, source: &Source, commit: Option<&str>) -> Result<Fetched, ApiError> {
    let git_source = match source {
        Source::Folder(dir) => {
            return Ok(Fetched {
                dir: dir.clone(),
                commit: None,
            });
        }
        Source::Git(git_source) => git_source,
    };
    let url = git_source.url.as_str();
    if let Some(commit) = commit
        && let Some(dir) = git::checked_out(config, CACHE_NAME, url, commit)
    {
        return Ok(Fetched {
            dir,
            commit: Some(commit.to_owned()),
        });
    }
    let failed = |message: String| ApiError::new("fetch_failed", message);
    let db = git::db_dir(config, CACHE_NAME, url);
    let commit = match commit {
        Some(commit) => {
            if !git::has_commit(&db, commit) {
                git::fetch(&db, git_source).map_err(failed)?;
            }
            commit.to_owned()
        }
        None => {
            git::fetch(&db, git_source).map_err(failed)?;
            git::resolve(&db, &git_source.reference)
                .map_err(|e| failed(format!("`{}`: {e}", git_source.key())))?
        }
    };
    let dir = git::checkout(config, CACHE_NAME, url, &db, &commit).map_err(failed)?;
    Ok(Fetched {
        dir,
        commit: Some(commit),
    })
}

/// The plugin's `Oxeon.toml` in `dir`: a mod's, with `[editor]`, for an
/// API level this editor supports.
fn read(dir: &Path, source: &Source) -> Result<Declared, ApiError> {
    let path = dir.join(MANIFEST);
    let bad = |message: String| ApiError::new("bad_plugin", message);
    if !path.is_file() {
        return Err(bad(format!(
            "`{}` has no `{MANIFEST}`: a plugin is an Oxeon package",
            source.typed()
        )));
    }
    let manifest = Manifest::read(&path).map_err(|e| bad(e.to_string()))?;
    let Some(package) = manifest.package else {
        return Err(bad(format!(
            "{}: a plugin is a package: give it a `[package]` with its name",
            path.display()
        )));
    };
    if package.kind != Kind::Mod {
        return Err(bad(format!(
            "{}: a plugin is a mod: add `kind = \"mod\"` to `[package]`",
            path.display()
        )));
    }
    let Some(editor) = manifest.editor else {
        return Err(bad(format!(
            "{}: say which editor API level the plugin is written for: add `[editor]` with `api = {API_LEVEL}`",
            path.display()
        )));
    };
    if !(MIN_API_LEVEL..=API_LEVEL).contains(&editor.api) {
        let supported = if MIN_API_LEVEL == API_LEVEL {
            format!("level {API_LEVEL}")
        } else {
            format!("levels {MIN_API_LEVEL} to {API_LEVEL}")
        };
        return Err(ApiError::new(
            "api_level",
            format!(
                "plugin `{}` is written for editor API level {}, and this editor supports {supported}",
                package.name, editor.api
            ),
        ));
    }
    Ok(Declared {
        name: package.name,
        version: package.version,
        api: editor.api,
        grants: manifest.sandbox.editor.unwrap_or_default(),
    })
}

fn read_lock(config: &Path) -> Result<Vec<Installed>, ApiError> {
    let path = config.join(PLUGINS_LOCK);
    let bad = |message: String| ApiError::new("bad_lock", format!("{}: {message}", path.display()));
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(bad(format!("could not read it: {e}"))),
    };
    let lock: LockFile = toml::from_str(&text).map_err(|e| bad(e.message().to_owned()))?;
    if lock.version != LOCK_VERSION {
        return Err(bad(format!(
            "it's of version {}, and this editor reads version {LOCK_VERSION}",
            lock.version
        )));
    }
    Ok(lock.plugin)
}

fn write_lock(config: &Path, plugins: &[Installed]) -> Result<(), ApiError> {
    let path = config.join(PLUGINS_LOCK);
    let failed = |e: std::io::Error| {
        ApiError::new(
            "bad_lock",
            format!("{}: could not write it: {e}", path.display()),
        )
    };
    let grants = |grants: &[EditorGrant]| {
        let names: Vec<String> = grants.iter().map(|g| quoted(g.name())).collect();
        format!("[{}]", names.join(", "))
    };
    let mut out = String::from(
        "# Written by the Oxeon editor: each plugin installed, where from, and the\n# grants you approved. Change a plugin's `grants` to narrow them.\n",
    );
    out += &format!("version = {LOCK_VERSION}\n");
    for p in plugins {
        out += &format!(
            "\n[[plugin]]\nname = {}\nsource = {}\n",
            quoted(&p.name),
            quoted(&p.source)
        );
        if let Some(version) = &p.version {
            out += &format!("version = {}\n", quoted(version));
        }
        if let Some(commit) = &p.commit {
            out += &format!("commit = {}\n", quoted(commit));
        }
        out += &format!(
            "api = {}\nasked = {}\ngrants = {}\n",
            p.api,
            grants(&p.asked),
            grants(&p.grants)
        );
    }
    std::fs::create_dir_all(config).map_err(failed)?;
    // Whole or not at all: written beside it, then renamed over it. The
    // file is a new one (`create_new`), never through a link left there.
    let new = config.join(format!("{PLUGINS_LOCK}.new"));
    match std::fs::remove_file(&new) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(failed(e)),
        _ => {}
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&new)
        .map_err(failed)?;
    std::io::Write::write_all(&mut file, out.as_bytes()).map_err(failed)?;
    drop(file);
    std::fs::rename(&new, &path).map_err(failed)
}

/// `text` as a TOML string.
fn quoted(text: &str) -> String {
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
