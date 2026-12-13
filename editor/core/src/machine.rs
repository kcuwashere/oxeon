//! The machine's grants of a plugin (`docs/EDITOR.md`, "Grants"): `fs`,
//! `net` and `process` in its `[sandbox]`, written as a program's. The user
//! approves each kind whole when installing it, seeing every folder,
//! address and program it lists (`core.inspect`); `Plugins.lock` keeps
//! what it asked for and what was approved, and a plugin asking for more
//! later is refused (`grants_grew`). The rest of the machine (`env`,
//! `threads`, host extensions, native code) stays refused to plugins.
//!
//! What a granted plugin reaches is confined ([`resolve`]): its folders are
//! in its own folder (as a package's are), never the editor's configuration
//! folder (`Plugins.lock`, git plugins' checkouts), none inside another it
//! may write (which it could swap for a link before the runtime opens it),
//! and a folder it may write never holds or is inside another installed
//! plugin's folder; its
//! programs are names found on the `PATH`, never a file of its own.

use std::path::{Path, PathBuf};

use oxeon_package::Sandbox;
use serde::{Deserialize, Serialize};

use crate::ApiError;
use crate::install::{MAX_PLUGIN_DEPTH, MAX_PLUGIN_ENTRIES};

/// A kind of the machine's grants, as the user approves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MachineGrant {
    /// The folders listed in `fs` (`read`, `write`), in the plugin's folder.
    Fs,
    /// The addresses listed in `net` (`connect`, `listen`).
    Net,
    /// The programs listed in `process`, found on the `PATH`.
    Process,
}

impl MachineGrant {
    pub const ALL: [MachineGrant; 3] = [MachineGrant::Fs, MachineGrant::Net, MachineGrant::Process];

    /// Its name in `[sandbox]`, and as an approval (`:install .. fs`).
    pub fn name(self) -> &'static str {
        match self {
            MachineGrant::Fs => "fs",
            MachineGrant::Net => "net",
            MachineGrant::Process => "process",
        }
    }

    /// The grant named `name`.
    pub fn named(name: &str) -> Option<MachineGrant> {
        MachineGrant::ALL.into_iter().find(|g| g.name() == name)
    }

    /// What it allows, as `core.inspect` says it.
    pub fn summary(self) -> &'static str {
        match self {
            MachineGrant::Fs => {
                "read the folders listed in `fs`, and write those in its `write`: folders in the plugin's own folder"
            }
            MachineGrant::Net => {
                "connect to the addresses listed in `net`'s `connect`, and listen on those in its `listen`"
            }
            MachineGrant::Process => {
                "run the programs listed in `process`, found on the PATH: a program run can run any code as you, so this is as much as installing a program"
            }
        }
    }
}

impl std::fmt::Display for MachineGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// What a plugin's `[sandbox]` lists of the machine, as written (folders
/// relative to its `Oxeon.toml`), each list sorted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fs_read: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fs_write: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connect: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub listen: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub process: Vec<String>,
}

impl Machine {
    pub fn is_empty(&self) -> bool {
        self.kinds().is_empty()
    }

    /// The kinds it lists something of.
    pub fn kinds(&self) -> Vec<MachineGrant> {
        let mut kinds = Vec::new();
        if !self.fs_read.is_empty() || !self.fs_write.is_empty() {
            kinds.push(MachineGrant::Fs);
        }
        if !self.connect.is_empty() || !self.listen.is_empty() {
            kinds.push(MachineGrant::Net);
        }
        if !self.process.is_empty() {
            kinds.push(MachineGrant::Process);
        }
        kinds
    }

    /// The machine's grants `sandbox` asks for, checked as a program's are,
    /// and refused where a plugin can't have them. `at` names the
    /// `Oxeon.toml` in messages.
    pub(crate) fn declared(sandbox: &Sandbox, at: &Path) -> Result<Machine, ApiError> {
        let bad =
            |message: String| ApiError::new("bad_plugin", format!("{}: {message}", at.display()));
        if sandbox.env.as_ref().is_some_and(|e| !e.is_empty()) {
            return Err(bad(
                "a plugin can't be granted `env`: it reaches the machine only through `fs`, `net` and `process`".to_owned(),
            ));
        }
        if sandbox.threads.is_some_and(|t| t > 0) {
            return Err(bad(
                "a plugin can't be granted `threads`: the editor runs its systems".to_owned(),
            ));
        }
        let mut machine = Machine::default();
        if let Some(fs) = &sandbox.fs {
            fs.check().map_err(bad)?;
            machine.fs_read = sorted(&fs.read);
            machine.fs_write = sorted(&fs.write);
        }
        if let Some(net) = &sandbox.net {
            net.check().map_err(bad)?;
            machine.connect = sorted(&net.connect);
            machine.listen = sorted(&net.listen);
        }
        for program in sandbox.process.iter().flatten() {
            oxeon_package::check_program(program).map_err(bad)?;
            if is_path(program) {
                return Err(bad(format!(
                    "`{program}` in `process`: a plugin runs programs found on the PATH, by name (`git`), never a file of its own"
                )));
            }
        }
        machine.process = sorted(sandbox.process.as_deref().unwrap_or_default());
        Ok(machine)
    }

