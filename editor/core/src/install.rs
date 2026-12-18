//! The plugin installer (`docs/EDITOR.md`, "The installer"): a plugin from
//! a folder or a git repository, what it asks for shown, and what the user
//! approves recorded in `Plugins.lock`, in the editor's configuration
//! folder. A plugin loaded from it has the grants approved, never more than
//! it declares, and is refused when it declares more than was approved.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use oxeon_package::{
    DependencySource, EditorGrant, GitRef, GitSource, Kind, LOCK, Lock, MANIFEST, Manifest,
    Project, git,
};
use serde::{Deserialize, Serialize};

use crate::machine::{self, Access, Machine, MachineGrant};
use crate::{API_LEVEL, ApiError, Plugin};

/// The lockfile's name, in the editor's configuration folder.
pub const PLUGINS_LOCK: &str = "Plugins.lock";

/// The oldest API level this editor still supports.
pub const MIN_API_LEVEL: u32 = 0;

/// The lockfile's format.
const LOCK_VERSION: u32 = 1;

/// The most entries (files and folders, of any name) a plugin's folder
/// holds where its files are read for its digest, and the app looks for
/// changes to reload it.
pub const MAX_PLUGIN_ENTRIES: usize = 4096;

/// How many folders deep in a plugin's folder its files are read.
pub const MAX_PLUGIN_DEPTH: usize = 8;

/// The largest file a plugin's digest reads (a `.ox` file, `Oxeon.toml`
/// or `Oxeon.lock`): past it, the plugin is refused.
pub const MAX_PLUGIN_FILE_BYTES: u64 = 4 << 20;

/// The most bytes a plugin's digest reads in all.
pub const MAX_PLUGIN_BYTES: u64 = 32 << 20;

/// What a folder plugin's digest starts with.
const DIGEST_PREFIX: &str = "sha256:";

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
    /// A folder's digest ([`digest`]): what `core.install` would record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    pub api: u32,
    pub grants: Vec<GrantAsked>,
    /// The machine's grants it asks for, each kind with what it lists
    /// (approved whole, by its name: `fs`, `net`, `process`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub machine: Vec<MachineAsked>,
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

/// A kind of the machine's grants a plugin asks for: what it allows, and
/// each folder, address or program it lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MachineAsked {
    pub grant: MachineGrant,
    pub allows: &'static str,
    /// `fs`'s: `read data`, `write out`; `net`'s: `connect host:port`,
    /// `listen ..`; `process`'s: the programs' names.
    pub lists: Vec<String>,
    /// What the user should know before approving it: `net` listening on
    /// this machine's own address ([`machine::warnings`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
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
    /// A folder's files as installed (`sha256:<hex>`, [`digest`]); none
    /// for a git source, which its commit pins, or a folder installed by
    /// an editor before digests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// The API level it targets.
    pub api: u32,
    /// The grants it asked for when installed.
    pub asked: Vec<EditorGrant>,
    /// The grants the user approved.
    pub grants: Vec<EditorGrant>,
    /// The machine's grants it asked for when installed, as its
    /// `[sandbox]` listed them.
    #[serde(default, skip_serializing_if = "Machine::is_empty")]
    pub machine_asked: Machine,
    /// The machine's grants the user approved: of what it asked for, the
    /// kinds approved.
    #[serde(default, skip_serializing_if = "Machine::is_empty")]
    pub machine: Machine,
    /// In `core.install`'s answer: the source of the entry it replaced,
    /// when that was another. Never in the lockfile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced: Option<String>,
    /// In `core.plugins`' answer: a folder whose files aren't the ones
    /// installed now (its digest differs, or can't be taken). Never in the
    /// lockfile.
    #[serde(
        default,
        skip_deserializing,
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub changed: bool,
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
    /// The machine's grants it asks for.
    machine: Machine,
    /// The `Oxeon.toml` checked, as read (once) and parsed.
    text: String,
    manifest: Manifest,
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
    dependencies(&fetched.dir, &declared.manifest)?;
    let pinned = match (&source, &fetched.commit) {
        (Source::Git(git), Some(commit)) => Source::Git(GitSource {
            url: git.url.clone(),
            reference: GitRef::Rev(commit.clone()),
        }),
        (Source::Folder(dir), _) => Source::Folder(dir.clone()),
        (Source::Git(_), None) => unreachable!("a git source is fetched at a commit"),
    };
    let digest = match &source {
        Source::Folder(dir) => Some(digest(dir)?),
        Source::Git(_) => None,
    };
    // What it would reach, checked now: a refusal shows before installing.
    let lock = read_lock(config)?;
    machine::resolve(
        &declared.name,
        &fetched.dir,
        config,
        &declared.machine,
        &others(&lock, &declared.name),
    )?;
    let mut install = format!(":install {}", pinned.typed());
    // A folder pinned to the files read, so one changed before `:install`
    // (its `[sandbox]` lists too) is refused rather than approved unseen.
    if let Some(digest) = &digest {
        install += &format!(" {digest}");
    }
    for grant in &declared.grants {
        install += &format!(" {grant}");
    }
    for grant in declared.machine.kinds() {
        install += &format!(" {grant}");
    }
    Ok(Asks {
        machine: asked_machine(&declared.machine),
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
        digest,
        api: declared.api,
        pinned: pinned.typed(),
        install,
    })
}

