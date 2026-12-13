//! Oxeon packages and workspaces: the `Oxeon.toml` format, and finding the
//! crates a project is made of.
//!
//! A package is a folder with an `Oxeon.toml` and a `src` folder:
//! `src/main.ox` for a program, `src/lib.ox` for a library, or both (the
//! program can then use the library by the package's name).
//!
//! ```toml
//! [package]
//! name = "asteroids"
//! version = "0.1.0"
//!
//! [dependencies]
//! physics = { path = "../physics" }
//! semver = { git = "https://github.com/x/semver", tag = "v1.2.0" }
//!
//! [sandbox]
//! fuel = 50_000_000
//! ```
//!
//! A workspace is a folder whose `Oxeon.toml` has a `[workspace]` table
//! listing its packages (`members = ["game", "crates/*"]`); it may be a
//! package too. Commands run in a workspace work on all of its packages,
//! and they share one `target` folder.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub mod approval;
pub mod extension;
pub mod git;
pub mod lock;
pub mod schema;

pub use approval::{APPROVALS, Approval, Approvals};
pub use extension::{ExtensionInfo, check_extension_name, read_extension};
pub use git::{GitRef, GitSource};
pub use lock::{LOCK, Lock, Locked};

/// The file name of a package's or workspace's settings, as Cargo's
/// `Cargo.toml`.
pub const MANIFEST: &str = "Oxeon.toml";

/// What [`MANIFEST`] was called before 0.0.11: still read, and
/// [`Project::old_manifests`] lists the ones to rename.
pub const OLD_MANIFEST: &str = "oxeon.toml";

/// The settings file in `dir`: an `Oxeon.toml`, or an old `oxeon.toml`.
/// Names are compared as written, also where the file system ignores
/// case. Having both is an error.
pub fn manifest_in(dir: &Path) -> Result<Option<PathBuf>, Error> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(None);
    };
    let (mut new, mut old) = (false, false);
    for entry in entries.flatten() {
        if !entry
            .file_type()
            .is_ok_and(|t| t.is_file() || t.is_symlink())
        {
            continue;
        }
        let name = entry.file_name();
        new |= name == MANIFEST;
        old |= name == OLD_MANIFEST;
    }
    match (new, old) {
        (true, true) => Err(Error::at(
            &dir.join(OLD_MANIFEST),
            format!(
                "there's a `{MANIFEST}` here too: remove this one (`{MANIFEST}` is the name now)"
            ),
        )),
        (true, false) => Ok(Some(dir.join(MANIFEST))),
        (false, true) => Ok(Some(dir.join(OLD_MANIFEST))),
        (false, false) => Ok(None),
    }
}

/// The file a game writes its bindings to (the Oxeon declarations of the
/// types it exposes to mods), for the mods and editors near it.
pub const BINDINGS_FILE: &str = "oxeon-bindings.ox";

/// The game's bindings for the mod package in `dir`: [`BINDINGS_FILE`]
/// there or in the folder just above it, and no further, so a file left in
/// a home or temporary folder isn't picked up. The CLI and the language
/// server both find a mod package's bindings this way.
pub fn package_bindings(dir: &Path) -> Option<PathBuf> {
    [Some(dir), dir.parent()]
        .into_iter()
        .flatten()
        .map(|d| d.join(BINDINGS_FILE))
        .find(|f| f.is_file())
}

/// The settings file in `dir`, which must have one.
fn manifest_file(dir: &Path) -> Result<PathBuf, Error> {
    manifest_in(dir)?.ok_or_else(|| Error::at(&dir.join(MANIFEST), "there's no such file"))
}

/// Whether `path` is a package's settings file, by either name.
pub fn is_manifest_name(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n == MANIFEST || n == OLD_MANIFEST)
}

/// The contents of an `Oxeon.toml`.
#[derive(Deserialize, Debug, Default, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub package: Option<Package>,
    #[serde(default)]
    pub dependencies: BTreeMap<String, Dependency>,
    /// The host extensions its code uses, by name: `sqlite = { path = ..
    /// }` or `{ git = .. }`, as dependencies are given.
    #[serde(default)]
    pub extensions: BTreeMap<String, Dependency>,
    pub workspace: Option<Workspace>,
    #[serde(default)]
    pub sandbox: Sandbox,
    /// How its program runs, if not by calling `main` once.
    pub run: Option<Run>,
    /// How its code is compiled.
    #[serde(default)]
    pub profile: Profile,
    /// A Bevy game: its window and assets. Its program (`src/main.ox`) is
    /// the game's root module.
    pub game: Option<Game>,
    /// An editor plugin (a mod): the editor API level it targets.
    pub editor: Option<EditorPlugin>,
}

/// `[editor]`: the package is an editor plugin (docs/EDITOR.md, "The
/// installer"), a mod the editor loads.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EditorPlugin {
    /// The editor API level it's written for (`api = 0`): the editor
    /// refuses a plugin for a level it doesn't support.
    pub api: u32,
}

/// `[game]`: the package is a Bevy game. Its root module, `src/main.ox`,
/// adds the game's systems with `pub fn plugin(app: &mut App)`, as a mod
/// does, with Bevy's built-ins (`Transform`, `Sprite`, `Camera2d`,
/// `Text2d`, `ButtonInput<KeyCode>`, ...) bound; its `[sandbox]` grants
/// it what it grants a program.
#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct Game {
    /// The window's title. Default: the package's name.
    pub title: Option<String>,
    /// The window's width, in logical pixels. Default: 1280, Bevy's.
    pub width: Option<u32>,
    /// The window's height, in logical pixels. Default: 720, Bevy's.
    pub height: Option<u32>,
    /// The folder `AssetServer::load` reads from, in the package. Default:
    /// `assets`, Bevy's.
    pub assets: Option<String>,
}

impl Game {
    /// A window's size when `[game]` doesn't give one: Bevy's default
    /// window's.
    pub const DEFAULT_SIZE: (u32, u32) = (1280, 720);
    /// The largest width or height a window may be given.
    pub const MAX_SIZE: u32 = 16384;
    /// The assets folder when `[game]` doesn't name one: Bevy's.
    pub const DEFAULT_ASSETS: &str = "assets";

    /// The window's title: `title`, or the package's name.
    pub fn title<'a>(&'a self, package: &'a str) -> &'a str {
        self.title.as_deref().unwrap_or(package)
    }

    /// The window's width and height.
    pub fn size(&self) -> (u32, u32) {
        (
            self.width.unwrap_or(Self::DEFAULT_SIZE.0),
            self.height.unwrap_or(Self::DEFAULT_SIZE.1),
        )
    }

    /// The assets folder, relative to the package's.
    pub fn assets(&self) -> &str {
        self.assets.as_deref().unwrap_or(Self::DEFAULT_ASSETS)
    }

    /// Checks its values.
    pub fn check(&self) -> Result<(), String> {
        match self.problems().into_iter().next() {
            Some((_, message)) => Err(message),
            None => Ok(()),
        }
    }

    /// What's wrong with its values, each with its key.
    pub fn problems(&self) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        for (key, value) in [("width", self.width), ("height", self.height)] {
            if let Some(n) = value
                && !(1..=Self::MAX_SIZE).contains(&n)
            {
                out.push((
                    key,
                    format!(
                        "`[game] {key}` is the window's size in pixels, from 1 to {}, not {n}",
                        Self::MAX_SIZE
                    ),
                ));
            }
        }
        if let Some(title) = &self.title
            && title.chars().any(char::is_control)
        {
            out.push((
                "title",
                "`[game] title` is one line of text, without control characters".to_owned(),
            ));
        }
        if let Some(assets) = &self.assets
            && !is_inner_path(assets)
        {
            out.push((
                "assets",
                format!(
                    "`[game] assets` is a folder in the package, like \"assets\": `{assets}` isn't one"
                ),
            ));
        }
        out
    }
}

/// Whether `path` names something inside a package's folder: relative,
/// with `/` between its parts, none of them empty, `.` or `..`.
fn is_inner_path(path: &str) -> bool {
    let path = path.strip_suffix('/').unwrap_or(path);
    !path.is_empty()
        && !path.contains(['\\', ':'])
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// `[profile]`: how a package's code is compiled. Oxeon has one profile,
/// Rust's debug one (what `cargo run`, `cargo test` and `cargo build`
/// make), with Cargo's key for what it lets a package change. A package's
/// own setting, or else its workspace's, applies.
#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Profile {
    /// Whether integer overflow panics (`attempt to add with overflow`)
    /// rather than wrapping as in release builds. Default: `true`.
    pub overflow_checks: Option<bool>,
}

/// `[run]`: a program that runs frame after frame, as a game does: a
/// function called again and again, at a rate (`oxeon run --frames` and
/// `--fps`, written down for `oxeon run` and the executables `oxeon build`
/// makes).
#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct Run {
    /// The function called each frame. Default: `main`.
    pub function: Option<String>,
    /// Frames a second. Default: as fast as they run.
    pub fps: Option<f64>,
    /// How many frames. Default: until it's stopped (Ctrl-C, or
    /// `std::process::exit`).
    pub frames: Option<u64>,
}

impl Run {
    /// The function called each frame.
    pub fn function(&self) -> &str {
        self.function.as_deref().unwrap_or("main")
    }

    /// Checks its values: a function's name, and a rate and a count
    /// `oxeon run`'s options would take.
    pub fn check(&self) -> Result<(), String> {
        match self.problems().into_iter().next() {
            Some((_, message)) => Err(message),
            None => Ok(()),
        }
    }

    /// What's wrong with its values, each with its key.
    pub fn problems(&self) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        if let Some(f) = &self.function {
            let mut chars = f.chars();
            let valid = chars
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !valid {
                out.push((
                    "function",
                    format!(
                        "`[run] function` is a function's name, like \"frame\": `{f}` isn't one"
                    ),
                ));
            }
        }
        if let Some(fps) = self.fps
            && !(fps > 0.0 && fps <= 1000.0)
        {
            out.push((
                "fps",
                format!(
                    "`[run] fps` is a rate from more than 0 to 1000 frames a second, not {fps}"
                ),
            ));
        }
        if self.frames == Some(0) {
            out.push(("frames", "`[run] frames` is at least 1".to_owned()));
        }
        out
    }
}

/// `[package]`.
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Package {
    /// Letters, digits, `-` and `_`, starting with a letter. Code uses it
    /// with `-` as `_` (`my-lib` is `my_lib`).
    pub name: String,
    pub version: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub authors: Vec<String>,
    pub license: Option<String>,
    /// What it's compiled as: a program, or a mod, which can't reach the
    /// operating system.
    #[serde(default)]
    pub kind: Kind,
    /// Experimental features its code uses, as `#![feature(..)]` would
    /// enable them.
    #[serde(default)]
    pub experimental: Vec<String>,
    /// Files bundled into its executable (`assets`, `data/words.txt`), from
    /// the package's folder: the program reads them through `std::fs`,
    /// read-only, under `oxeon run` as built.
    #[serde(default)]
    pub include: Vec<String>,
}