    /// Only the kinds `approved` lists.
    pub(crate) fn only(&self, approved: &[MachineGrant]) -> Machine {
        let has = |g| approved.contains(&g);
        let keep = |list: &Vec<String>, g| if has(g) { list.clone() } else { Vec::new() };
        Machine {
            fs_read: keep(&self.fs_read, MachineGrant::Fs),
            fs_write: keep(&self.fs_write, MachineGrant::Fs),
            connect: keep(&self.connect, MachineGrant::Net),
            listen: keep(&self.listen, MachineGrant::Net),
            process: keep(&self.process, MachineGrant::Process),
        }
    }

    /// What it lists that `other` doesn't give, each as a message names it
    /// (`` `fs` write `out` ``). A folder to read is given by either of
    /// `other`'s lists.
    pub(crate) fn beyond(&self, other: &Machine) -> Vec<String> {
        let mut out = Vec::new();
        for d in &self.fs_read {
            if !other.fs_read.contains(d) && !other.fs_write.contains(d) {
                out.push(format!("`fs` read `{d}`"));
            }
        }
        let lists = [
            (&self.fs_write, &other.fs_write, "`fs` write"),
            (&self.connect, &other.connect, "`net` connect"),
            (&self.listen, &other.listen, "`net` listen"),
            (&self.process, &other.process, "`process`"),
        ];
        for (mine, theirs, what) in lists {
            for item in mine {
                if !theirs.contains(item) {
                    out.push(format!("{what} `{item}`"));
                }
            }
        }
        out
    }

    /// What it lists that `other` gives too.
    pub(crate) fn within(&self, other: &Machine) -> Machine {
        let both = |mine: &Vec<String>, theirs: &Vec<String>| {
            mine.iter()
                .filter(|i| theirs.contains(i))
                .cloned()
                .collect()
        };
        Machine {
            fs_read: self
                .fs_read
                .iter()
                .filter(|d| other.fs_read.contains(d) || other.fs_write.contains(d))
                .cloned()
                .collect(),
            fs_write: both(&self.fs_write, &other.fs_write),
            connect: both(&self.connect, &other.connect),
            listen: both(&self.listen, &other.listen),
            process: both(&self.process, &other.process),
        }
    }
}

/// What a loaded plugin reaches of the machine ([`resolve`]): what the app
/// gives its instance, as a program's grants.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Access {
    /// Its folders: where each is (canonical, in the plugin's folder), and
    /// the name the plugin opens it by (`data`).
    pub dirs: Vec<AccessDir>,
    pub connect: Vec<String>,
    pub listen: Vec<String>,
    /// Programs it may run, by name, found on the `PATH` when it loads.
    pub process: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessDir {
    pub host: PathBuf,
    pub guest: String,
    pub write: bool,
}

impl Access {
    pub fn is_empty(&self) -> bool {
        self.dirs.is_empty()
            && self.connect.is_empty()
            && self.listen.is_empty()
            && self.process.is_empty()
    }
}

/// A folder another installed plugin is in, and the folders it may write
/// (canonical): what a plugin's own grants must keep clear of.
pub(crate) struct Other {
    pub name: String,
    pub dir: Option<PathBuf>,
    pub writes: Vec<PathBuf>,
}