/// Installs `source` with the grants `approved` (`core.install`), each
/// one it asks for, replacing the plugin's entry if it has one. A folder
/// given `expected`, the digest `:inspect` read, is installed only if its
/// files are still those (`changed`), checked before and after reading
/// its `Oxeon.toml`.
pub(crate) fn install(
    config: &Path,
    source: &str,
    expected: Option<&str>,
    approved: &[EditorGrant],
    machine_approved: &[MachineGrant],
) -> Result<Installed, ApiError> {
    let source = Source::parse(source)?;
    match (&source, expected) {
        (Source::Git(_), Some(_)) => {
            return Err(ApiError::new(
                "bad_argument",
                "a git plugin has no digest: `?rev=..` pins it",
            ));
        }
        (_, Some(expected)) if !is_digest(expected) => {
            return Err(ApiError::new(
                "bad_argument",
                format!("a digest is `{DIGEST_PREFIX}` and 64 hexadecimal digits"),
            ));
        }
        _ => {}
    }
    let fetched = fetch(config, &source, None)?;
    // A folder's files are read once: the `Oxeon.toml` whose grants are
    // recorded is the one in the digest checked and recorded, even if the
    // folder changes meanwhile.
    let (declared, digest) = match &source {
        Source::Folder(dir) => {
            let snapshot = snapshot(dir)?;
            if let Some(expected) = expected
                && snapshot.digest != expected
            {
                return Err(ApiError::new(
                    "changed",
                    format!(
                        "`{}` changed since it was inspected: its files are `{}`, not `{expected}`; `:inspect` it again",
                        dir.display(),
                        snapshot.digest
                    ),
                ));
            }
            let declared = read_snapshot(&snapshot, dir, &source)?;
            (declared, Some(snapshot.digest))
        }
        Source::Git(_) => (read(&fetched.dir, &source)?, None),
    };
    dependencies(&fetched.dir, &declared.manifest)?;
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
                    names_all(&declared.grants, &declared.machine.kinds())
                ),
            ));
        }
    }
    let kinds = declared.machine.kinds();
    for &grant in machine_approved {
        if !kinds.contains(&grant) {
            return Err(ApiError::new(
                "bad_argument",
                format!(
                    "plugin `{}` doesn't ask for `{grant}`, so it can't be approved: it asks for {}",
                    declared.name,
                    names_all(&declared.grants, &kinds)
                ),
            ));
        }
    }
    let mut lock = read_lock(config)?;
    same_namespace(&lock, &declared.name)?;
    let approved_machine = declared.machine.only(machine_approved);
    machine::resolve(
        &declared.name,
        &fetched.dir,
        config,
        &approved_machine,
        &others(&lock, &declared.name),
    )?;
    let mut entry = Installed {
        name: declared.name,
        source: source.key(),
        version: declared.version,
        commit: fetched.commit,
        digest,
        api: declared.api,
        asked: sorted(&declared.grants),
        grants: sorted(approved),
        machine_asked: declared.machine.clone(),
        machine: approved_machine,
        replaced: None,
        changed: false,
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

/// The installed plugins, by name, as `Plugins.lock` has them.
pub(crate) fn installed(config: &Path) -> Result<Vec<Installed>, ApiError> {
    read_lock(config)
}

/// [`installed`], a folder whose files changed since it was installed
/// marked `changed` (each folder's files read for its digest).
pub(crate) fn plugins(config: &Path) -> Result<Vec<Installed>, ApiError> {
    let mut lock = read_lock(config)?;
    for entry in &mut lock {
        if let (Some(dir), Some(recorded)) = (entry.source.strip_prefix("path+"), &entry.digest) {
            entry.changed = digest(Path::new(dir)).ok().as_ref() != Some(recorded);
        }
    }
    Ok(lock)
}

/// Removes the plugin `name`'s entry from `Plugins.lock` (`core.uninstall`),
/// giving it. Its folder, or a git plugin's cache, stays.
pub(crate) fn uninstall(config: &Path, name: &str) -> Result<Installed, ApiError> {
    let mut lock = read_lock(config)?;
    let Some(at) = lock.iter().position(|p| p.name == name) else {
        return Err(not_installed(name));
    };
    let entry = lock.remove(at);
    write_lock(config, &lock)?;
    Ok(entry)
}

fn not_installed(name: &str) -> ApiError {
    ApiError::new(
        "not_installed",
        format!("plugin `{name}` isn't installed: `:plugins` lists those that are"),
    )
}

/// An installed plugin checked again ([`crate::Editor::plugin_package`]):
/// its grants, the folder its package is in, and its project as checked,
/// which is what to build: its `Oxeon.toml` was read once, and the grants
/// and dependencies checked are the ones in it.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginPackage {
    /// The plugin, with the grants approved that it still asks for.
    pub plugin: Plugin,
    /// Its package's folder (with its `Oxeon.toml`): the folder installed,
    /// or a git plugin's checkout at its locked commit.
    pub dir: PathBuf,
    /// Its `Oxeon.toml`'s text, as checked: a build can tell whether it
    /// changed since.
    pub manifest: String,
    /// The package and its dependencies, loaded from that `Oxeon.toml` (git
    /// ones from the cache, at the commits its `Oxeon.lock` names), each
    /// path dependency inside the plugin's folder.
    pub project: Project,
    /// What it reaches of the machine: the machine's grants approved that
    /// it still asks for, confined (nothing for most plugins).
    pub access: Access,
}