/// `[package] kind`: `"program"` (the default) or `"mod"`.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Program,
    /// Code a game loads: it reaches the game through its systems, never
    /// the operating system (`std::fs`, `std::env`, ...).
    Mod,
}

/// A dependency: `name = { path = "../name" }`, or `name = { git = ".." }`
/// (with a `branch`, `tag` or `rev`).
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(untagged)]
pub enum Dependency {
    /// `name = "1.0"`: a version from a registry (not supported yet).
    Version(String),
    Detailed(DependencyTable),
}

#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct DependencyTable {
    /// A folder with the dependency's `Oxeon.toml`, relative to this one.
    pub path: Option<String>,
    /// From a registry (not supported yet).
    pub version: Option<String>,
    /// A git repository's URL: the package of the dependency's name in it.
    pub git: Option<String>,
    /// With `git`: the branch (instead of the default one), ...
    pub branch: Option<String>,
    /// ... a tag, ...
    pub tag: Option<String>,
    /// ... or a commit.
    pub rev: Option<String>,
}

/// Where a dependency comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DependencySource {
    /// A folder, relative to the depending package's.
    Path(String),
    Git(GitSource),
}

impl Dependency {
    /// Where the dependency `name` comes from, or what's wrong with it.
    pub fn source(&self, name: &str) -> Result<DependencySource, String> {
        let registry = format!(
            "dependencies from a registry aren't supported yet: give its `path` or `git`, like `{name} = {{ git = \"https://..\" }}`"
        );
        let t = match self {
            Dependency::Version(_) => return Err(registry),
            Dependency::Detailed(t) => t,
        };
        let refs: Vec<(&str, &String)> = [("branch", &t.branch), ("tag", &t.tag), ("rev", &t.rev)]
            .into_iter()
            .filter_map(|(k, v)| v.as_ref().map(|v| (k, v)))
            .collect();
        match (&t.path, &t.git) {
            (Some(_), Some(_)) => Err("give its `path` or its `git`, not both".to_owned()),
            (Some(path), None) => match refs.first() {
                Some((key, _)) => Err(format!("`{key}` is for a `git` dependency")),
                None if t.version.is_some() => Err(registry),
                None => Ok(DependencySource::Path(path.clone())),
            },
            (None, Some(url)) => {
                git::check_url(url)?;
                if t.version.is_some() {
                    return Err(registry);
                }
                let reference = match refs.as_slice() {
                    [] => GitRef::DefaultBranch,
                    [("branch", b)] => GitRef::Branch((*b).clone()),
                    [("tag", t)] => GitRef::Tag((*t).clone()),
                    [(_, r)] => GitRef::Rev((*r).clone()),
                    _ => return Err("give one of `branch`, `tag` and `rev`".to_owned()),
                };
                Ok(DependencySource::Git(GitSource {
                    url: url.clone(),
                    reference,
                }))
            }
            (None, None) if t.version.is_some() => Err(registry),
            (None, None) => Err(format!(
                "give its `path` (`{name} = {{ path = \"../{name}\" }}`) or its `git`"
            )),
        }
    }
}

/// Whether loading a project may fetch git dependencies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fetch {
    /// Only what's in the cache, never the network, and `Oxeon.lock` isn't
    /// written (the language server).
    Offline,
    /// What isn't cached is fetched, and new dependencies are locked.
    Allowed,
}

/// How [`Project::find_with`] loads a project.
pub struct LoadOptions<'a> {
    pub fetch: Fetch,
    /// Git dependencies to move to their branch's or tag's newest commit
    /// (`oxeon update`): those named, or all with an empty list.
    pub update: Option<Vec<String>>,
    /// Told what's happening, as a verb and what to: (`Fetching`, a URL),
    /// (`Locking`, `semver to 4f1c..`).
    pub progress: &'a dyn Fn(&str, &str),
}

impl Default for LoadOptions<'_> {
    fn default() -> Self {
        LoadOptions {
            fetch: Fetch::Offline,
            update: None,
            progress: &|_, _| {},
        }
    }
}

/// A package from a git repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitOrigin {
    pub url: String,
    pub commit: String,
}

/// `[workspace]`.
#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    /// The packages' folders, relative to the workspace. A last `*` stands
    /// for every folder in its parent: `crates/*`.
    #[serde(default)]
    pub members: Vec<String>,
    /// Folders `members` matches that aren't packages of the workspace.
    #[serde(default)]
    pub exclude: Vec<String>,
}

/// `[sandbox]`: the limits and capabilities a program runs with.
#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct Sandbox {
    /// Roughly, how many instructions a call may run, or `"unlimited"`.
    pub fuel: Option<Fuel>,
    /// The most memory it may use: bytes, or a size like `"16MiB"`.
    pub max_memory: Option<toml::Value>,
    /// Seed for random numbers, so that a run can be repeated.
    pub seed: Option<u64>,
    /// Only these capabilities.
    pub allow: Option<Vec<String>>,
    /// Not these capabilities.
    pub deny: Option<Vec<String>>,
    /// The environment variables a program can read (`std::env::var`),
    /// by name.
    pub env: Option<Vec<String>>,
    /// The directories a program can use (`std::fs`), relative to the
    /// manifest's folder.
    pub fs: Option<FsGrant>,
    /// Where a program can connect (`std::net`).
    pub net: Option<NetGrant>,
    /// How many threads besides `main` a program may run at once
    /// (`std::thread::spawn`); none if not given.
    pub threads: Option<u32>,
    /// The programs a program may run (`std::process::Command`): names
    /// found on the `PATH`, or paths relative to the manifest's folder.
    pub process: Option<Vec<String>>,
    /// What an editor plugin (a mod the editor loads) may do through the
    /// editor: `editor = ["read", "edit"]`. None unless given.
    pub editor: Option<Vec<EditorGrant>>,
}

/// A grant in `editor = [..]` in `[sandbox]`: what an editor plugin may do
/// through the editor (docs/EDITOR.md, "Grants"). A plugin has only the
/// ones it declares; the editor's user has them all.
#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum EditorGrant {
    /// Read the attached games: their worlds, their time per frame, and
    /// the edit log, which holds their values.
    Read,
    /// Change the attached games (`world.set`, reverting and replaying
    /// edits), and read them, as every edit reads first.
    Edit,
    /// Attach to games and detach from them.
    Sessions,
    /// Name a game's scene file and write kept edits into it: a file on
    /// this machine.
    Scene,
    /// Every grant the editor has, now and later.
    Full,
}

impl EditorGrant {
    /// Every grant but `full`.
    pub const ALL: [EditorGrant; 4] = [
        EditorGrant::Read,
        EditorGrant::Edit,
        EditorGrant::Sessions,
        EditorGrant::Scene,
    ];

    /// Its name in `editor = [..]`.
    pub const fn name(self) -> &'static str {
        match self {
            EditorGrant::Read => "read",
            EditorGrant::Edit => "edit",
            EditorGrant::Sessions => "sessions",
            EditorGrant::Scene => "scene",
            EditorGrant::Full => "full",
        }
    }

    /// What it lets a plugin do, as the installer shows it.
    pub const fn summary(self) -> &'static str {
        match self {
            EditorGrant::Read => "read the games the editor is attached to, and the edit log",
            EditorGrant::Edit => "change the games the editor is attached to (and read them)",
            EditorGrant::Sessions => "attach the editor to games and detach it",
            EditorGrant::Scene => "name a game's scene file and write kept edits into it",
            EditorGrant::Full => "everything the editor can do, now and in later versions",
        }
    }

    /// The grants it gives: `edit` gives `read` too, `full` every one.
    pub fn gives(self) -> &'static [EditorGrant] {
        match self {
            EditorGrant::Read => &[EditorGrant::Read],
            EditorGrant::Edit => &[EditorGrant::Edit, EditorGrant::Read],
            EditorGrant::Sessions => &[EditorGrant::Sessions],
            EditorGrant::Scene => &[EditorGrant::Scene],
            EditorGrant::Full => &EditorGrant::ALL,
        }
    }
}

impl fmt::Display for EditorGrant {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// `fuel` in `[sandbox]` (and `oxeon run --fuel`): how many instructions,
/// roughly, a call may run before it's stopped, or `"unlimited"` for a
/// program that runs until it's done (a server, a service). Mods always
/// have a limit: the game sets it.
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(try_from = "RawFuel")]
pub enum Fuel {
    Limit(u64),
    Unlimited,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawFuel {
    Number(u64),
    Text(String),
}

impl TryFrom<RawFuel> for Fuel {
    type Error = String;
    fn try_from(raw: RawFuel) -> Result<Fuel, String> {
        match raw {
            RawFuel::Number(n) => Fuel::limit(n),
            RawFuel::Text(t) => t.parse(),
        }
    }
}

impl Fuel {
    /// `n` as a limit: 0 is refused (it would stop the program at once).
    fn limit(n: u64) -> Result<Fuel, String> {
        if n == 0 {
            Err("`fuel = 0` would stop the program before it starts: give a number of instructions, or \"unlimited\"".to_owned())
        } else {
            Ok(Fuel::Limit(n))
        }
    }
}

impl std::str::FromStr for Fuel {
    type Err = String;
    /// A number (`5000000`, `5_000_000`) or `unlimited`.
    fn from_str(s: &str) -> Result<Fuel, String> {
        if s == "unlimited" {
            return Ok(Fuel::Unlimited);
        }
        match s.replace('_', "").parse::<u64>() {
            Ok(n) => Fuel::limit(n),
            Err(_) => Err(format!(
                "`{s}` isn't a fuel limit: give a number of instructions, or \"unlimited\""
            )),
        }
    }
}

impl std::fmt::Display for Fuel {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Fuel::Limit(n) => write!(f, "{n}"),
            Fuel::Unlimited => f.write_str("unlimited"),
        }
    }
}

/// `fs = { read = ["data"], write = ["out"] }` in `[sandbox]`.
#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct FsGrant {
    /// Directories it can read.
    #[serde(default)]
    pub read: Vec<String>,
    /// Directories it can read and write.
    #[serde(default)]
    pub write: Vec<String>,
}

/// `net = { connect = ["example.com:80", "localhost:*"] }` in `[sandbox]`.
#[derive(Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct NetGrant {
    /// Where it can connect, or send a datagram (`std::net::UdpSocket`):
    /// `host:port`, or `host:*` for any port. A name is granted as itself,
    /// an address (`127.0.0.1:80`, `[::1]:80`) as itself.
    #[serde(default)]
    pub connect: Vec<String>,
    /// Where it can listen (`std::net::TcpListener::bind`) or bind a UDP
    /// socket (`UdpSocket::bind`), the same way:
    /// `127.0.0.1:8080`, `0.0.0.0:*`.
    #[serde(default)]
    pub listen: Vec<String>,
}