/// `granted` for the plugin `name` in `dir`, confined: each folder in
/// `dir` (links leaving it refused), none overlapping the editor's
/// configuration folder `config`, a folder to write none overlapping
/// another plugin's folder, and `dir` itself overlapping no folder another
/// plugin may write.
pub(crate) fn resolve(
    name: &str,
    dir: &Path,
    config: &Path,
    granted: &Machine,
    others: &[Other],
) -> Result<Access, ApiError> {
    let refused =
        |message: String| ApiError::new("grant_refused", format!("plugin `{name}`: {message}"));
    let root =
        canonical(dir).ok_or_else(|| refused(format!("`{}` can't be found", dir.display())))?;
    let config = canonical(config).unwrap_or_else(|| config.to_path_buf());
    for other in others {
        for w in &other.writes {
            if overlaps(&root, w) {
                return Err(refused(format!(
                    "its folder `{}` overlaps `{}`, which plugin `{}` may write: it could change this plugin's code",
                    root.display(),
                    w.display(),
                    other.name
                )));
            }
        }
    }
    let mut dirs: Vec<AccessDir> = Vec::new();
    // What the plugin's build reads, links followed: a folder it may write
    // holds none of it.
    let built_from: Vec<PathBuf> = if granted.fs_write.is_empty() {
        Vec::new()
    } else {
        crate::install::sources(&root)?
            .into_iter()
            .filter_map(|(_, path)| canonical(&path))
            .collect()
    };
    for (list, write) in [(&granted.fs_read, false), (&granted.fs_write, true)] {
        for d in list {
            let host = canonical(&root.join(d)).ok_or_else(|| {
                refused(format!(
                    "`{d}` in `fs` isn't a folder in `{}`",
                    root.display()
                ))
            })?;
            if !host.is_dir() {
                return Err(refused(format!("`{d}` in `fs` isn't a folder")));
            }
            if !host.starts_with(&root) {
                return Err(refused(format!(
                    "`{d}` in `fs` leads to `{}`, outside the plugin's folder",
                    host.display()
                )));
            }
            if overlaps(&host, &config) {
                return Err(refused(format!(
                    "`{d}` in `fs` overlaps the editor's configuration folder `{}`, which plugins never reach (a git plugin is kept there: it has no `fs`)",
                    config.display()
                )));
            }
            if write {
                for other in others {
                    if let Some(theirs) = &other.dir
                        && overlaps(&host, theirs)
                    {
                        return Err(refused(format!(
                            "`{d}` in `fs`'s `write` overlaps plugin `{}`'s folder `{}`: it could change that plugin's code",
                            other.name,
                            theirs.display()
                        )));
                    }
                }
                refuse_code_folder(&root, &host, d, &built_from).map_err(refused)?;
            }
            let guest = d.trim_start_matches("./").trim_end_matches('/').to_owned();
            match dirs.iter_mut().find(|x| x.guest == guest) {
                Some(x) => x.write |= write,
                None => dirs.push(AccessDir { host, guest, write }),
            }
        }
    }
    // A folder inside one it may write could be renamed away by the plugin,
    // and a link put in its place, between this check and the runtime
    // opening it by its path: none is.
    for d in &dirs {
        if let Some(w) = dirs
            .iter()
            .find(|w| w.write && w.host != d.host && d.host.starts_with(&w.host))
        {
            return Err(refused(format!(
                "`{}` in `fs` is inside `{}`, which it may write: the plugin could put another folder in its place, so list only the outer one",
                d.guest, w.guest
            )));
        }
    }
    let reserved = reserved_ports();
    for l in &granted.listen {
        if let Some(port) = l.rsplit_once(':').and_then(|(_, p)| p.parse::<u16>().ok())
            && reserved.contains(&port)
        {
            return Err(refused(format!(
                "`{l}` in `net`'s `listen`: port {port} is the editor's (BRP and the companion), which a plugin never listens on"
            )));
        }
    }
    Ok(Access {
        dirs,
        connect: granted.connect.clone(),
        listen: granted.listen.clone(),
        process: granted.process.clone(),
    })
}