/// The installed plugin `name`, with the grants approved that it still
/// asks for.
pub(crate) fn load(config: &Path, name: &str) -> Result<Plugin, ApiError> {
    check(config, name).map(|checked| checked.plugin)
}

/// The installed plugin `name` as [`load`] gives it, with its package's
/// folder and its project as checked, to build.
pub(crate) fn package(config: &Path, name: &str) -> Result<PluginPackage, ApiError> {
    let checked = check(config, name)?;
    // Built from its own files only: a link out, even one made since it was
    // installed, is refused before every build.
    sources(&checked.dir)?;
    // Its git dependencies as cached: loading a plugin fetches nothing.
    let mut project = Project::load(&checked.dir, checked.manifest)
        .map_err(|e| ApiError::new("bad_dependency", format!("plugin `{name}`: {e}")))?;
    // Each plugin is a project of its own: two bundling a `common/` at the
    // same path share its types only if it's the same folder.
    project.shared_paths_absolute = true;
    confined(&checked.dir, &project)?;
    Ok(PluginPackage {
        access: checked.access,
        plugin: checked.plugin,
        dir: checked.dir,
        manifest: checked.text,
        project,
    })
}

/// An installed plugin checked: its grants, folder and `Oxeon.toml`.
struct Checked {
    access: Access,
    plugin: Plugin,
    dir: PathBuf,
    text: String,
    manifest: Manifest,
}