impl FsGrant {
    /// Each directory is in the package: relative, without `..`. (Another
    /// is granted on the command line, `oxeon run --fs-read`, by whoever
    /// runs it, not by the package.)
    pub fn check(&self) -> Result<(), String> {
        for dir in self.read.iter().chain(&self.write) {
            let path = Path::new(dir);
            if dir.is_empty()
                || path.has_root()
                || dir.starts_with(['/', '\\'])
                || dir.contains(':')
                || dir.starts_with('~')
                || path
                    .components()
                    .any(|c| c == std::path::Component::ParentDir)
                || dir.split(['/', '\\']).any(|p| p == "..")
            {
                return Err(format!(
                    "`{dir}` in `fs`: give a folder in the package, relative to its `Oxeon.toml` (`data`); \
                     grant one elsewhere when running it (`oxeon run --fs-read DIR`)"
                ));
            }
        }
        Ok(())
    }
}

impl NetGrant {
    /// Each address is `host:port` (or `host:*`).
    pub fn check(&self) -> Result<(), String> {
        for addr in self.connect.iter().chain(&self.listen) {
            check_connect(addr)?;
        }
        Ok(())
    }
}

/// Whether `program` can be in `process`: a name, or a path in the
/// package (a program elsewhere is named on the `PATH`, or granted with
/// `oxeon run --process`).
pub fn check_program(program: &str) -> Result<(), String> {
    let bad = |why: &str| Err(format!("`{program}` in `process`: {why}"));
    if program.is_empty() || program.trim() != program || program.chars().any(char::is_control) {
        return bad("give a program's name (`git`) or a path in the package (`./tools/build.sh`)");
    }
    let path = Path::new(program);
    if path.has_root()
        || program.starts_with(['/', '\\', '~'])
        || program.contains(':')
        || program.split(['/', '\\']).any(|p| p == "..")
    {
        return bad(
            "give a name found on the `PATH` (`git`) or a path in the package (`./tools/build.sh`); \
             grant another when running it (`oxeon run --process PATH`)",
        );
    }
    Ok(())
}

/// Whether `addr` can be in `net`'s `connect`: `host:port` or `host:*`.
pub fn check_connect(addr: &str) -> Result<(), String> {
    let bad = |why: &str| Err(format!("`{addr}` in `net`: {why}"));
    let Some((host, port)) = addr.rsplit_once(':') else {
        return bad("give it a port (`host:port`, or `host:*` for any)");
    };
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    if host.is_empty() || host.contains(['/', ' ', '[', ']']) {
        return bad("the host is missing or isn't a name or an address");
    }
    if port != "*" && port.parse::<u16>().is_err() {
        return bad("the port is a number from 0 to 65535, or `*`");
    }
    Ok(())
}

impl Manifest {
    /// Parses and checks an `Oxeon.toml`.
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let manifest: Manifest = toml::from_str(text).map_err(|e| e.to_string())?;
        if let Some(net) = &manifest.sandbox.net {
            net.check()?;
        }
        if let Some(fs) = &manifest.sandbox.fs {
            fs.check()?;
        }
        for program in manifest.sandbox.process.iter().flatten() {
            check_program(program)?;
        }
        if let Some(package) = &manifest.package {
            check_name(&package.name)?;
        }
        for name in manifest.extensions.keys() {
            check_extension_name(name)?;
        }
        if let Some(message) = mod_problem(&manifest) {
            return Err(message);
        }
        if manifest.editor.is_some()
            && manifest
                .package
                .as_ref()
                .is_none_or(|p| p.kind != Kind::Mod)
        {
            return Err(
                "`[editor]` is an editor plugin's, which is a mod: add `kind = \"mod\"` to `[package]`"
                    .to_owned(),
            );
        }
        if manifest.sandbox.editor.is_some()
            && manifest
                .package
                .as_ref()
                .is_none_or(|p| p.kind != Kind::Mod)
        {
            return Err(
                "`editor` in `[sandbox]` grants an editor plugin, which is a mod: add `kind = \"mod\"` to `[package]` (a program reaches the editor through nothing)"
                    .to_owned(),
            );
        }
        if !manifest.extensions.is_empty() && manifest.package.is_none() {
            return Err("`[extensions]` are a package's: it needs a `[package]`".to_owned());
        }
        if let Some(run) = &manifest.run {
            if manifest.package.is_none() {
                return Err("`[run]` is for a package's program: it needs a `[package]`".to_owned());
            }
            run.check()?;
        }
        if let Some(game) = &manifest.game {
            game_problem(&manifest).map_or(Ok(()), Err)?;
            game.check()?;
        }
        Ok(manifest)
    }

    /// Reads and parses the `Oxeon.toml` at `path`.
    pub fn read(path: &Path) -> Result<Manifest, Error> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error::at(path, format!("could not read it: {e}")))?;
        Manifest::parse(&text).map_err(|message| Error::at(path, message))
    }
}

/// Why a mod's manifest can't be: a mod reaches the game through its
/// systems, never the operating system, so it has no host extensions and
/// no `[sandbox]` grants of the system (the game's sandbox is the mod's).
fn mod_problem(manifest: &Manifest) -> Option<String> {
    if manifest.package.as_ref()?.kind != Kind::Mod {
        return None;
    }
    if !manifest.extensions.is_empty() {
        return Some(
            "a mod can't use host extensions: remove `[extensions]` (a mod reaches the game through its systems, never the operating system)"
                .to_owned(),
        );
    }
    let sandbox = &manifest.sandbox;
    // An editor plugin (a mod with `[editor]`) may ask for the machine's
    // `fs`, `net` and `process`, which the editor's user approves when
    // installing it (docs/EDITOR.md, "Grants"); a game's mod never.
    let plugin = manifest.editor.is_some();
    let grant = [
        ("env", sandbox.env.is_some()),
        ("fs", sandbox.fs.is_some() && !plugin),
        ("net", sandbox.net.is_some() && !plugin),
        ("threads", sandbox.threads.is_some()),
        ("process", sandbox.process.is_some() && !plugin),
    ]
    .into_iter()
    .find(|(_, set)| *set)?
    .0;
    if plugin {
        return Some(format!(
            "an editor plugin can't be granted `{grant}` in `[sandbox]`: remove it (it reaches the machine only through `fs`, `net` and `process`, which the editor's user approves)"
        ));
    }
    Some(format!(
        "a mod can't be granted `{grant}` in `[sandbox]`: remove it (a mod's limits are the game's, and it never reaches the operating system)"
    ))
}

/// Why a manifest with `[game]` can't have it: a game is a package's
/// program, run by Bevy (not `[run]`'s frame loop), and not a mod.
pub fn game_problem(manifest: &Manifest) -> Option<String> {
    manifest.game.as_ref()?;
    let Some(package) = &manifest.package else {
        return Some("`[game]` is for a package's program: it needs a `[package]`".to_owned());
    };
    if package.kind == Kind::Mod {
        return Some(
            "a package with `[game]` is a game, not a mod: remove `kind = \"mod\"` (the game's root module may reach the operating system through its `[sandbox]`; the mods it loads may not)"
                .to_owned(),
        );
    }
    if manifest.run.is_some() {
        return Some(
            "a game runs frame after frame in Bevy's schedules (`app.add_systems(Update, ..)`): remove `[run]`"
                .to_owned(),
        );
    }
    None
}

/// Whether `name` can be a package's name.
pub fn check_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !valid {
        return Err(format!(
            "`{name}` isn't a valid package name: use letters, digits, `-` and `_`, starting with a letter"
        ));
    }
    let code_name = name.replace('-', "_");
    if RESERVED.contains(&code_name.as_str()) {
        return Err(format!(
            "`{name}` can't be a package's name: `{code_name}` is a keyword or a built-in crate"
        ));
    }
    Ok(())
}

/// Names code can't use for a crate.
const RESERVED: &[&str] = &[
    "std",
    "core",
    "alloc",
    "rand",
    "native_tls",
    "crate",
    "self",
    "super",
    "Self",
    "as",
    "async",
    "await",
    "break",
    "const",
    "continue",
    "dyn",
    "else",
    "enum",
    "extern",
    "false",
    "fn",
    "for",
    "if",
    "impl",
    "in",
    "let",
    "loop",
    "match",
    "mod",
    "move",
    "mut",
    "pub",
    "ref",
    "return",
    "static",
    "struct",
    "trait",
    "true",
    "type",
    "unsafe",
    "use",
    "where",
    "while",
];

/// A problem with a project, and the file it's in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub path: Option<PathBuf>,
    pub message: String,
}

impl Error {
    fn at(path: &Path, message: impl Into<String>) -> Error {
        Error {
            path: Some(path.to_owned()),
            message: message.into(),
        }
    }