/// What a folder to write must not be: the plugin's own folder, one in
/// its `src` or in a `.git` (its hooks are code git runs), or one holding,
/// at any depth, a package or its code (`Oxeon.toml`, `Oxeon.lock`, `src`),
/// a git repository (`.git`), or a file the plugin's build reads
/// (`built_from`, canonical, so a link to one from its sources counts):
/// writing there, the plugin could change code the editor builds or git
/// runs as the user. `host` and `root` are canonical, so links are
/// followed to the folder; inside it, links aren't (the runtime's preopen
/// doesn't follow one out of it). The walk reads at most
/// [`MAX_PLUGIN_ENTRIES`] entries, [`MAX_PLUGIN_DEPTH`] folders deep: a
/// folder past either is refused, as it can't be checked.
fn refuse_code_folder(
    root: &Path,
    host: &Path,
    named: &str,
    built_from: &[PathBuf],
) -> Result<(), String> {
    if host == root {
        return Err(format!(
            "`{named}` in `fs`'s `write` is the plugin's own folder: it could change its own code and manifest, so name a folder in it"
        ));
    }
    if let Ok(inside) = host.strip_prefix(root) {
        if inside.components().any(|c| c.as_os_str() == ".git") {
            return Err(format!(
                "`{named}` in `fs`'s `write` is in a `.git` folder: its hooks are code git runs"
            ));
        }
        if inside.components().any(|c| c.as_os_str() == "src") {
            return Err(format!(
                "`{named}` in `fs`'s `write` is in the plugin's `src`: it could change its own code"
            ));
        }
    }
    if let Some(file) = built_from.iter().find(|f| f.starts_with(host)) {
        let rel = file.strip_prefix(host).unwrap_or(file);
        return Err(format!(
            "`{named}` in `fs`'s `write` holds `{}`, which the plugin's build reads: it could change its own code",
            slashed(rel)
        ));
    }
    let mut folders = vec![(host.to_path_buf(), 0)];
    let mut seen = 0;
    let unreadable = |e: std::io::Error| format!("`{named}` in `fs`'s `write` can't be read: {e}");
    while let Some((folder, depth)) = folders.pop() {
        for entry in std::fs::read_dir(&folder).map_err(unreadable)? {
            let entry = entry.map_err(unreadable)?;
            seen += 1;
            if seen > MAX_PLUGIN_ENTRIES {
                return Err(format!(
                    "`{named}` in `fs`'s `write` holds more than {MAX_PLUGIN_ENTRIES} files and folders, too many to check for code: name a smaller folder"
                ));
            }
            let path = entry.path();
            let name = entry.file_name();
            if CODE_ENTRIES.iter().any(|c| name == *c) {
                let rel = path.strip_prefix(host).unwrap_or(&path);
                return Err(format!(
                    "`{named}` in `fs`'s `write` holds `{}`: a folder with a package's code or a git repository is never writable to a plugin",
                    slashed(rel)
                ));
            }
            // (Not following links: see above.)
            if entry.file_type().map_err(unreadable)?.is_dir() {
                if depth + 1 >= MAX_PLUGIN_DEPTH {
                    return Err(format!(
                        "`{named}` in `fs`'s `write` has folders more than {MAX_PLUGIN_DEPTH} deep, too deep to check for code: name a shallower folder"
                    ));
                }
                folders.push((path, depth + 1));
            }
        }
    }
    Ok(())
}

/// What a folder a plugin writes never holds, at any depth
/// ([`refuse_code_folder`]).
const CODE_ENTRIES: [&str; 4] = ["Oxeon.toml", "Oxeon.lock", "src", ".git"];

/// The ports a plugin never listens on: the editor's, which the
/// companion serves BRP on (`OXEON_EDITOR_PORT`, and its default, BRP's).
pub fn reserved_ports() -> Vec<u16> {
    let mut ports = vec![oxeon_editor_protocol::DEFAULT_PORT];
    if let Some(port) = std::env::var(oxeon_editor_protocol::PORT_ENV)
        .ok()
        .and_then(|p| p.trim().parse::<u16>().ok())
        .filter(|p| *p != 0 && !ports.contains(p))
    {
        ports.push(port);
    }
    ports
}

/// What `core.inspect` warns of in what `machine` lists: listening on
/// every address (`0.0.0.0`, `::`), which other machines on its networks
/// can reach, or on this machine's own, which any program on it (and a
/// web page in its browser) can.
pub fn warnings(machine: &Machine) -> Vec<String> {
    machine
        .listen
        .iter()
        .filter_map(|l| {
            let (host, _) = l.rsplit_once(':')?;
            if is_every_address(host) {
                Some(format!(
                    "`listen` `{l}`: every address of this machine, so other machines on its networks can connect to what the plugin serves there, as well as every program on this machine and web pages in its browser"
                ))
            } else if is_loopback(host) {
                Some(format!(
                    "`listen` `{l}`: every program on this machine, and web pages in its browser, can connect to what the plugin serves there"
                ))
            } else {
                None
            }
        })
        .collect()
}

/// Whether `host` is every address (`0.0.0.0`, `::`).
fn is_every_address(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_unspecified())
}

/// Whether `host` names this machine alone: `localhost`, a name under it
/// (`app.localhost`), or a loopback address (as the runtime's
/// `is_loopback_host`, less every address).
fn is_loopback(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host.to_ascii_lowercase().ends_with(".localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// The folders a plugin in `dir` was approved to write, canonical (those
/// that can't be found left out: they reach nothing).
pub(crate) fn writes(dir: &Path, approved: &Machine) -> Vec<PathBuf> {
    approved
        .fs_write
        .iter()
        .filter_map(|d| canonical(&dir.join(d)))
        .collect()
}

pub(crate) fn canonical(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

/// Whether one of `a` and `b` is the other or inside it.
fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// Whether a `process` grant is a path, not a name.
fn is_path(program: &str) -> bool {
    program.contains(['/', '\\'])
}

fn sorted(list: &[String]) -> Vec<String> {
    let mut list = list.to_vec();
    list.sort();
    list.dedup();
    list
}

/// A path inside a plugin's folder as its manifest names one: `/`
/// between parts on every system.
fn slashed(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}