fn check(config: &Path, name: &str) -> Result<Checked, ApiError> {
    let lock = read_lock(config)?;
    let Some(entry) = lock.iter().find(|p| p.name == name) else {
        return Err(ApiError::new(
            "not_installed",
            format!("plugin `{name}` isn't installed: install it with `:install <source>`"),
        ));
    };
    same_namespace(&lock, name)?;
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
    match (&source, &entry.digest) {
        (Source::Git(_), Some(_)) => {
            return Err(bad_lock(
                "a git plugin has no `digest`: its `commit` pins it".to_owned(),
            ));
        }
        (Source::Folder(_), Some(digest)) if !is_digest(digest) => {
            return Err(bad_lock(format!(
                "`digest` is `{DIGEST_PREFIX}` and 64 hexadecimal digits"
            )));
        }
        _ => {}
    }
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
    let machine_grew = declared.machine.beyond(&entry.machine_asked);
    if !grew.is_empty() || !machine_grew.is_empty() {
        let kinds = declared.machine.kinds();
        let line: Vec<&str> = declared
            .grants
            .iter()
            .map(|g| g.name())
            .chain(kinds.iter().map(|g| g.name()))
            .collect();
        let mut what: Vec<String> = grew.iter().map(|g| format!("`{g}`")).collect();
        what.extend(machine_grew);
        return Err(ApiError::new(
            "grants_grew",
            format!(
                "plugin `{name}` now asks for {}, which wasn't approved: approve what it asks for with `:install {} {}` (see it with `:inspect`), or keep the version installed",
                what.join(", "),
                source.typed(),
                line.join(" ")
            ),
        ));
    }
    dependencies(&fetched.dir, &declared.manifest)?;
    let granted = given(&entry.grants);
    // Of what it asks for now, what was approved, confined as it is now.
    let access = machine::resolve(
        name,
        &fetched.dir,
        config,
        &declared.machine.within(&entry.machine),
        &others(&lock, name),
    )?;
    Ok(Checked {
        access,
        plugin: Plugin::new(
            name,
            granted.intersection(&given(&declared.grants)).copied(),
        ),
        dir: fetched.dir,
        text: declared.text,
        manifest: declared.manifest,
    })
}

/// The digest of the plugin in `dir`: `sha256:` and the SHA-256 of the
/// files it's built from (oxeon-package's `files_hash`), the files the app
/// watches to reload it: its `.ox` files, `Oxeon.toml`s and `Oxeon.lock`s,
/// outside hidden folders and `target` (links to files followed, links to
/// folders not), at most [`MAX_PLUGIN_DEPTH`] folders deep. Refused,
/// `bad_plugin`: a link leading out of `dir`, a folder of more than [`MAX_PLUGIN_ENTRIES`] entries read
/// (its files couldn't all be read, nor watched), a source that isn't a
/// regular file once links are followed (a FIFO, a device: reading it could
/// wait forever or never end), one past [`MAX_PLUGIN_FILE_BYTES`], or
/// sources past [`MAX_PLUGIN_BYTES`] in all.
pub fn digest(dir: &Path) -> Result<String, ApiError> {
    Ok(snapshot(dir)?.digest)
}

/// A plugin folder's files as [`digest`] reads them, read once: their
/// digest, and their bytes to use instead of reading them again.
struct Snapshot {
    digest: String,
    files: Vec<(String, Vec<u8>)>,
}

fn snapshot(dir: &Path) -> Result<Snapshot, ApiError> {
    let bad = |message: String| ApiError::new("bad_plugin", message);
    let files = sources(dir)?;
    // The sizes are checked again while reading: a file can grow, or be
    // replaced, after it was listed.
    let files =
        oxeon_package::extension::files_read_within(files, MAX_PLUGIN_FILE_BYTES, MAX_PLUGIN_BYTES)
            .map_err(bad)?;
    let digest = format!(
        "{DIGEST_PREFIX}{}",
        oxeon_package::extension::bytes_hash(&files)
    );
    Ok(Snapshot { digest, files })
}