    fn new(message: impl Into<String>) -> Error {
        Error {
            path: None,
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(path) => write!(f, "{}: {}", path.display(), self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for Error {}

/// A package of a project.
#[derive(Debug, Clone, PartialEq)]
pub struct PackageInfo {
    /// Its `[package] name`.
    pub name: String,
    /// The folder with its `Oxeon.toml`.
    pub dir: PathBuf,
    pub manifest: Manifest,
    /// `src/lib.ox`, if it has one.
    pub lib: Option<PathBuf>,
    /// `src/main.ox`, if it has one.
    pub bin: Option<PathBuf>,
    /// Its dependencies: the name its code uses for each, and the
    /// package's index in [`Project::packages`].
    pub deps: Vec<(String, usize)>,
    /// Where it was checked out from, for a git dependency.
    pub git: Option<GitOrigin>,
    /// The host extensions its `[extensions]` names, in order of name.
    pub extensions: Vec<ExtensionInfo>,
}

impl PackageInfo {
    /// The name code uses for it: `my-lib` is `my_lib`.
    pub fn crate_name(&self) -> String {
        self.name.replace('-', "_")
    }

    /// The name mods share this package's types under when they depend on
    /// it: its crate name, the part of its version Cargo keeps compatible
    /// (`0.1.4` is `common@0.1`, `1.2.0` is `common@1`, `0.0.3` is
    /// `common@0.0.3`, a pre-release whole; no version is `0.0.0`), as
    /// Cargo resolves compatible versions of a dependency to one crate, and
    /// where it's from ([`PackageInfo::source_hash`], for a project in the
    /// folder `root`): `common@0.1#9f3c..`, as Cargo keeps packages of one
    /// name from two sources apart.
    pub fn shared_name(&self, root: Option<&Path>) -> String {
        let version = self
            .manifest
            .package
            .as_ref()
            .and_then(|p| p.version.as_deref())
            .unwrap_or("0.0.0");
        let core = version.split('+').next().unwrap_or(version);
        let compatible = if core.contains('-') {
            core.to_owned()
        } else {
            let parts: Vec<&str> = core.split('.').collect();
            let part = |i: usize| parts.get(i).copied().unwrap_or("0");
            let zero = |s: &str| s.trim_start_matches('0').is_empty();
            if !zero(part(0)) {
                part(0).to_owned()
            } else if !zero(part(1)) {
                format!("0.{}", part(1))
            } else {
                format!("0.0.{}", part(2))
            }
        };
        format!(
            "{}@{compatible}#{}",
            self.crate_name(),
            self.source_hash(root)
        )
    }

    /// Where it's from, hashed (FNV-1a, the same on every machine), for a
    /// project in the folder `root` ([`Project::root`], canonical; `None`
    /// to hash every path dependency by its absolute folder): a git dependency
    /// by its repository's URL and commit; a path dependency inside `root`
    /// by its path from there (`common`, `/` between parts), so every
    /// checkout of the project agrees; one outside it by its absolute
    /// folder, which differs between machines and checkouts. Folders are
    /// canonical, so two mods reaching one by two paths agree. A
    /// registry's would go by the registry's name and version, once
    /// registries are supported. The hash only keeps sources apart: which
    /// shared names a mod compiled ahead of time may use is the game's to
    /// say, not the hash's.
    pub fn source_hash(&self, root: Option<&Path>) -> String {
        let source = match &self.git {
            Some(git) => format!("git+{}#{}", git.url, git.commit),
            None => match root.and_then(|root| self.dir.strip_prefix(root).ok()) {
                Some(inside) => {
                    let parts: Vec<String> = inside
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect();
                    format!("path+./{}", parts.join("/"))
                }
                None => format!("path+{}", self.dir.display()),
            },
        };
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in source.bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        format!("{h:016x}")
    }

    /// Its `[game]`, if it's a game.
    pub fn game(&self) -> Option<&Game> {
        self.manifest.game.as_ref()
    }

    pub fn manifest_path(&self) -> PathBuf {
        manifest_in(&self.dir)
            .ok()
            .flatten()
            .unwrap_or_else(|| self.dir.join(MANIFEST))
    }
}

/// A package or a workspace, with the packages it depends on.
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    /// The workspace's folder, or the package's if it isn't in one.
    pub root: PathBuf,
    /// Its packages (a workspace's members, in order), then the packages
    /// they depend on that aren't members.
    pub packages: Vec<PackageInfo>,
    /// How many of [`Project::packages`] are its own (the rest are
    /// dependencies).
    pub members: usize,
    /// The root's `[sandbox]`... and the rest of its `Oxeon.toml`.
    pub manifest: Manifest,
    /// Whether its path dependencies' shared names hash their absolute
    /// folders, not their paths from [`Project::root`]
    /// ([`PackageInfo::source_hash`]): for projects that aren't one
    /// game's, such as the editor's plugins, each its own root, whose
    /// bundled `common/` folders would otherwise share one name.
    pub shared_paths_absolute: bool,
}

/// What to compile of a package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// `src/main.ox`, a program.
    Bin,
    /// `src/lib.ox`, a library.
    Lib,
}

/// A crate to compile: its name, root file and dependencies, the name
/// each is used by and its index in the list [`Project::crates`] returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrateSpec {
    pub name: String,
    pub root: PathBuf,
    /// Its package's folder, which `include_str!` and `include_bytes!`
    /// read only inside.
    pub dir: PathBuf,
    pub deps: Vec<(String, usize)>,
    /// Its root's text, for a crate that isn't files (`ext`, a package's
    /// host extensions): `root` then only names it.
    pub text: Option<String>,
    /// Files of its root's modules that aren't next to it: `ext`'s module
    /// for each extension is the extension's own file.
    pub modules: Vec<(String, PathBuf)>,
    /// For a dependency, the name mods share its types under
    /// ([`PackageInfo::shared_name`]); `None` for the crate being built, whose
    /// types are its own.
    pub shared: Option<String>,
}

/// The name a package's code uses for its host extensions' crate:
/// `ext::sqlite`.
pub const EXTENSIONS_CRATE: &str = "ext";

impl Project {
    /// The project `start` is in: the nearest `Oxeon.toml` in it or a folder
    /// above with a `[package]` or `[workspace]`, and the workspace that
    /// package belongs to, if any.
    /// Its settings files still called `oxeon.toml` ([`OLD_MANIFEST`]), to
    /// rename to `Oxeon.toml`.
    pub fn old_manifests(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<&Path> = vec![&self.root];
        dirs.extend(self.packages.iter().map(|p| p.dir.as_path()));
        let mut out: Vec<PathBuf> = dirs
            .into_iter()
            .filter_map(|d| manifest_in(d).ok().flatten())
            .filter(|p| p.file_name().is_some_and(|n| n == OLD_MANIFEST))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// [`Project::find_with`] without fetching: git dependencies must be
    /// cached and locked already.
    pub fn find(start: &Path) -> Result<Project, Error> {
        Project::find_with(start, &LoadOptions::default())
    }

    /// The project `start` is in ([`Project::find`]), loaded as `options`
    /// say: git dependencies fetched or not, and moved or not.
    pub fn find_with(start: &Path, options: &LoadOptions) -> Result<Project, Error> {
        let start =
            canonical(start).map_err(|e| Error::at(start, format!("could not open it: {e}")))?;
        let mut nearest = None;
        for dir in start.ancestors() {
            if let Some(path) = manifest_in(dir)? {
                nearest = Some(path);
                break;
            }
        }
        let nearest = nearest.ok_or_else(|| {
                Error::new(format!(
                    "could not find `{MANIFEST}` in `{}` or a folder above it (make a package with `oxeon new`)",
                    start.display()
                ))
            })?;
        let manifest = Manifest::read(&nearest)?;
        let dir = nearest.parent().expect("a file's folder").to_owned();
        if manifest.workspace.is_some() {
            return Project::load_with(&dir, manifest, options);
        }
        if manifest.package.is_none() {
            return Err(Error::at(
                &nearest,
                "it has no `[package]` or `[workspace]` (to run one file, give its path)",
            ));
        }
        // A workspace above that lists this package.
        for above in dir.ancestors().skip(1) {
            let Ok(Some(path)) = manifest_in(above) else {
                continue;
            };
            let Ok(outer) = Manifest::read(&path) else {
                continue;
            };
            if let Some(ws) = &outer.workspace
                && members(above, ws)?.iter().any(|m| m == &dir)
            {
                return Project::load_with(above, outer, options);
            }
        }
        Project::load_with(&dir, manifest, options)
    }

    /// The project whose `Oxeon.toml` (already read) is in `root`, without
    /// fetching ([`Project::load_with`]).
    pub fn load(root: &Path, manifest: Manifest) -> Result<Project, Error> {
        Project::load_with(root, manifest, &LoadOptions::default())
    }

    /// The project whose `Oxeon.toml` (already read) is in `root`, its git
    /// dependencies at the commits `Oxeon.lock` names (and, as `options`
    /// allow, fetched, locked or moved).
    pub fn load_with(
        root: &Path,
        manifest: Manifest,
        options: &LoadOptions,
    ) -> Result<Project, Error> {
        let mut dirs = Vec::new();
        if manifest.package.is_some() {
            dirs.push(root.to_owned());
        }
        if let Some(ws) = &manifest.workspace {
            for m in members(root, ws)? {
                if !dirs.contains(&m) {
                    dirs.push(m);
                }
            }
        }
        let mut project = Project {
            root: root.to_owned(),
            packages: Vec::new(),
            members: 0,
            manifest: manifest.clone(),
            shared_paths_absolute: false,
        };
        for d in &dirs {
            let m = if d == root {
                manifest.clone()
            } else {
                Manifest::read(&manifest_file(d)?)?
            };
            project.add(d, m)?;
        }
        project.members = project.packages.len();
        let lock_path = root.join(LOCK);
        let lock = Lock::read(&lock_path)?;
        let mut locked: Vec<Locked> = Vec::new();
        // Their dependencies, and theirs.
        let mut i = 0;
        while i < project.packages.len() {
            let deps = project.packages[i].manifest.dependencies.clone();
            let dir = project.packages[i].dir.clone();
            let manifest_path = project.packages[i].manifest_path();
            for (alias, dep) in deps {
                let at = |message: String| {
                    Error::at(&manifest_path, format!("dependency `{alias}`: {message}"))
                };
                let (dep_dir, origin) = match dep.source(&alias).map_err(at)? {
                    DependencySource::Path(path) => {
                        let dep_dir =
                            canonical(dir.join(&path)).map_err(|e| at(format!("`{path}`: {e}")))?;
                        (dep_dir, None)
                    }
                    DependencySource::Git(source) => {
                        let (dep_dir, origin, entry) =
                            git_checkout(&alias, &source, &lock, options, package_in)
                                .map_err(at)?;
                        locked.push(entry);
                        (dep_dir, Some(origin))
                    }
                };
                let index = match project.packages.iter().position(|p| p.dir == dep_dir) {
                    Some(index) => index,
                    None => {
                        let m = Manifest::read(&manifest_file(&dep_dir)?)?;
                        let index = project.add(&dep_dir, m)?;
                        project.packages[index].git = origin;
                        index
                    }
                };
                let dep = &project.packages[index];
                if dep.lib.is_none() {
                    return Err(Error::at(
                        &manifest_path,
                        format!(
                            "dependency `{alias}`: `{}` has no library (`src/lib.ox`)",
                            dep.name
                        ),
                    ));
                }
                project.packages[i]
                    .deps
                    .push((alias.replace('-', "_"), index));
            }
            let extensions = project.packages[i].manifest.extensions.clone();
            for (name, ext) in extensions {
                let at = |message: String| {
                    Error::at(&manifest_path, format!("extension `{name}`: {message}"))
                };
                let registry = matches!(&ext, Dependency::Version(_))
                    || matches!(&ext, Dependency::Detailed(t) if t.version.is_some());
                if registry {
                    return Err(at(format!(
                        "extensions from crates.io aren't supported yet: give its crate's `path` or `git`, like `{name} = {{ path = \"../oxeon-ext-{name}\" }}`"
                    )));
                }
                let info = match ext.source(&name).map_err(at)? {
                    DependencySource::Path(path) => {
                        let ext_dir =
                            canonical(dir.join(&path)).map_err(|e| at(format!("`{path}`: {e}")))?;
                        read_extension(&ext_dir, &name).map_err(at)?
                    }
                    DependencySource::Git(source) => {
                        let (ext_dir, origin, entry) =
                            git_checkout(&name, &source, &lock, options, extension::extension_in)
                                .map_err(at)?;
                        locked.push(entry);
                        ExtensionInfo {
                            git: Some(origin),
                            ..read_extension(&ext_dir, &name).map_err(at)?
                        }
                    }
                };
                project.packages[i].extensions.push(info);
            }
            i += 1;
        }
        // The lock, kept up to date: what's used now, nothing else.
        let now = Lock::new(locked);
        if options.fetch == Fetch::Allowed
            && now != lock
            && (lock_path.is_file() || !now.packages.is_empty())
        {
            std::fs::write(&lock_path, now.to_text())
                .map_err(|e| Error::at(&lock_path, format!("could not write it: {e}")))?;
        }
        if let Some(names) = &options.update
            && let Some(missing) = names
                .iter()
                .find(|n| !now.packages.iter().any(|p| &&p.name == n))
        {
            return Err(Error::new(format!(
                "no git dependency is named `{missing}`"
            )));
        }
        Ok(project)
    }

    fn add(&mut self, dir: &Path, manifest: Manifest) -> Result<usize, Error> {
        let path = manifest_file(dir)?;
        let Some(package) = &manifest.package else {
            return Err(Error::at(&path, "it has no `[package]`"));
        };
        let src = dir.join("src");
        let lib = Some(src.join("lib.ox")).filter(|p| p.is_file());
        let bin = Some(src.join("main.ox")).filter(|p| p.is_file());
        if manifest.game.is_some() && bin.is_none() {
            return Err(Error::at(
                &path,
                "the game has no `src/main.ox`, its root module, with `pub fn plugin(app: &mut App)`",
            ));
        }
        if lib.is_none() && bin.is_none() {
            return Err(Error::at(
                &path,
                "the package has no `src/main.ox` (a program) or `src/lib.ox` (a library)",
            ));
        }
        if let Some(other) = self.packages.iter().find(|p| p.name == package.name) {
            return Err(Error::at(
                &path,
                format!(
                    "two packages are named `{}` (the other is in `{}`)",
                    package.name,
                    other.dir.display()
                ),
            ));
        }
        self.packages.push(PackageInfo {
            name: package.name.clone(),
            dir: dir.to_owned(),
            manifest,
            lib,
            bin,
            deps: Vec::new(),
            git: None,
            extensions: Vec::new(),
        });
        Ok(self.packages.len() - 1)
    }

    /// The project's own packages (not the dependencies outside it).
    pub fn own(&self) -> &[PackageInfo] {
        &self.packages[..self.members]
    }

    /// The package named `name`.
    pub fn package(&self, name: &str) -> Option<usize> {
        self.packages.iter().position(|p| p.name == name)
    }

    /// The experimental features package `index` and the packages it
    /// depends on enable in `[package]`.
    pub fn experimental(&self, index: usize) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut stack = vec![index];
        let mut seen = vec![false; self.packages.len()];
        while let Some(i) = stack.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            let p = &self.packages[i];
            if let Some(package) = &p.manifest.package {
                for f in &package.experimental {
                    if !out.contains(f) {
                        out.push(f.clone());
                    }
                }
            }
            stack.extend(p.deps.iter().map(|d| d.1));
        }
        out
    }

    /// Where builds go: `target/` in the project's root.
    pub fn target_dir(&self) -> PathBuf {
        self.root.join("target")
    }

    /// The crates to compile `target` of package `index`: the root first,
    /// then every crate it depends on, each once. A program also gets its
    /// package's library, by the package's name.
    pub fn crates(&self, index: usize, target: Target) -> Result<Vec<CrateSpec>, Error> {
        let package = &self.packages[index];
        let root = match target {
            Target::Bin => package.bin.clone(),
            Target::Lib => package.lib.clone(),
        }
        .ok_or_else(|| {
            Error::at(
                &package.manifest_path(),
                match target {
                    Target::Bin => format!(
                        "`{}` is a library: it has no `src/main.ox` to run",
                        package.name
                    ),
                    Target::Lib => format!("`{}` has no `src/lib.ox`", package.name),
                },
            )
        })?;
        let mut crates = vec![CrateSpec {
            name: package.crate_name(),
            root,
            dir: package.dir.clone(),
            deps: Vec::new(),
            text: None,
            modules: Vec::new(),
            shared: None,
        }];
        // Package index -> crate index, for libraries.
        let mut done: Vec<Option<usize>> = vec![None; self.packages.len()];
        let mut deps = Vec::new();
        if target == Target::Bin && package.lib.is_some() {
            let lib = self.lib_crate(index, &mut crates, &mut done, &mut vec![index])?;
            deps.push((package.crate_name(), lib));
        }
        for (alias, dep) in &package.deps {
            let lib = self.lib_crate(*dep, &mut crates, &mut done, &mut vec![index])?;
            deps.push((alias.clone(), lib));
        }
        if let Some(ext) = self.extensions_crate(index, &mut crates) {
            deps.push((EXTENSIONS_CRATE.to_owned(), ext));
        }
        crates[0].deps = deps;
        Ok(crates)
    }

    /// The crate `ext` for package `index`'s host extensions, a module for
    /// each, added to `crates` once; `None` if it has none.
    fn extensions_crate(&self, index: usize, crates: &mut Vec<CrateSpec>) -> Option<usize> {
        let package = &self.packages[index];
        if package.extensions.is_empty() {
            return None;
        }
        if let Some(i) = crates.iter().position(|c| {
            c.name == EXTENSIONS_CRATE && c.text.is_some() && c.dir == self.extensions_dir(index)
        }) {
            return Some(i);
        }
        let text: String = package
            .extensions
            .iter()
            .map(|e| format!("pub mod {};\n", e.name))
            .collect();
        let dir = self.extensions_dir(index);
        crates.push(CrateSpec {
            name: EXTENSIONS_CRATE.to_owned(),
            root: dir.join("lib.ox"),
            dir,
            deps: Vec::new(),
            text: Some(text),
            modules: package
                .extensions
                .iter()
                .map(|e| (e.name.clone(), e.source()))
                .collect(),
            shared: None,
        });
        Some(crates.len() - 1)
    }

    /// Where package `index`'s `ext` crate would be, if it were files: it
    /// names that crate, and nothing is written there.
    fn extensions_dir(&self, index: usize) -> PathBuf {
        self.target_dir()
            .join("ext")
            .join(&self.packages[index].name)
    }

    /// Adds package `index`'s library and its dependencies to `crates`
    /// (once), and returns its crate index. `path` is the chain of packages
    /// that led here, for finding cycles.
    /// The folder path dependencies' shared names are hashed from
    /// ([`PackageInfo::source_hash`]): the root, canonical (refused if it
    /// can't be), or none with [`Project::shared_paths_absolute`].
    fn shared_root(&self) -> Result<Option<PathBuf>, Error> {
        if self.shared_paths_absolute {
            return Ok(None);
        }
        canonical(&self.root)
            .map(Some)
            .map_err(|e| Error::at(&self.root, format!("could not open it: {e}")))
    }

    fn lib_crate(
        &self,
        index: usize,
        crates: &mut Vec<CrateSpec>,
        done: &mut Vec<Option<usize>>,
        path: &mut Vec<usize>,
    ) -> Result<usize, Error> {
        if let Some(c) = done[index] {
            return Ok(c);
        }
        let package = &self.packages[index];
        if path[1..].contains(&index) || (path.len() > 1 && path[0] == index) {
            let names: Vec<&str> = path
                .iter()
                .chain([&index])
                .map(|&i| self.packages[i].name.as_str())
                .collect();
            return Err(Error::at(
                &package.manifest_path(),
                format!("cyclic dependency: {}", names.join(" -> ")),
            ));
        }
        let lib = package
            .lib
            .clone()
            .expect("dependencies are checked to have a library");
        // A package's own library has its extensions, and no other.
        if index != path[0] && !package.extensions.is_empty() {
            return Err(Error::at(
                &package.manifest_path(),
                format!(
                    "`{}` uses host extensions (`[extensions]`), which a dependency can't do yet: only the package that's run or built can",
                    package.name
                ),
            ));
        }
        crates.push(CrateSpec {
            name: package.crate_name(),
            root: lib,
            dir: package.dir.clone(),
            deps: Vec::new(),
            text: None,
            modules: Vec::new(),
            // A program's own library is its own; a dependency's types are
            // shared with the other mods depending on it.
            shared: match index != path[0] {
                true => Some(package.shared_name(self.shared_root()?.as_deref())),
                false => None,
            },
        });
        let me = crates.len() - 1;
        path.push(index);
        let mut deps = Vec::new();
        for (alias, dep) in &package.deps {
            let c = self.lib_crate(*dep, crates, done, path)?;
            deps.push((alias.clone(), c));
        }
        path.pop();
        if index == path[0]
            && let Some(ext) = self.extensions_crate(index, crates)
        {
            deps.push((EXTENSIONS_CRATE.to_owned(), ext));
        }
        crates[me].deps = deps;
        done[index] = Some(me);
        Ok(me)
    }
}

/// The git dependency or extension `name` from `source`: its folder in the
/// repository (as `find` finds it there), where it came from, and its entry
/// for `Oxeon.lock`. The commit is the one `lock` names, unless it's being
/// updated or there's none: then (if fetching is allowed) the newest its
/// reference names.
fn git_checkout(
    name: &str,
    source: &GitSource,
    lock: &Lock,
    options: &LoadOptions,
    find: fn(&Path, &str) -> Result<PathBuf, String>,
) -> Result<(PathBuf, GitOrigin, Locked), String> {
    let key = source.key();
    let updating = options
        .update
        .as_ref()
        .is_some_and(|names| names.is_empty() || names.iter().any(|n| n == name));
    let locked = lock.commit(name, &key).filter(|_| !updating);
    let offline = options.fetch == Fetch::Offline;
    let not_fetched = || {
        format!(
            "`{}` isn't fetched yet: run `oxeon check` to fetch it",
            source.url
        )
    };
    let home = git::oxeon_home()?;
    let db = git::db_dir(&home, name, &source.url);
    let commit = match locked {
        Some(commit) => {
            if git::checked_out(&home, name, &source.url, commit).is_none()
                && !git::has_commit(&db, commit)
            {
                if offline {
                    return Err(not_fetched());
                }
                (options.progress)("Fetching", &source.url);
                git::fetch(&db, source)?;
                if !git::has_commit(&db, commit) {
                    return Err(format!(
                        "`{}` has no commit {commit}, which `{LOCK}` names: run `oxeon update {name}`",
                        source.url
                    ));
                }
            }
            commit.to_owned()
        }
        None => {
            if offline {
                return Err(not_fetched());
            }
            (options.progress)("Fetching", &source.url);
            git::fetch(&db, source)?;
            let commit = git::resolve(&db, &source.reference)
                .map_err(|e| format!("`{}`: {e}", source.url))?;
            (options.progress)("Locking", &format!("{name} to {}", &commit[..12]));
            commit
        }
    };
    let checkout = git::checkout(&home, name, &source.url, &db, &commit)?;
    let dir = find(&checkout, name).map_err(|e| format!("`{}`: {e}", source.url))?;
    let dir = canonical(&dir).map_err(|e| e.to_string())?;
    Ok((
        dir,
        GitOrigin {
            url: source.url.clone(),
            commit: commit.clone(),
        },
        Locked {
            name: name.to_owned(),
            source: key,
            commit,
        },
    ))
}