/// The files of the plugin in `dir` that [`digest`] hashes, each with its
/// path from `dir`, checked as it says. A link leading out of `dir` is
/// refused, `bad_plugin`, wherever it is in the folders read (a link to
/// nothing reaches nothing): the plugin builds from its own files, and a
/// link out could make it build the user's.
pub(crate) fn sources(dir: &Path) -> Result<Vec<(String, PathBuf)>, ApiError> {
    let bad = |message: String| ApiError::new("bad_plugin", message);
    let root = std::fs::canonicalize(dir)
        .map_err(|e| bad(format!("could not read `{}`: {e}", dir.display())))?;
    let mut files = Vec::new();
    let mut folders = vec![(dir.to_path_buf(), String::new(), 0)];
    let mut entries_seen = 0;
    while let Some((folder, rel, depth)) = folders.pop() {
        let entries = std::fs::read_dir(&folder)
            .map_err(|e| bad(format!("could not read `{}`: {e}", folder.display())))?;
        for entry in entries {
            let entry =
                entry.map_err(|e| bad(format!("could not read `{}`: {e}", folder.display())))?;
            entries_seen += 1;
            if entries_seen > MAX_PLUGIN_ENTRIES {
                return Err(bad(format!(
                    "`{}` holds more than {MAX_PLUGIN_ENTRIES} files and folders: a plugin's folder is its package",
                    dir.display()
                )));
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            let rel = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let kind = entry
                .file_type()
                .map_err(|e| bad(format!("could not read `{}`: {e}", path.display())))?;
            if kind.is_symlink()
                && let Ok(target) = std::fs::canonicalize(&path)
                && !target.starts_with(&root)
            {
                return Err(bad(format!(
                    "`{}` is a link to `{}`, outside the plugin's folder: a plugin builds from its own files only",
                    path.display(),
                    target.display()
                )));
            }
            if kind.is_dir() {
                if depth < MAX_PLUGIN_DEPTH && !name.starts_with('.') && name != "target" {
                    folders.push((path, rel, depth + 1));
                }
            } else if name.ends_with(".ox") || name == MANIFEST || name == LOCK {
                // Links followed: what the build reads.
                let meta = std::fs::metadata(&path)
                    .map_err(|e| bad(format!("could not read `{}`: {e}", path.display())))?;
                if meta.is_dir() {
                    // A link to a folder: not followed, as the build doesn't.
                    continue;
                }
                if !meta.is_file() {
                    return Err(bad(format!(
                        "`{}` is neither a file nor a folder: a plugin's sources are files",
                        path.display()
                    )));
                }
                if meta.len() > MAX_PLUGIN_FILE_BYTES {
                    return Err(bad(format!(
                        "`{}` is larger than {MAX_PLUGIN_FILE_BYTES} bytes",
                        path.display()
                    )));
                }
                files.push((rel, path));
            }
        }
    }
    Ok(files)
}

fn is_digest(text: &str) -> bool {
    text.strip_prefix(DIGEST_PREFIX).is_some_and(|hex| {
        hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// Checks a plugin's dependencies, from its `Oxeon.toml` (`manifest`, in
/// `dir`) and those of its path dependencies: each path dependency is
/// inside the plugin's folder (links followed), each git dependency is
/// pinned to a commit by the plugin's `Oxeon.lock`, and none has host
/// extensions. A plugin builds from what's in its folder and from commits
/// it names, never from the user's other files.
fn dependencies(dir: &Path, manifest: &Manifest) -> Result<(), ApiError> {
    let bad = |message: String| ApiError::new("bad_dependency", message);
    let root = std::fs::canonicalize(dir).map_err(|e| bad(format!("`{}`: {e}", dir.display())))?;
    let lock_path = root.join(LOCK);
    let lock = Lock::read(&lock_path).map_err(|e| bad(e.to_string()))?;
    let mut todo = vec![(root.clone(), manifest.clone())];
    let mut seen = vec![root.clone()];
    while let Some((package, manifest)) = todo.pop() {
        let at = package.join(MANIFEST);
        if !manifest.extensions.is_empty() {
            return Err(bad(format!(
                "{}: a plugin can't use host extensions: remove `[extensions]`",
                at.display()
            )));
        }
        for (alias, dep) in &manifest.dependencies {
            let source = dep
                .source(alias)
                .map_err(|e| bad(format!("{}: dependency `{alias}`: {e}", at.display())))?;
            match source {
                DependencySource::Path(path) => {
                    let dep_dir = std::fs::canonicalize(package.join(&path)).map_err(|e| {
                        bad(format!(
                            "{}: dependency `{alias}`: `{path}`: {e}",
                            at.display()
                        ))
                    })?;
                    if !dep_dir.starts_with(&root) {
                        return Err(outside(&at, alias, &path));
                    }
                    if seen.contains(&dep_dir) {
                        continue;
                    }
                    let dep_manifest =
                        Manifest::read(&dep_dir.join(MANIFEST)).map_err(|e| bad(e.to_string()))?;
                    seen.push(dep_dir.clone());
                    todo.push((dep_dir, dep_manifest));
                }
                DependencySource::Git(git) => {
                    if lock.commit(alias, &git.key()).is_none() {
                        return Err(bad(format!(
                            "{}: dependency `{alias}` (`{}`) isn't pinned: a plugin's git dependencies are built at the commits its `{LOCK}` names; run `oxeon check` in the plugin's folder to lock it, then install it again",
                            at.display(),
                            git.url
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Checks the project a plugin's build loaded: every package of it that
/// isn't from git is inside the plugin's folder `dir` or a git package's
/// (so a path dependency changed after [`dependencies`] can't take one
/// from elsewhere), and none has host extensions.
fn confined(dir: &Path, project: &Project) -> Result<(), ApiError> {
    let bad = |message: String| ApiError::new("bad_dependency", message);
    let root = std::fs::canonicalize(dir).map_err(|e| bad(format!("`{}`: {e}", dir.display())))?;
    let roots: Vec<&Path> = std::iter::once(root.as_path())
        .chain(
            project
                .packages
                .iter()
                .filter(|p| p.git.is_some())
                .map(|p| p.dir.as_path()),
        )
        .collect();
    for package in &project.packages {
        if !package.extensions.is_empty() || !package.manifest.extensions.is_empty() {
            return Err(bad(format!(
                "{}: a plugin can't use host extensions: remove `[extensions]`",
                package.manifest_path().display()
            )));
        }
        let real = std::fs::canonicalize(&package.dir)
            .map_err(|e| bad(format!("`{}`: {e}", package.dir.display())))?;
        if package.git.is_none() && !roots.iter().any(|r| real.starts_with(r)) {
            return Err(bad(format!(
                "package `{}` at `{}` is outside the plugin's folder: a plugin's path dependencies are inside its own folder",
                package.name,
                package.dir.display()
            )));
        }
    }
    Ok(())
}

fn outside(at: &Path, alias: &str, path: &str) -> ApiError {
    ApiError::new(
        "bad_dependency",
        format!(
            "{}: dependency `{alias}`: `{path}` is outside the plugin's folder: a plugin's path dependencies are inside its own folder (links followed), so it builds from its own files only",
            at.display()
        ),
    )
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
    let text = std::fs::read_to_string(&path)
        .map_err(|e| bad(format!("{}: could not read it: {e}", path.display())))?;
    declared(text, &path)
}

/// [`read`], of the `Oxeon.toml` in `snapshot` (the bytes its digest
/// hashed) rather than the file as it is now.
fn read_snapshot(snapshot: &Snapshot, dir: &Path, source: &Source) -> Result<Declared, ApiError> {
    let path = dir.join(MANIFEST);
    let bad = |message: String| ApiError::new("bad_plugin", message);
    let Some((_, bytes)) = snapshot.files.iter().find(|(rel, _)| rel == MANIFEST) else {
        return Err(bad(format!(
            "`{}` has no `{MANIFEST}`: a plugin is an Oxeon package",
            source.typed()
        )));
    };
    let text = String::from_utf8(bytes.clone()).map_err(|_| {
        bad(format!(
            "{}: could not read it: it isn't UTF-8",
            path.display()
        ))
    })?;
    declared(text, &path)
}

/// What the manifest `text`, read from `path`, declares.
fn declared(text: String, path: &Path) -> Result<Declared, ApiError> {
    let bad = |message: String| ApiError::new("bad_plugin", message);
    let manifest = Manifest::parse(&text).map_err(|e| bad(format!("{}: {e}", path.display())))?;
    let Some(package) = manifest.package.clone() else {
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
    let Some(editor) = manifest.editor.clone() else {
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
        grants: manifest.sandbox.editor.clone().unwrap_or_default(),
        machine: Machine::declared(&manifest.sandbox, path)?,
        text,
        manifest,
    })
}

/// The machine's grants `machine` asks for, as `core.inspect` shows them.
fn asked_machine(machine: &Machine) -> Vec<MachineAsked> {
    let lines = |pairs: &[(&str, &Vec<String>)]| -> Vec<String> {
        pairs
            .iter()
            .flat_map(|(how, list)| list.iter().map(move |i| format!("{how}{i}")))
            .collect()
    };
    machine
        .kinds()
        .into_iter()
        .map(|grant| MachineAsked {
            grant,
            allows: grant.summary(),
            lists: match grant {
                MachineGrant::Fs => {
                    lines(&[("read ", &machine.fs_read), ("write ", &machine.fs_write)])
                }
                MachineGrant::Net => {
                    lines(&[("connect ", &machine.connect), ("listen ", &machine.listen)])
                }
                MachineGrant::Process => machine.process.clone(),
            },
            warnings: match grant {
                MachineGrant::Net => machine::warnings(machine),
                _ => Vec::new(),
            },
        })
        .collect()
}

/// The other installed plugins than `name`, as `machine::resolve` keeps
/// clear of them: each folder plugin's folder and the folders it was
/// approved to write.
fn others(lock: &[Installed], name: &str) -> Vec<machine::Other> {
    lock.iter()
        .filter(|p| p.name != name)
        .map(|p| {
            let dir = p.source.strip_prefix("path+").map(Path::new);
            machine::Other {
                name: p.name.clone(),
                dir: dir.and_then(machine::canonical),
                writes: dir.map_or_else(Vec::new, |d| machine::writes(d, &p.machine)),
            }
        })
        .collect()
}

/// `` `read`, `fs` ``, or `no grant`: the editor's grants, then the machine's.
fn names_all(grants: &[EditorGrant], machine: &[MachineGrant]) -> String {
    let mut all: Vec<String> = grants.iter().map(|g| format!("`{g}`")).collect();
    all.extend(machine.iter().map(|g| format!("`{g}`")));
    if all.is_empty() {
        "no grant".to_owned()
    } else {
        all.join(", ")
    }
}

/// Refuses plugin `name` beside another whose commands' namespace is the
/// same (`foo-bar` and `foo_bar`): their commands would look alike.
fn same_namespace(lock: &[Installed], name: &str) -> Result<(), ApiError> {
    let namespace = crate::grants::namespace(name);
    match lock
        .iter()
        .find(|p| p.name != name && crate::grants::namespace(&p.name) == namespace)
    {
        None => Ok(()),
        Some(other) => Err(ApiError::new(
            "namespace_taken",
            format!(
                "plugin `{name}` would share its commands' namespace, `{namespace}.`, with plugin `{}`: remove one from `{PLUGINS_LOCK}`",
                other.name
            ),
        )),
    }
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
        if let Some(digest) = &p.digest {
            out += &format!("digest = {}\n", quoted(digest));
        }
        out += &format!(
            "api = {}\nasked = {}\ngrants = {}\n",
            p.api,
            grants(&p.asked),
            grants(&p.grants)
        );
        for (key, machine) in [("machine_asked", &p.machine_asked), ("machine", &p.machine)] {
            if !machine.is_empty() {
                out += &format!("{key} = {}\n", machine_table(machine));
            }
        }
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
/// `machine` as an inline table: `{ fs_read = ["data"], process = ["git"] }`.
fn machine_table(machine: &Machine) -> String {
    let lists = [
        ("fs_read", &machine.fs_read),
        ("fs_write", &machine.fs_write),
        ("connect", &machine.connect),
        ("listen", &machine.listen),
        ("process", &machine.process),
    ];
    let fields: Vec<String> = lists
        .iter()
        .filter(|(_, list)| !list.is_empty())
        .map(|(key, list)| {
            let items: Vec<String> = list.iter().map(|i| quoted(i)).collect();
            format!("{key} = [{}]", items.join(", "))
        })
        .collect();
    format!("{{ {} }}", fields.join(", "))
}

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

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(name: &str) -> String {
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nkind = \"mod\"\n\n[editor]\napi = {API_LEVEL}\n"
        )
    }

    /// The manifest `install` records is the one in the digest it checked:
    /// a swap after the folder was read changes neither.
    #[test]
    fn the_manifest_used_is_the_one_hashed() {
        let dir =
            std::env::temp_dir().join(format!("oxeon-editor-snapshot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(MANIFEST), manifest("first")).unwrap();
        let source = Source::Folder(dir.clone());
        let snapshot = snapshot(&dir).unwrap();
        assert_eq!(snapshot.digest, digest(&dir).unwrap());
        // Swapped between hashing and parsing.
        std::fs::write(dir.join(MANIFEST), manifest("second")).unwrap();
        let declared = read_snapshot(&snapshot, &dir, &source).unwrap();
        assert_eq!(declared.name, "first");
        assert_ne!(snapshot.digest, digest(&dir).unwrap());
        assert_eq!(read(&dir, &source).unwrap().name, "second");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