/// The folder of the package named `name` in the repository checked out in
/// `root`: the one `Oxeon.toml` (outside `.git` and `target`) whose
/// `[package]` has that name, as Cargo finds a package in a repository.
fn package_in(root: &Path, name: &str) -> Result<PathBuf, String> {
    let mut found = Vec::new();
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        if let Ok(Some(path)) = manifest_in(&dir)
            && let Ok(m) = Manifest::read(&path)
            && m.package.is_some_and(|p| p.name == name)
        {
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
        [] => Err(format!("the repository has no package named `{name}`")),
        more => Err(format!(
            "the repository has {} packages named `{name}`",
            more.len()
        )),
    }
}

/// `path`, absolute and with links resolved, but without Windows' `\\?\`
/// prefix for an ordinary drive path (it would show in messages, and some
/// programs don't understand it).
pub fn canonical(path: impl AsRef<Path>) -> std::io::Result<PathBuf> {
    let path = std::fs::canonicalize(path)?;
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\")
            && rest.as_bytes().get(1) == Some(&b':')
        {
            return Ok(PathBuf::from(rest));
        }
    }
    Ok(path)
}

/// A workspace's member folders, in order.
fn members(root: &Path, ws: &Workspace) -> Result<Vec<PathBuf>, Error> {
    let manifest = manifest_file(root)?;
    let excluded: Vec<PathBuf> = ws.exclude.iter().map(|e| root.join(e)).collect();
    let mut out = Vec::new();
    for member in &ws.members {
        let found: Vec<PathBuf> = match member.strip_suffix("/*").or(member.strip_suffix("\\*")) {
            Some(parent) => {
                let parent = root.join(parent);
                let mut dirs: Vec<PathBuf> = std::fs::read_dir(&parent)
                    .map_err(|e| Error::at(&manifest, format!("member `{member}`: {e}")))?
                    .filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| matches!(manifest_in(p), Ok(Some(_))))
                    .collect();
                dirs.sort();
                dirs
            }
            None => vec![root.join(member)],
        };
        for dir in found {
            if excluded.contains(&dir) {
                continue;
            }
            let dir = canonical(&dir)
                .map_err(|e| Error::at(&manifest, format!("member `{}`: {e}", dir.display())))?;
            if !out.contains(&dir) {
                out.push(dir);
            }
        }
    }
    Ok(out)
}

/// The files `oxeon new` writes for a package named `name`.
pub fn template(name: &str, lib: bool) -> Vec<(&'static str, String)> {
    let manifest = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[dependencies]\n");
    let code = if lib {
        (
            "src/lib.ox",
            "/// Adds two numbers.\npub fn add(left: u64, right: u64) -> u64 {\n    left + right\n}\n"
                .to_owned(),
        )
    } else {
        (
            "src/main.ox",
            "fn main() {\n    println!(\"Hello, world!\");\n}\n".to_owned(),
        )
    };
    vec![
        (MANIFEST, manifest),
        code,
        (".gitignore", "/target\n".to_owned()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A game's mod is refused the machine's grants; an editor plugin (a
    /// mod with `[editor]`) may ask for `fs`, `net` and `process`, never
    /// `env` or `threads`.
    #[test]
    fn only_editor_plugins_ask_for_the_machine() {
        let parse = |editor: &str, grant: &str| {
            Manifest::parse(&format!(
                "[package]\nname = \"m\"\nkind = \"mod\"\n{editor}\n[sandbox]\n{grant}\n"
            ))
        };
        for grant in [
            "fs = { read = [\"data\"] }",
            "net = { connect = [\"example.com:80\"] }",
            "process = [\"git\"]",
        ] {
            let e = parse("", grant).unwrap_err().to_string();
            assert!(e.contains("a mod can't be granted"), "{e}");
            assert!(parse("[editor]\napi = 0\n", grant).is_ok(), "{grant}");
        }
        for grant in ["env = [\"HOME\"]", "threads = 1"] {
            let e = parse("[editor]\napi = 0\n", grant).unwrap_err().to_string();
            assert!(e.contains("an editor plugin can't be granted"), "{e}");
        }
    }

    /// `net.connect` lists `host:port` or `host:*`, names and addresses.
    /// `fs` grants folders in the package: an absolute path, `..` or the
    /// home folder is refused (the command line can grant those).
    #[test]
    fn fs_grants_stay_in_the_package() {
        let fs = |toml: &str| Manifest::parse(toml).map(|m| m.sandbox.fs);
        assert!(
            fs("[sandbox]\nfs = { read = [\"data\", \"./assets/\"], write = [\"out/logs\"] }\n")
                .is_ok()
        );
        for bad in [
            "/",
            "/home/me",
            "../..",
            "data/../../x",
            "~/.ssh",
            "C:/Users",
            "\\\\server\\share",
            "",
        ] {
            let toml = format!("[sandbox]\nfs = {{ write = [{bad:?}] }}\n");
            let err = fs(&toml).expect_err(bad);
            assert!(err.contains("give a folder in the package"), "{bad}: {err}");
        }
    }

    #[test]
    fn process_grants_name_a_program_or_a_path_in_the_package() {
        for ok in ["git", "./tools/build.sh", "tools/run", "cargo-fmt.exe"] {
            let m = Manifest::parse(&format!("[sandbox]\nprocess = [\"{ok}\"]\n"));
            assert!(m.is_ok(), "{ok}: {m:?}");
        }
        for bad in [
            "",
            " git",
            "/usr/bin/git",
            "../x",
            "a/../../x",
            "~/bin/x",
            "C:\\\\x.exe",
            "a\\u0007",
        ] {
            let m = Manifest::parse(&format!("[sandbox]\nprocess = [\"{bad}\"]\n"));
            assert!(
                m.as_ref().is_err_and(|e| e.contains("in `process`")),
                "{bad}: {m:?}"
            );
        }
    }

    #[test]
    fn net_grants_name_a_host_and_a_port() {
        let net = |toml: &str| Manifest::parse(toml).map(|m| m.sandbox.net);
        assert_eq!(
            net("[sandbox]\nnet = { connect = [\"example.com:443\", \"localhost:*\", \"[::1]:80\"] }\n")
                .unwrap()
                .unwrap()
                .connect,
            ["example.com:443", "localhost:*", "[::1]:80"]
        );
        let error = |toml: &str| net(toml).unwrap_err();
        assert!(
            error("[sandbox]\nnet = { connect = [\"example.com\"] }\n").contains("give it a port")
        );
        assert!(error("[sandbox]\nnet = { connect = [\":80\"] }\n").contains("host is missing"));
        assert!(error("[sandbox]\nnet = { connect = [\"a:99999\"] }\n").contains("0 to 65535"));
        assert_eq!(
            net("[sandbox]\nnet = { listen = [\"127.0.0.1:8080\", \"0.0.0.0:*\"] }\n")
                .unwrap()
                .unwrap()
                .listen,
            ["127.0.0.1:8080", "0.0.0.0:*"]
        );
        assert!(error("[sandbox]\nnet = { listen = [\"0.0.0.0\"] }\n").contains("give it a port"));
        assert!(error("[sandbox]\nnet = { accept = [\"a:1\"] }\n").contains("accept"));
    }

    /// A fresh folder with `files` in it.
    /// `fuel` is a number of instructions or `"unlimited"`; 0 is refused.
    #[test]
    fn fuel_is_a_limit_or_unlimited() {
        let fuel = |toml: &str| Manifest::parse(toml).map(|m| m.sandbox.fuel);
        assert_eq!(
            fuel("[sandbox]\nfuel = 5_000\n").unwrap(),
            Some(Fuel::Limit(5000))
        );
        assert_eq!(
            fuel("[sandbox]\nfuel = \"unlimited\"\n").unwrap(),
            Some(Fuel::Unlimited)
        );
        assert!(fuel("[sandbox]\nfuel = 0\n").is_err());
        assert!(fuel("[sandbox]\nfuel = \"lots\"\n").is_err());
        assert_eq!("unlimited".parse(), Ok(Fuel::Unlimited));
        assert_eq!("1_000".parse(), Ok(Fuel::Limit(1000)));
        assert!("0".parse::<Fuel>().is_err());
    }

    /// `[run]`: a function's name, a rate and a count, checked.
    #[test]
    fn run_tables() {
        let run = |toml: &str| {
            Manifest::parse(&format!("[package]\nname = \"p\"\n[run]\n{toml}"))
                .map(|m| m.run.unwrap())
        };
        let r = run("function = \"frame\"\nfps = 30\nframes = 100\n").unwrap();
        assert_eq!(
            (r.function(), r.fps, r.frames),
            ("frame", Some(30.0), Some(100))
        );
        assert_eq!(run("fps = 0.5\n").unwrap().function(), "main");
        let err = |toml: &str| run(toml).unwrap_err();
        assert!(err("fps = 0\n").contains("from more than 0 to 1000"));
        assert!(err("fps = 5000\n").contains("from more than 0 to 1000"));
        assert!(err("frames = 0\n").contains("at least 1"));
        assert!(err("function = \"a b\"\n").contains("isn't one"));
        assert!(err("speed = 1\n").contains("unknown field `speed`"));
        assert!(
            Manifest::parse("[workspace]\nmembers = []\n[run]\nfps = 1\n")
                .unwrap_err()
                .contains("needs a `[package]`")
        );
    }

    /// `[game]`: the window and the assets, with Bevy's defaults, checked.
    #[test]
    fn game_tables() {
        let game = |toml: &str| {
            Manifest::parse(&format!("[package]\nname = \"dodge\"\n[game]\n{toml}"))
                .map(|m| m.game.unwrap())
        };
        let g = game("title = \"Dodge\"\nwidth = 480\nheight = 640\nassets = \"art/\"\n").unwrap();
        assert_eq!(
            (g.title("dodge"), g.size(), g.assets()),
            ("Dodge", (480, 640), "art/")
        );
        let g = game("").unwrap();
        assert_eq!(
            (g.title("dodge"), g.size(), g.assets()),
            ("dodge", (1280, 720), "assets")
        );
        let err = |toml: &str| game(toml).unwrap_err();
        assert!(err("width = 0\n").contains("from 1 to 16384, not 0"));
        assert!(err("height = 20000\n").contains("from 1 to 16384, not 20000"));
        assert!(err("height = -1\n").contains("invalid value"));
        assert!(err("title = \"a\\nb\"\n").contains("one line of text"));
        for assets in [
            "", "/abs", "../up", "a/../b", "./a", "a\\\\b", "C:/a", "a//b",
        ] {
            assert!(
                err(&format!("assets = \"{assets}\"\n")).contains("a folder in the package"),
                "{assets}"
            );
        }
        assert!(err("fullscreen = true\n").contains("unknown field `fullscreen`"));
        let manifest = |toml: &str| Manifest::parse(toml).unwrap_err();
        assert!(manifest("[game]\n").contains("needs a `[package]`"));
        assert!(
            manifest("[package]\nname = \"m\"\nkind = \"mod\"\n[game]\n")
                .contains("is a game, not a mod")
        );
        assert!(manifest("[package]\nname = \"g\"\n[game]\n[run]\n").contains("remove `[run]`"));
        // Its program is its root module.
        let dir = tree(&[
            ("Oxeon.toml", "[package]\nname = \"g\"\n[game]\n"),
            ("src/lib.ox", "pub fn f() {}\n"),
        ]);
        let e = Project::find(&dir).unwrap_err();
        assert!(
            e.to_string().contains("the game has no `src/main.ox`"),
            "{e}"
        );
        std::fs::write(
            dir.join("src").join("main.ox"),
            "pub fn plugin(app: &mut App) {}\n",
        )
        .unwrap();
        let project = Project::find(&dir).unwrap();
        assert!(project.packages[0].game().is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    fn tree(files: &[(&str, &str)]) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "oxeon-package-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, text) in files {
            let p = dir.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        canonical(&dir).unwrap()
    }

    #[test]
    fn a_package_with_a_program_and_a_library() {
        let dir = tree(&[
            ("Oxeon.toml", "[package]\nname = \"my-game\"\n"),
            ("src/main.ox", "fn main() {}\n"),
            ("src/lib.ox", "pub fn f() {}\n"),
        ]);
        let p = Project::find(&dir.join("src")).unwrap();
        assert_eq!(p.root, dir);
        assert_eq!(p.own().len(), 1);
        let crates = p.crates(0, Target::Bin).unwrap();
        assert_eq!(crates.len(), 2);
        assert_eq!(crates[0].name, "my_game");
        assert_eq!(crates[0].root, dir.join("src/main.ox"));
        assert_eq!(crates[0].deps, [("my_game".to_owned(), 1)]);
        assert_eq!(crates[1].root, dir.join("src/lib.ox"));
        // Its own library's types are its own, not shared with mods.
        assert_eq!(crates[1].shared, None);
    }

    /// A dependency's types are shared under its crate name and the part of
    /// its version Cargo keeps compatible.
    #[test]
    fn shared_names_keep_the_compatible_version() {
        let shared = |version: Option<&str>| {
            let version = version.map_or(String::new(), |v| format!("version = \"{v}\"\n"));
            let dir = tree(&[
                (
                    "Oxeon.toml",
                    &format!("[package]\nname = \"my-lib\"\n{version}"),
                ),
                ("src/lib.ox", "pub fn f() {}\n"),
            ]);
            let p = Project::find(&dir).unwrap();
            let name = p.packages[0].shared_name(Some(&p.root));
            // (Where it's from comes after the `#`.)
            name.split('#').next().unwrap().to_owned()
        };
        assert_eq!(shared(Some("0.1.4")), "my_lib@0.1");
        assert_eq!(shared(Some("1.2.0")), "my_lib@1");
        assert_eq!(shared(Some("0.0.3")), "my_lib@0.0.3");
        assert_eq!(shared(Some("1.0.0-beta.1")), "my_lib@1.0.0-beta.1");
        assert_eq!(shared(Some("2.0.1+build.5")), "my_lib@2");
        assert_eq!(shared(None), "my_lib@0.0.0");
    }

    /// Two packages of one name and version from two places are two
    /// crates, as in Cargo: their types aren't shared. One folder reached
    /// by two paths is one, and so is one git commit.
    #[test]
    fn shared_names_keep_sources_apart() {
        let lib = "[package]\nname = \"common\"\nversion = \"0.1.2\"\n";
        let dep = |path: &str| {
            format!(
                "[package]\nname = \"m\"\nkind = \"mod\"\n[dependencies]\ncommon = {{ path = \"{path}\" }}\n"
            )
        };
        let (a, b, c) = (
            dep("../common"),
            dep("../x/../common/"),
            dep("../other/common"),
        );
        let dir = tree(&[
            ("common/Oxeon.toml", lib),
            ("common/src/lib.ox", "pub struct S;\n"),
            ("other/common/Oxeon.toml", lib),
            ("other/common/src/lib.ox", "pub struct S;\n"),
            ("x/.keep", ""),
            ("a/Oxeon.toml", &a),
            ("a/src/lib.ox", ""),
            ("b/Oxeon.toml", &b),
            ("b/src/lib.ox", ""),
            ("c/Oxeon.toml", &c),
            ("c/src/lib.ox", ""),
        ]);
        let shared = |m: &str| {
            let p = Project::find(&dir.join(m)).unwrap();
            let crates = p.crates(0, Target::Lib).unwrap();
            crates[1].shared.clone().unwrap()
        };
        let (a, b, c) = (shared("a"), shared("b"), shared("c"));
        assert!(a.starts_with("common@0.1#"), "{a}");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(c.starts_with("common@0.1#"), "{c}");
        // From git, by the repository and commit.
        let mut p = Project::find(&dir.join("common")).unwrap().packages[0].clone();
        let path = p.shared_name(Some(&dir));
        p.git = Some(GitOrigin {
            url: "https://example.com/common".to_owned(),
            commit: "a".repeat(40),
        });
        let git = p.shared_name(Some(&dir));
        p.dir = dir.join("other/common");
        assert_eq!(p.shared_name(Some(&dir)), git);
        assert_ne!(git, path);
        p.git.as_mut().unwrap().commit = "b".repeat(40);
        assert_ne!(p.shared_name(Some(&dir)), git);
    }

    /// With `shared_paths_absolute` (the editor's plugins), a path
    /// dependency is hashed by its absolute folder even inside the root.
    #[test]
    fn shared_names_by_absolute_folder_when_asked() {
        let checkout = || {
            let dir = tree(&[
                (
                    "p/Oxeon.toml",
                    "[package]\nname = \"p\"\nkind = \"mod\"\n[dependencies]\ncommon = { path = \"common\" }\n",
                ),
                ("p/src/lib.ox", ""),
                (
                    "p/common/Oxeon.toml",
                    "[package]\nname = \"common\"\nversion = \"0.1.0\"\n",
                ),
                ("p/common/src/lib.ox", ""),
            ]);
            let mut p = Project::find(&dir.join("p")).unwrap();
            let relative = p.crates(0, Target::Lib).unwrap()[1].shared.clone();
            p.shared_paths_absolute = true;
            let absolute = p.crates(0, Target::Lib).unwrap()[1].shared.clone();
            (relative, absolute)
        };
        let ((r1, a1), (r2, a2)) = (checkout(), checkout());
        assert_eq!(r1, r2);
        assert_ne!(a1, a2);
        assert_ne!(a1, r1);
    }

    /// A path dependency inside the project's folder (the workspace's, or
    /// the package's) is hashed by its path from there, so every checkout
    /// of the project shares one name; one outside it by its absolute
    /// folder, which another checkout doesn't have.
    #[test]
    fn shared_names_are_the_same_in_every_checkout() {
        let files = |outside: &str| {
            vec![
                (
                    "game/Oxeon.toml".to_owned(),
                    "[workspace]\nmembers = [\"a\", \"b\"]\n".to_owned(),
                ),
                (
                    "game/common/Oxeon.toml".to_owned(),
                    "[package]\nname = \"common\"\nversion = \"0.1.0\"\n".to_owned(),
                ),
                ("game/common/src/lib.ox".to_owned(), String::new()),
                (
                    "game/far/Oxeon.toml".to_owned(),
                    "[package]\nname = \"far\"\n".to_owned(),
                ),
                ("game/far/src/lib.ox".to_owned(), String::new()),
                (
                    "game/a/Oxeon.toml".to_owned(),
                    format!(
                        "[package]\nname = \"a\"\nkind = \"mod\"\n[dependencies]\ncommon = {{ path = \"../common\" }}\nfar = {{ path = \"{outside}\" }}\n"
                    ),
                ),
                ("game/a/src/lib.ox".to_owned(), String::new()),
                (
                    "game/b/Oxeon.toml".to_owned(),
                    "[package]\nname = \"b\"\nkind = \"mod\"\n[dependencies]\ncommon = { path = \"../x/../common\" }\n".to_owned(),
                ),
                ("game/b/src/lib.ox".to_owned(), String::new()),
                ("game/x/.keep".to_owned(), String::new()),
                (
                    "elsewhere/far/Oxeon.toml".to_owned(),
                    "[package]\nname = \"far\"\n".to_owned(),
                ),
                ("elsewhere/far/src/lib.ox".to_owned(), String::new()),
            ]
        };
        // `far` from inside the workspace, then from outside it.
        let names = |outside: &str| {
            let files = files(outside);
            let files: Vec<(&str, &str)> = files
                .iter()
                .map(|(p, t)| (p.as_str(), t.as_str()))
                .collect();
            let dir = tree(&files);
            let p = Project::find(&dir.join("game")).unwrap();
            let shared = |member: usize| -> Vec<String> {
                let crates = p.crates(member, Target::Lib).unwrap();
                crates.iter().filter_map(|c| c.shared.clone()).collect()
            };
            (shared(0), shared(1))
        };
        let (a1, b1) = names("../far");
        let (a2, _) = names("../far");
        // One checkout and another agree, by path from the workspace.
        assert_eq!(a1, a2);
        assert!(a1[0].starts_with("common@0.1#"), "{a1:?}");
        // One folder by two paths is one.
        assert_eq!(b1, a1[..1]);
        // Outside the workspace: by absolute folder, so two checkouts differ.
        let (a3, _) = names("../../elsewhere/far");
        let (a4, _) = names("../../elsewhere/far");
        assert_eq!(a3[0], a1[0]);
        assert_ne!(a3[1], a4[1]);
        assert_ne!(a3[1], a1[1]);
    }

    #[test]
    fn a_workspace_with_path_dependencies() {
        let dir = tree(&[
            ("Oxeon.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
            (
                "crates/app/Oxeon.toml",
                "[package]\nname = \"app\"\n\n[dependencies]\nmath = { path = \"../math\" }\nshapes = { path = \"../../shapes\" }\n",
            ),
            ("crates/app/src/main.ox", "fn main() {}\n"),
            ("crates/math/Oxeon.toml", "[package]\nname = \"math\"\n"),
            ("crates/math/src/lib.ox", "pub fn f() {}\n"),
            (
                "shapes/Oxeon.toml",
                "[package]\nname = \"shapes\"\n[dependencies]\nmath = { path = \"../crates/math\" }\n",
            ),
            ("shapes/src/lib.ox", "pub fn g() {}\n"),
        ]);
        // Found from inside a member: the workspace.
        let p = Project::find(&dir.join("crates/app/src")).unwrap();
        assert_eq!(p.root, dir);
        let own: Vec<&str> = p.own().iter().map(|p| p.name.as_str()).collect();
        assert_eq!(own, ["app", "math"]);
        assert_eq!(p.packages[2].name, "shapes");
        let crates = p.crates(p.package("app").unwrap(), Target::Bin).unwrap();
        let names: Vec<&str> = crates.iter().map(|c| c.name.as_str()).collect();
        // math once, used by app and shapes.
        assert_eq!(names, ["app", "math", "shapes"]);
        assert_eq!(
            crates[0].deps,
            [("math".to_owned(), 1), ("shapes".to_owned(), 2)]
        );
        assert_eq!(crates[2].deps, [("math".to_owned(), 1)]);
        // Dependencies' types are shared between mods; the root's aren't.
        let shared: Vec<Option<&str>> = crates
            .iter()
            .map(|c| c.shared.as_deref()?.split('#').next())
            .collect();
        assert_eq!(shared, [None, Some("math@0.0.0"), Some("shapes@0.0.0")]);
        assert_eq!(p.target_dir(), dir.join("target"));
    }

    #[test]
    fn cycles_are_errors() {
        let dir = tree(&[
            (
                "a/Oxeon.toml",
                "[package]\nname = \"a\"\n[dependencies]\nb = { path = \"../b\" }\n",
            ),
            ("a/src/main.ox", "fn main() {}\n"),
            (
                "b/Oxeon.toml",
                "[package]\nname = \"b\"\n[dependencies]\nc = { path = \"../c\" }\n",
            ),
            ("b/src/lib.ox", ""),
            (
                "c/Oxeon.toml",
                "[package]\nname = \"c\"\n[dependencies]\nb = { path = \"../b\" }\n",
            ),
            ("c/src/lib.ox", ""),
        ]);
        let p = Project::find(&dir.join("a")).unwrap();
        let e = p.crates(0, Target::Bin).unwrap_err();
        assert_eq!(e.message, "cyclic dependency: a -> b -> c -> b");
    }

    /// A dependency's `path`, or its `git` with at most one of `branch`,
    /// `tag` and `rev`.
    #[test]
    fn dependency_sources() {
        let source = |toml: &str| {
            let m = Manifest::parse(&format!("[dependencies]\nd = {toml}\n")).unwrap();
            m.dependencies["d"].source("d")
        };
        let git = |reference| {
            Ok(DependencySource::Git(GitSource {
                url: "https://x/d".to_owned(),
                reference,
            }))
        };
        assert_eq!(
            source("{ path = \"../d\" }"),
            Ok(DependencySource::Path("../d".to_owned()))
        );
        assert_eq!(
            source("{ git = \"https://x/d\" }"),
            git(GitRef::DefaultBranch)
        );
        assert_eq!(
            source("{ git = \"https://x/d\", branch = \"dev\" }"),
            git(GitRef::Branch("dev".to_owned()))
        );
        assert_eq!(
            source("{ git = \"https://x/d\", tag = \"v1\" }"),
            git(GitRef::Tag("v1".to_owned()))
        );
        assert_eq!(
            source("{ git = \"https://x/d\", rev = \"4f1c\" }"),
            git(GitRef::Rev("4f1c".to_owned()))
        );
        let err = |toml: &str| source(toml).unwrap_err();
        assert_eq!(
            err("{ git = \"https://x/d\", path = \"d\" }"),
            "give its `path` or its `git`, not both"
        );
        assert_eq!(
            err("{ git = \"https://x/d\", branch = \"a\", tag = \"b\" }"),
            "give one of `branch`, `tag` and `rev`"
        );
        assert_eq!(
            err("{ path = \"d\", rev = \"a\" }"),
            "`rev` is for a `git` dependency"
        );
        assert_eq!(
            err("{ git = \"--upload-pack=x\" }"),
            "`--upload-pack=x` isn't a repository's URL"
        );
        assert!(err("\"1.0\"").contains("from a registry"));
        assert!(err("{ version = \"1.0\" }").contains("from a registry"));
        assert!(err("{}").starts_with("give its `path`"));
    }

    /// A package is found in a repository by its name, as Cargo finds one,
    /// outside `.git` and `target`.
    #[test]
    fn packages_in_a_repository() {
        let dir = tree(&[
            ("Oxeon.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
            ("crates/a/Oxeon.toml", "[package]\nname = \"a\"\n"),
            ("crates/b/Oxeon.toml", "[package]\nname = \"b\"\n"),
            ("target/x/Oxeon.toml", "[package]\nname = \"b\"\n"),
            (".git/y/Oxeon.toml", "[package]\nname = \"b\"\n"),
            ("one/Oxeon.toml", "[package]\nname = \"twice\"\n"),
            ("two/Oxeon.toml", "[package]\nname = \"twice\"\n"),
        ]);
        assert_eq!(package_in(&dir, "b"), Ok(dir.join("crates/b")));
        assert_eq!(
            package_in(&dir, "c"),
            Err("the repository has no package named `c`".to_owned())
        );
        assert_eq!(
            package_in(&dir, "twice"),
            Err("the repository has 2 packages named `twice`".to_owned())
        );
    }

    #[test]
    fn problems_name_their_file() {
        let dir = tree(&[
            (
                "Oxeon.toml",
                "[package]\nname = \"x\"\n[dependencies]\ny = \"1.0\"\n",
            ),
            ("src/main.ox", ""),
        ]);
        let e = Project::find(&dir).unwrap_err();
        assert_eq!(e.path.as_deref(), Some(dir.join("Oxeon.toml").as_path()));
        assert!(
            e.message
                .contains("dependency `y`: dependencies from a registry aren't supported yet"),
            "{e}"
        );

        let dir = tree(&[("Oxeon.toml", "[package]\nname = \"x\"\nbogus = 1\n")]);
        let e = Project::find(&dir).unwrap_err();
        assert!(e.message.contains("unknown field `bogus`"), "{e}");

        let dir = tree(&[("Oxeon.toml", "[sandbox]\nfuel = 5\n"), ("a.ox", "")]);
        let e = Project::find(&dir).unwrap_err();
        assert!(e.message.contains("no `[package]` or `[workspace]`"), "{e}");

        let dir = tree(&[("Oxeon.toml", "[package]\nname = \"x\"\n")]);
        let e = Project::find(&dir).unwrap_err();
        assert!(e.message.contains("no `src/main.ox`"), "{e}");
    }

    #[test]
    fn names() {
        assert!(check_name("my-game_2").is_ok());
        assert!(check_name("2d").is_err());
        assert!(check_name("my game").is_err());
        assert!(check_name("std").is_err());
        assert!(check_name("self").is_err());
    }

    /// A package whose settings are still in `oxeon.toml` (the name before
    /// 0.0.11) loads, and `old_manifests` lists the file to rename.
    #[test]
    fn the_old_settings_file_name_still_works() {
        let dir = tree(&[
            ("oxeon.toml", "[workspace]\nmembers = [\"app\"]\n"),
            ("app/Oxeon.toml", "[package]\nname = \"app\"\n"),
            ("app/src/main.ox", "fn main() {}\n"),
        ]);
        let project = Project::find(&dir.join("app")).unwrap();
        assert_eq!(project.packages[0].name, "app");
        assert_eq!(project.old_manifests(), [dir.join("oxeon.toml")]);
        assert_eq!(
            project.packages[0].manifest_path(),
            dir.join("app/Oxeon.toml")
        );
    }

    /// Both names in one folder are an error. (Only where the file system
    /// tells them apart.)
    #[cfg(target_os = "linux")]
    #[test]
    fn both_settings_file_names_are_an_error() {
        let dir = tree(&[
            ("Oxeon.toml", "[package]\nname = \"a\"\n"),
            ("oxeon.toml", "[package]\nname = \"a\"\n"),
            ("src/main.ox", "fn main() {}\n"),
        ]);
        let e = Project::find(&dir).unwrap_err();
        assert!(
            e.to_string().contains("there's a `Oxeon.toml` here too"),
            "{e}"
        );
    }

    /// `editor = [..]` grants an editor plugin, a mod: its names are
    /// checked, and a program or a game can't have it.
    #[test]
    fn editor_grants_are_a_plugins() {
        let plugin = "[package]\nname = \"inspector\"\nkind = \"mod\"\n[sandbox]\n";
        let m = Manifest::parse(&format!("{plugin}editor = [\"read\", \"edit\"]\n")).unwrap();
        assert_eq!(
            m.sandbox.editor,
            Some(vec![EditorGrant::Read, EditorGrant::Edit])
        );
        let m = Manifest::parse(plugin).unwrap();
        assert_eq!(m.sandbox.editor, None);
        let e = Manifest::parse(&format!("{plugin}editor = [\"write\"]\n")).unwrap_err();
        assert!(e.contains("unknown variant `write`"), "{e}");
        assert!(e.contains("`read`, `edit`, `sessions`, `scene`"), "{e}");
        for program in [
            "[package]\nname = \"tool\"\n[sandbox]\neditor = [\"read\"]\n",
            "[sandbox]\neditor = []\n",
            "[package]\nname = \"g\"\n[game]\n[sandbox]\neditor = [\"full\"]\n",
        ] {
            let e = Manifest::parse(program).unwrap_err();
            assert!(e.contains("add `kind = \"mod\"`"), "{program}: {e}");
        }
        assert_eq!(
            EditorGrant::Edit.gives(),
            [EditorGrant::Edit, EditorGrant::Read]
        );
        assert_eq!(EditorGrant::Full.gives(), EditorGrant::ALL);
    }

    /// `[editor] api = N`: the API level an editor plugin, a mod, targets.
    #[test]
    fn editor_table_is_a_plugins() {
        let plugin = "[package]\nname = \"inspector\"\nkind = \"mod\"\n";
        let m = Manifest::parse(&format!("{plugin}[editor]\napi = 0\n")).unwrap();
        assert_eq!(m.editor, Some(EditorPlugin { api: 0 }));
        assert_eq!(Manifest::parse(plugin).unwrap().editor, None);
        let e = Manifest::parse(&format!("{plugin}[editor]\nlevel = 0\n")).unwrap_err();
        assert!(e.contains("unknown field `level`"), "{e}");
        let e = Manifest::parse(&format!("{plugin}[editor]\napi = -1\n")).unwrap_err();
        assert!(e.contains("api"), "{e}");
        for program in [
            "[package]\nname = \"tool\"\n[editor]\napi = 0\n",
            "[editor]\napi = 0\n",
        ] {
            let e = Manifest::parse(program).unwrap_err();
            assert!(e.contains("add `kind = \"mod\"`"), "{program}: {e}");
        }
    }

    /// `oxeon new` writes `Oxeon.toml`.
    #[test]
    fn new_packages_get_oxeon_toml() {
        assert_eq!(template("x", false)[0].0, "Oxeon.toml");
    }
}
