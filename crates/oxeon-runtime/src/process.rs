//! The programs a program runs (`std::process::Command`): host functions
//! of Oxeon's own, imported from [`crate::PROCESS_MODULE`], as WASI has no
//! processes.
//!
//! A program may run only what its grants list (`process = ["git"]`), by
//! the name it was granted as. A bare name is looked up on the host's
//! `PATH` once, before the program runs, never on one the program sets, so
//! a program can't put its own `git` first. A child gets a fixed `PATH` of
//! the system's folders ([`oxeon_host::child::child_path_dirs`]), the
//! variables the program was granted, and what the program sets (not
//! `PATH`, `LD_PRELOAD` and the others
//! [`oxeon_host::child::variable_refused`] lists). There's no shell:
//! arguments go to the program as they are. A program it runs isn't in the
//! sandbox: it can do whatever its user can, which is why each is listed,
//! and why a grant the program could change (a program in, or reached
//! through, a folder it may write) is refused before it runs
//! ([`resolve_grants`]).
//!
//! An editor plugin's children ([`crate::PluginBounds`]) are bounded: each
//! wait for one (`wait`, `wait_output`, reading its output, writing its
//! input) lasts at most the bound, and no longer than what's left of the
//! plugin's call ([`crate::PluginWaits::wait`]), past which the call fails
//! with `TimedOut` and the child is killed (on Unix with its process group, so
//! what it started goes too; on Windows only the child); a child starts
//! in the plugin's folder unless told otherwise, with no input, output or
//! error of the editor's, and git never prompts (`GIT_TERMINAL_PROMPT=0`).
//!
//! Each function returns a WASI error number (0 for none), or one of
//! Oxeon's own (`DENIED_*`) that the library explains.

use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use wasmtime::{Caller, Linker};

use crate::native::{GuestMemory, HostState};

#[cfg(windows)]
mod job;

/// A program's processes, and what it may run. Its threads share them (a
/// clone is the same table), as they share connections.
#[derive(Default, Clone)]
pub(crate) struct ProcessState {
    /// What it may run.
    grants: Arc<Vec<crate::ProcessGrant>>,
    /// Its directories, for `current_dir`, canonical.
    dirs: Arc<oxeon_host::Sandbox>,
    /// The variables it was granted, which its children get too.
    env: Arc<Vec<(String, String)>>,
    /// Whether it has its input (`stdin`), which a child may then share.
    stdin: bool,
    /// The most it may read from a child at once (`output`): its memory.
    max_bytes: usize,
    /// What children's output held here (`wait_output`, until `take`) may
    /// still grow by: all of it together is no more than its memory.
    room_held: Arc<AtomicUsize>,
    /// Its handles and the children it let go of.
    children: Arc<Children>,
    /// An editor plugin's bounds (`None` for a program), shared with its
    /// connections ([`crate::net::NetState::plugin`]).
    pub(crate) plugin: Option<Arc<crate::PluginWaits>>,
    /// For a plugin, the child each pipe's handle came from: killed when
    /// a wait on the pipe outlasts the bound.
    owners: Arc<Mutex<std::collections::HashMap<u32, Weak<Entry>>>>,
}

/// A program's handles and the children it let go of, shared by its
/// threads. A plugin's (`groups`) children are ended with their process
/// groups (on Windows their jobs) when the last of them goes: the plugin
/// unloaded or reloaded, or the editor ending (see [`end`]).
#[derive(Default)]
struct Children {
    /// By handle, at most [`crate::handles::MAX_HANDLES`] open (a
    /// plugin's [`crate::handles::PLUGIN_MAX_HANDLES`]).
    table: Mutex<crate::handles::Handles<Entry>>,
    /// Children the program let go of that may still be running (one
    /// another of its threads may still be waiting for): they count
    /// against [`MAX_CHILDREN`] until they end.
    detached: Mutex<Vec<Arc<Entry>>>,
    /// Whether its children lead process groups (on Windows, jobs) of
    /// their own (a plugin's: see `spawn`).
    groups: bool,
}

impl Drop for Children {
    fn drop(&mut self) {
        if !self.groups {
            return;
        }
        // Each killed here, and reaped on a thread of its own: this runs on
        // the editor's frame (a plugin unloaded or reloaded), and a killed
        // child can take a while to end (one in the middle of a read from
        // a slow disk).
        let mut ended = Vec::new();
        let table = self.table.get_mut().unwrap_or_else(|e| e.into_inner());
        let detached = self.detached.get_mut().unwrap_or_else(|e| e.into_inner());
        for entry in table.drain().chain(detached.drain(..)) {
            if let Entry::Child(c) = &*entry {
                end(&mut c.lock().unwrap_or_else(|e| e.into_inner()));
                ended.push(entry);
            }
        }
        reap_later(ended);
    }
}

/// How many children a program may have at once, running or not yet
/// waited for: enough for a parallel build, not enough to fill the
/// machine. One more is `WouldBlock`, as when the system refuses one.
const MAX_CHILDREN: usize = 256;

/// A child, and on Windows the job a plugin's runs in, with what it
/// starts: closed with the record, which kills any of them still running.
struct Proc {
    child: Child,
    #[cfg(windows)]
    job: Option<job::Job>,
}

impl std::ops::Deref for Proc {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.child
    }
}

impl std::ops::DerefMut for Proc {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}

/// What a handle is: a child, one of its pipes, or what `wait_output`
/// read from one, waiting to be taken.
enum Entry {
    Child(Mutex<Proc>),
    Stdin(Mutex<ChildStdin>),
    Stdout(Mutex<ChildStdout>),
    Stderr(Mutex<ChildStderr>),
    Read(Held),
}

/// Output read from a child and held for the program, counted against
/// [`ProcessState::room_held`] until it's dropped.
struct Held {
    bytes: Vec<u8>,
    room: Arc<AtomicUsize>,
}

impl Held {
    /// Adds `more`, if there's room for it.
    fn extend(&mut self, more: &[u8]) -> bool {
        let fits = self
            .room
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(more.len())
            })
            .is_ok();
        if fits {
            self.bytes.extend_from_slice(more);
        }
        fits
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.room.fetch_add(self.bytes.len(), Ordering::Relaxed);
    }
}

impl ProcessState {
    /// `process` is `grants`' programs as [`resolve_grants`] found them.
    pub(crate) fn new(
        grants: &crate::OsGrants,
        process: Vec<crate::ProcessGrant>,
        max_bytes: usize,
    ) -> ProcessState {
        // (A directory that can't be made canonical can't be opened
        // either: the program has no use of it.)
        let dirs = grants
            .dirs
            .iter()
            .filter_map(|d| oxeon_host::SandboxDir::new(&d.host, &d.guest, d.write).ok())
            .collect();
        ProcessState {
            grants: Arc::new(process),
            dirs: Arc::new(oxeon_host::Sandbox {
                dirs,
                ..Default::default()
            }),
            env: Arc::new(grants.env.clone()),
            stdin: grants.stdin,
            max_bytes,
            room_held: Arc::new(AtomicUsize::new(max_bytes)),
            children: Arc::new(Children {
                table: Mutex::default(),
                detached: Mutex::default(),
                groups: grants.plugin.is_some(),
            }),
            plugin: grants
                .plugin
                .clone()
                .map(|b| Arc::new(crate::PluginWaits::new(b))),
            owners: Arc::default(),
        }
    }

    /// Kills the child the pipe `pipe` came from, if it still has it.
    fn kill_owner(&self, pipe: i32) {
        let owner = self
            .owners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(pipe as u32))
            .and_then(Weak::upgrade);
        if let Some(entry) = owner
            && let Entry::Child(c) = &*entry
        {
            let _ = stop(&mut c.lock().unwrap_or_else(|e| e.into_inner()), true);
        }
    }

    /// Whether the program may start another child: it has fewer than
    /// [`MAX_CHILDREN`], counting those it let go of that still run (the
    /// ones that have ended are reaped here), and room for the child's
    /// handle and its three pipes'. (Threads starting children at once
    /// may each pass this before any adds them.)
    fn room(&self) -> bool {
        let mut detached = self
            .children
            .detached
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        detached.retain(|e| running(e));
        let table = self.table();
        let held = table
            .iter()
            .filter(|e| matches!(***e, Entry::Child(_)))
            .count();
        held + detached.len() < MAX_CHILDREN && table.len() + 4 <= self.max_open()
    }

    /// How many handles it may hold open at once.
    fn max_open(&self) -> usize {
        match self.plugin {
            None => crate::handles::MAX_HANDLES,
            Some(_) => crate::handles::PLUGIN_MAX_HANDLES,
        }
    }

    /// Closes `handle`; a child goes on running, watched until it ends.
    /// A plugin's not waited for is ended with its process group (on
    /// Windows, its job) first ([`end`]): nothing it started outlives the
    /// plugin's hold on it.
    fn close(&self, handle: i32) -> bool {
        let Some(entry) = self.table().remove(handle) else {
            return false;
        };
        // (Under the child's lock, so also when another thread still
        // holds the entry, waiting for it.)
        if self.children.groups
            && let Entry::Child(child) = &*entry
        {
            end(&mut child.lock().unwrap_or_else(|e| e.into_inner()));
        }
        // (Counted until it ends, also while another thread holds it.)
        if running(&entry) {
            self.children
                .detached
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(entry);
        }
        true
    }

    /// Lets go of the child `spawn` started and its pipes (`spawn`'s
    /// handles) when the program can't be told of them: the pipes closed,
    /// and the child stopped, counted until it's reaped.
    fn forget(&self, [child, pipes @ ..]: [u32; 4]) {
        for h in pipes.into_iter().filter(|&h| h != 0) {
            self.table().remove(h as i32);
        }
        if let Some(entry) = self.get(child as i32)
            && let Entry::Child(c) = &*entry
        {
            let _ = stop(
                &mut c.lock().unwrap_or_else(|e| e.into_inner()),
                self.children.groups,
            );
        }
        self.close(child as i32);
    }

    fn table(&self) -> std::sync::MutexGuard<'_, crate::handles::Handles<Entry>> {
        self.children
            .table
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// A new handle for `entry` (its room checked before: [`Self::room`]).
    fn add(&self, entry: Entry) -> u32 {
        self.table().add_arc(Arc::new(entry))
    }

    fn get(&self, handle: i32) -> Option<Arc<Entry>> {
        self.table().get(handle)
    }

    /// Takes the open `handle` out if `keep` says so: its slot stays its
    /// own until [`Self::put`] or [`Self::release`].
    fn take_if(&self, handle: i32, keep: impl Fn(&Entry) -> bool) -> Option<Arc<Entry>> {
        self.table().take_if(handle, keep)
    }

    /// Puts `entry` in the taken-out `handle`.
    fn put(&self, handle: i32, entry: Arc<Entry>) {
        self.table().put(handle, entry);
    }

    /// Frees the taken-out `handle`.
    fn release(&self, handle: i32) {
        self.table().release(handle);
    }
}

/// Whether `entry` is a child that may still be running: one another
/// thread holds (waiting for it) counts as running.
fn running(entry: &Entry) -> bool {
    let Entry::Child(c) = entry else {
        return false;
    };
    let mut c = match c.try_lock() {
        Ok(c) => c,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return true,
    };
    matches!(c.try_wait(), Ok(None))
}

// WASI's error numbers.
const EACCES: i32 = 2;
const EAGAIN: i32 = 6;
const EBADF: i32 = 8;
const EFAULT: i32 = 21;
const EINVAL: i32 = 28;
const EIO: i32 = 29;
const ENOENT: i32 = 44;
const ENOMEM: i32 = 48;
const EPIPE: i32 = 64;
const ETIMEDOUT: i32 = 73;
/// Not WASI's: the grants don't list the program.
const DENIED_PROGRAM: i32 = 1001;
/// Not WASI's: a variable that would load code into what it runs.
const DENIED_VARIABLE: i32 = 1002;
/// Not WASI's: a directory the program wasn't given.
const DENIED_DIR: i32 = 1003;

fn errno(e: &std::io::Error) -> i32 {
    match e.kind() {
        ErrorKind::NotFound => ENOENT,
        ErrorKind::PermissionDenied => EACCES,
        ErrorKind::InvalidInput => EINVAL,
        ErrorKind::BrokenPipe => EPIPE,
        ErrorKind::OutOfMemory => ENOMEM,
        _ => EIO,
    }
}

/// The guest's bytes `[at, at + len)`: no more than its memory can hold.
fn read_bytes(caller: &mut Caller<'_, HostState>, at: i32, len: i32) -> Option<Vec<u8>> {
    let len = len as u32 as usize;
    if len > caller.data().net.processes.max_bytes {
        return None;
    }
    // (Checks the range is in its memory before making room for it.)
    crate::net::read_bytes(caller, at, len as i32)
}

pub(crate) fn write_bytes(caller: &mut Caller<'_, HostState>, at: i32, bytes: &[u8]) -> bool {
    GuestMemory::of(caller).is_some_and(|m| m.write(&mut *caller, at as u32 as usize, bytes))
}

fn write_u32s(caller: &mut Caller<'_, HostState>, at: i32, values: &[u32]) -> bool {
    let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    write_bytes(caller, at, &bytes)
}

/// The texts in `bytes`, each its length (4 bytes, little-endian) and
/// its bytes.
fn texts(mut bytes: &[u8]) -> Option<Vec<String>> {
    let mut out = Vec::new();
    while !bytes.is_empty() {
        let len = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
        let text = bytes.get(4..4 + len)?;
        out.push(String::from_utf8(text.to_vec()).ok()?);
        bytes = &bytes[4 + len..];
    }
    Some(out)
}

/// Where `name` is on the host's `PATH` (its absolute folders), as the
/// system would find it: the first folder with a file of that name (on
/// Windows, with one of `.com`, `.exe`, `.bat`, `.cmd` if it has no
/// extension). Looked up once, before the program runs ([`resolve_grants`]).
fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let names: Vec<String> = if cfg!(windows) && Path::new(name).extension().is_none() {
        [".com", ".exe", ".bat", ".cmd"]
            .iter()
            .map(|e| format!("{name}{e}"))
            .collect()
    } else {
        vec![name.to_owned()]
    };
    std::env::split_paths(&path)
        .filter(|d| d.is_absolute())
        .flat_map(|d| names.iter().map(move |n| d.join(n)))
        .find(|p| p.is_file())
}

/// `path` with links resolved as far as it exists, and the rest as given:
/// where it is, or would be once made.
fn real(path: &Path) -> PathBuf {
    if let Ok(p) = std::fs::canonicalize(path) {
        return p;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if parent != path => real(parent).join(name),
        _ => path.to_owned(),
    }
}

/// The program's `process` grants with where each is: a name looked up
/// on the host's `PATH` now, once (`None` if it isn't there), so that
/// what's found can't change while the program runs. Refuses grants that
/// would let the program change what it runs: a program (granted by path,
/// or found on the `PATH`) in a folder it may write, or through one (any
/// folder on its way, as the program could rename one and put its own in
/// its place, or the file a link there leads to); and any `process` grant
/// with a folder of the children's `PATH`
/// ([`oxeon_host::child::child_path_dirs`]) in, or the same as, one it may
/// write. Checked before the program runs.
pub(crate) fn resolve_grants(grants: &crate::OsGrants) -> Result<Vec<crate::ProcessGrant>, String> {
    if grants.process.is_empty() {
        return Ok(Vec::new());
    }
    let writable: Vec<(PathBuf, &crate::DirGrant)> = grants
        .dirs
        .iter()
        .filter(|d| d.write)
        .map(|d| {
            (
                real(&std::path::absolute(&d.host).unwrap_or(d.host.clone())),
                d,
            )
        })
        .collect();
    let refuse = |what: String, dir: &crate::DirGrant| {
        Err(format!(
            "{what} lies in `{}`, which `fs` lets the program write: it could change what it runs. Grant one or the other, or keep the tool out of the folders it may write",
            dir.guest
        ))
    };
    let mut resolved = Vec::new();
    for grant in &grants.process {
        let (path, what) = match &grant.path {
            Some(path) => (path.clone(), format!("`{}` in `process`", grant.name)),
            None => match on_path(&grant.name) {
                Some(path) => {
                    let what = format!(
                        "`{}` in `process`, found on the `PATH` at `{}`,",
                        grant.name,
                        path.display()
                    );
                    (path, what)
                }
                None => {
                    resolved.push(grant.clone());
                    continue;
                }
            },
        };
        let full = std::path::absolute(&path).unwrap_or(path.clone());
        // Each place on its way, as the folder before it leads there, and
        // the file it leads to.
        let mut places: Vec<PathBuf> = full
            .ancestors()
            .filter_map(|a| Some(real(a.parent()?).join(a.file_name()?)))
            .collect();
        places.push(real(&full));
        for (w, dir) in &writable {
            if places.iter().any(|p| p != w && p.starts_with(w)) {
                return refuse(what, dir);
            }
        }
        resolved.push(crate::ProcessGrant {
            name: grant.name.clone(),
            path: Some(path),
        });
    }
    for folder in oxeon_host::child::child_path_dirs() {
        let folder = real(&folder);
        for (w, dir) in &writable {
            if folder.starts_with(w) {
                return refuse(
                    format!(
                        "`{}`, where `process` finds commands by name,",
                        folder.display()
                    ),
                    dir,
                );
            }
        }
    }
    Ok(resolved)
}

/// Where the program at `name` is, if its grants list it.
fn program(state: &ProcessState, name: &str) -> Result<PathBuf, i32> {
    let grant = state
        .grants
        .iter()
        .find(|g| g.name == name)
        .ok_or(DENIED_PROGRAM)?;
    // (A name not on the `PATH` when the program started.)
    grant.path.clone().ok_or(ENOENT)
}

/// The host directory for the program's `dir`: named as its `std::fs`
/// would name it (in one of its directories; no `..`, absolute path or
/// empty part), and, with any links on its way followed, still in one.
/// The child is started in the place the links led to.
fn host_dir(state: &ProcessState, dir: &str) -> Result<PathBuf, i32> {
    let place = state.dirs.resolve_followed(dir).map_err(|_| DENIED_DIR)?;
    let Ok(place) = std::fs::canonicalize(&place) else {
        // (It doesn't exist: the child can't start there.)
        return Err(ENOENT);
    };
    if state.dirs.dirs.iter().any(|d| place.starts_with(&d.host)) {
        Ok(place)
    } else {
        Err(DENIED_DIR)
    }
}

/// How a child's input or output is set up, as the library passes it: 3
/// gives it a copy of `pipe`, one of another child's (`a | b`). As in
/// Rust, the command keeps `pipe` (it may start again, giving it again):
/// the library closes it when the command drops or is set up otherwise.
fn stdio(state: &ProcessState, code: i32, granted: bool, pipe: u32) -> Result<Stdio, i32> {
    Ok(match code {
        1 if granted => Stdio::inherit(),
        2 => Stdio::piped(),
        3 => {
            let entry = state.get(pipe as i32).ok_or(EBADF)?;
            // (Not while another thread of the program reads from it.)
            let copy = match &*entry {
                Entry::Stdout(p) => copy_pipe(&*unpoisoned(p.try_lock())?),
                Entry::Stderr(p) => copy_pipe(&*unpoisoned(p.try_lock())?),
                Entry::Stdin(p) => copy_pipe(&*unpoisoned(p.try_lock())?),
                _ => return Err(EBADF),
            };
            copy.map_err(|e| errno(&e))?
        }
        _ => Stdio::null(),
    })
}

/// A pipe's lock taken without waiting: a lock poisoned by a panicking
/// reader still gives the pipe (as Rust's fd would), a held one is `EBADF`.
fn unpoisoned<G>(r: std::sync::TryLockResult<G>) -> Result<G, i32> {
    match r {
        Ok(g) => Ok(g),
        Err(std::sync::TryLockError::Poisoned(e)) => Ok(e.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => Err(EBADF),
    }
}

/// A copy of a child's pipe for another child, the original kept.
#[cfg(unix)]
fn copy_pipe(pipe: &impl std::os::fd::AsFd) -> std::io::Result<Stdio> {
    Ok(Stdio::from(pipe.as_fd().try_clone_to_owned()?))
}

#[cfg(windows)]
fn copy_pipe(pipe: &impl std::os::windows::io::AsHandle) -> std::io::Result<Stdio> {
    Ok(Stdio::from(pipe.as_handle().try_clone_to_owned()?))
}

/// What the program asked for: what to run, how.
struct Request {
    program: String,
    args: Vec<String>,
    env: Vec<u8>,
    dir: Option<String>,
    stdio: i32,
    /// The pipes given to its input, output and error (`stdio`'s 3).
    pipes: [u32; 3],
}

/// Starts the child: its handle, and its pipes' (0 for none).
fn spawn(state: &ProcessState, request: Request) -> Result<[u32; 4], i32> {
    let path = program(state, &request.program)?;
    if !state.room() {
        return Err(EAGAIN);
    }
    let mut command = std::process::Command::new(&path);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.arg0(&request.program);
        // A plugin's child leads a process group of its own, which is
        // killed whole ([`stop`]): what it starts goes with it.
        if state.plugin.is_some() {
            command.process_group(0);
        }
    }
    // On Windows a plugin's child runs in a job of its own instead, put
    // there before it runs anything: it starts suspended (no other
    // creation flags are set), and [`job::confine`] lets it run.
    #[cfg(windows)]
    if state.plugin.is_some() {
        use std::os::windows::process::CommandExt;
        command.creation_flags(job::START_SUSPENDED);
    }
    command.args(&request.args);
    // Its environment: the variables the program was granted, then the
    // program's changes, then the fixed `PATH` and on Windows `SystemRoot`.
    command.env_clear();
    command.envs(state.env.iter().map(|(k, v)| (k, v)));
    // The changes to the environment, in order: 0 clears it, 1 sets a
    // variable (its name and value), 2 removes one (its name).
    let mut env = request.env.as_slice();
    while let Some((&op, rest)) = env.split_first() {
        env = rest;
        match op {
            0 => {
                command.env_clear();
            }
            1 | 2 => {
                let mut take = || -> Option<String> {
                    let len = u32::from_le_bytes(env.get(..4)?.try_into().ok()?) as usize;
                    let text = String::from_utf8(env.get(4..4 + len)?.to_vec()).ok()?;
                    env = &env[4 + len..];
                    Some(text)
                };
                let key = take().ok_or(EINVAL)?;
                // (A name with `=` would set another variable than the one
                // checked.)
                if oxeon_host::child::key_invalid(&key) {
                    return Err(EINVAL);
                }
                if op == 1 {
                    let value = take().ok_or(EINVAL)?;
                    if oxeon_host::child::variable_refused(&key) {
                        return Err(DENIED_VARIABLE);
                    }
                    command.env(key, value);
                } else {
                    if oxeon_host::child::removal_refused(&key) {
                        return Err(DENIED_VARIABLE);
                    }
                    command.env_remove(key);
                }
            }
            _ => return Err(EINVAL),
        }
    }
    // What it always gets, whatever it cleared: the fixed `PATH` and on
    // Windows `SystemRoot`.
    command.envs(oxeon_host::child::child_base_env());
    command.env("PATH", oxeon_host::child::child_path());
    // A plugin's child never waits on a terminal for a password: the
    // editor's frame would wait with it.
    if state.plugin.is_some() {
        command.env("GIT_TERMINAL_PROMPT", "0");
    }
    match (&request.dir, &state.plugin) {
        (Some(dir), _) => {
            command.current_dir(host_dir(state, dir)?);
        }
        // A plugin's child starts in the plugin's folder, not the
        // editor's.
        (None, Some(p)) => {
            command.current_dir(&p.bounds.dir);
        }
        (None, None) => {}
    }
    let code = request.stdio;
    let [p_in, p_out, p_err] = request.pipes;
    // (A plugin has no input, output or error of its own to share: its
    // child's are null unless piped. The editor's are the user's, and
    // headless its output carries the editor's answers.)
    let stdin_granted = state.stdin && state.plugin.is_none();
    let output_granted = state.plugin.is_none();
    command.stdin(stdio(state, code & 3, stdin_granted, p_in)?);
    command.stdout(stdio(state, (code >> 2) & 3, output_granted, p_out)?);
    command.stderr(stdio(state, (code >> 4) & 3, output_granted, p_err)?);
    let mut child = command.spawn().map_err(|e| errno(&e))?;
    #[cfg(windows)]
    let job = match state.plugin {
        Some(_) => match job::confine(&child) {
            Ok(job) => Some(job),
            // Never run unconfined: killed while still suspended. The
            // error is the job's, not the program's (a `NotFound` here
            // isn't ENOENT, "no such program").
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(EIO);
            }
        },
        None => None,
    };
    let stdin = child
        .stdin
        .take()
        .map(|p| state.add(Entry::Stdin(Mutex::new(p))));
    let stdout = child
        .stdout
        .take()
        .map(|p| state.add(Entry::Stdout(Mutex::new(p))));
    let stderr = child
        .stderr
        .take()
        .map(|p| state.add(Entry::Stderr(Mutex::new(p))));
    let handle = state.add(Entry::Child(Mutex::new(Proc {
        child,
        #[cfg(windows)]
        job,
    })));
    if state.plugin.is_some()
        && let Some(entry) = state.get(handle as i32)
    {
        let mut owners = state.owners.lock().unwrap_or_else(|e| e.into_inner());
        owners.retain(|_, o| o.strong_count() > 0);
        for pipe in [stdin, stdout, stderr].into_iter().flatten() {
            owners.insert(pipe, Arc::downgrade(&entry));
        }
    }
    Ok([
        handle,
        stdin.unwrap_or(0),
        stdout.unwrap_or(0),
        stderr.unwrap_or(0),
    ])
}

/// How a child ended, as the library reads it: 0 and its code, or 1 and
/// the signal that ended it.
fn status_words(status: std::process::ExitStatus) -> [u32; 2] {
    if let Some(code) = status.code() {
        return [0, code as u32];
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return [1, signal as u32];
        }
    }
    [0, u32::MAX]
}

fn with_child<T>(
    caller: &Caller<'_, HostState>,
    handle: i32,
    f: impl FnOnce(&mut Child) -> std::io::Result<T>,
) -> Result<T, i32> {
    let entry = caller.data().net.processes.get(handle).ok_or(EBADF)?;
    let Entry::Child(child) = &*entry else {
        return Err(EBADF);
    };
    let mut child = child.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut child).map_err(|e| errno(&e))
}

/// Reads all of `pipe` into `out`, until it ends or the output held for
/// the program would be more than its memory (false).
fn read_all(pipe: &mut dyn Read, out: &mut Held) -> bool {
    let mut buf = [0u8; 8192];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) => return true,
            Ok(n) => {
                // All held output draws on the one allowance.
                if !out.extend(&buf[..n]) {
                    return false;
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return true,
        }
    }
}

/// `wait_output`: reads the child's piped output and error to their ends,
/// both at once (so a child that fills one while the other is read
/// doesn't wait forever), then waits for it.
fn wait_output(
    state: &ProcessState,
    child: i32,
    out: i32,
    err: i32,
) -> Result<([u32; 2], usize, usize), i32> {
    let pipe = |h: i32| -> Result<Option<Arc<Entry>>, i32> {
        if h == 0 {
            return Ok(None);
        }
        state
            .take_if(h, |e| matches!(e, Entry::Stdout(_) | Entry::Stderr(_)))
            .map(Some)
            .ok_or(EBADF)
    };
    // (The pipes are the host's from here: closed when it fails, so the
    // library never closes them again.)
    let (out_pipe, err_pipe) = match (pipe(out), pipe(err)) {
        (Ok(o), Ok(e)) => (o, e),
        (o, e) => {
            if let Ok(Some(_)) = o {
                state.release(out);
            }
            if let Ok(Some(_)) = e {
                state.release(err);
            }
            return Err(EBADF);
        }
    };
    let waited = wait_output_taken(state, child, (out, err), (out_pipe, err_pipe));
    if waited.is_err() {
        // (The pipes are closed: what they held is lost.)
        for h in [out, err] {
            if h != 0 {
                state.release(h);
            }
        }
    }
    waited
}

/// [`wait_output`] with its pipes taken out of the table: put back holding
/// what they read when it succeeds.
fn wait_output_taken(
    state: &ProcessState,
    child: i32,
    (out, err): (i32, i32),
    (out_pipe, err_pipe): (Option<Arc<Entry>>, Option<Arc<Entry>>),
) -> Result<([u32; 2], usize, usize), i32> {
    let ((out_bytes, out_fits), (err_bytes, err_fits)) = match &state.plugin {
        None => read_pipes(state, out_pipe, err_pipe),
        Some(p) => {
            let deadline = Instant::now() + p.wait();
            match read_pipes_until(state, out_pipe, err_pipe, deadline) {
                Ok(read) => {
                    let entry = state.get(child).ok_or(EBADF)?;
                    let left = deadline.saturating_duration_since(Instant::now());
                    let status = wait_within(&entry, left)?;
                    return finish_output(state, out, err, status, read);
                }
                Err(e) => {
                    // The child outlasted the bound: stopped with what it
                    // started, and reaped.
                    if let Some(entry) = state.get(child)
                        && let Entry::Child(c) = &*entry
                    {
                        let mut c = c.lock().unwrap_or_else(|e| e.into_inner());
                        let _ = stop(&mut c, true);
                        let _ = c.wait();
                    }
                    return Err(e);
                }
            }
        }
    };
    let entry = state.get(child).ok_or(EBADF)?;
    let Entry::Child(c) = &*entry else {
        return Err(EBADF);
    };
    let mut c = c.lock().unwrap_or_else(|e| e.into_inner());
    if !(out_fits && err_fits) {
        // More than the program's memory: Rust's program would run out of
        // it; this one is told, and the child stopped.
        let _ = c.kill();
        let _ = c.wait();
        return Err(ENOMEM);
    }
    let status = c.wait().map_err(|e| errno(&e))?;
    drop(c);
    finish_output(
        state,
        out,
        err,
        status,
        ((out_bytes, out_fits), (err_bytes, err_fits)),
    )
}

/// What `wait_output` read, given to the program: held under the pipes'
/// handles for `take`. ENOMEM if it was more than the program's memory.
#[allow(clippy::type_complexity)]
fn finish_output(
    state: &ProcessState,
    out: i32,
    err: i32,
    status: std::process::ExitStatus,
    ((out_bytes, out_fits), (err_bytes, err_fits)): ((Held, bool), (Held, bool)),
) -> Result<([u32; 2], usize, usize), i32> {
    if !(out_fits && err_fits) {
        return Err(ENOMEM);
    }
    let (out_len, err_len) = (out_bytes.bytes.len(), err_bytes.bytes.len());
    if out != 0 {
        state.put(out, Arc::new(Entry::Read(out_bytes)));
    }
    if err != 0 {
        state.put(err, Arc::new(Entry::Read(err_bytes)));
    }
    Ok((status_words(status), out_len, err_len))
}

/// Reads the pipes `out_pipe` and `err_pipe` to their ends, both at once
/// (so a child that fills one while the other is read doesn't wait
/// forever): what each held, and whether it fit in the program's memory.
fn read_pipes(
    state: &ProcessState,
    out_pipe: Option<Arc<Entry>>,
    err_pipe: Option<Arc<Entry>>,
) -> ((Held, bool), (Held, bool)) {
    let read = |entry: Option<Arc<Entry>>| -> (Held, bool) {
        let mut bytes = Held {
            bytes: Vec::new(),
            room: state.room_held.clone(),
        };
        let fits = match entry.as_deref() {
            Some(Entry::Stdout(p)) => read_all(
                &mut *p.lock().unwrap_or_else(|e| e.into_inner()),
                &mut bytes,
            ),
            Some(Entry::Stderr(p)) => read_all(
                &mut *p.lock().unwrap_or_else(|e| e.into_inner()),
                &mut bytes,
            ),
            _ => true,
        };
        (bytes, fits)
    };
    std::thread::scope(|s| {
        let other = s.spawn(|| read(err_pipe));
        let mine = read(out_pipe);
        let other = other.join().unwrap_or_else(|_| {
            let none = Held {
                bytes: Vec::new(),
                room: state.room_held.clone(),
            };
            (none, false)
        });
        (mine, other)
    })
}

/// [`read_pipes`] for a plugin, ending by `deadline` (ETIMEDOUT past it).
/// On Unix both pipes are read as `poll` finds them ready, so nothing is
/// left blocked on a pipe a grandchild holds; elsewhere on a thread, which
/// the end of the child's job (on Windows) ends.
#[allow(clippy::type_complexity)]
fn read_pipes_until(
    state: &ProcessState,
    out_pipe: Option<Arc<Entry>>,
    err_pipe: Option<Arc<Entry>>,
    deadline: Instant,
) -> Result<((Held, bool), (Held, bool)), i32> {
    #[cfg(not(unix))]
    {
        let reading = state.clone();
        let wait = deadline.saturating_duration_since(Instant::now());
        within(wait, move || read_pipes(&reading, out_pipe, err_pipe))
    }
    #[cfg(unix)]
    {
        let held = || Held {
            bytes: Vec::new(),
            room: state.room_held.clone(),
        };
        // Each pipe, locked for the whole read (`None` once it ended),
        // what it gave, and whether that fit.
        fn lock(entry: &Option<Arc<Entry>>) -> Option<Box<dyn ReadFd + '_>> {
            match entry.as_deref() {
                Some(Entry::Stdout(p)) => {
                    Some(Box::new(p.lock().unwrap_or_else(|e| e.into_inner())))
                }
                Some(Entry::Stderr(p)) => {
                    Some(Box::new(p.lock().unwrap_or_else(|e| e.into_inner())))
                }
                _ => None,
            }
        }
        let mut pipes = [
            (lock(&out_pipe), held(), true),
            (lock(&err_pipe), held(), true),
        ];
        let mut buf = [0u8; 8192];
        loop {
            let mut fds: Vec<(std::os::fd::RawFd, libc::c_short)> = pipes
                .iter()
                .filter_map(|(p, _, _)| p.as_ref().map(|p| (p.fd(), libc::POLLIN)))
                .collect();
            if fds.is_empty() {
                break;
            }
            if !ready(&mut fds, deadline)? {
                return Err(ETIMEDOUT);
            }
            for (pipe, bytes, fits) in pipes.iter_mut() {
                let Some(p) = pipe else { continue };
                let fd = p.fd();
                if !fds.iter().any(|&(f, r)| f == fd && r != 0) {
                    continue;
                }
                match p.read_some(&mut buf) {
                    Ok(0) => *pipe = None,
                    Ok(n) => {
                        // All held output draws on the one allowance.
                        if !bytes.extend(&buf[..n]) {
                            *fits = false;
                            *pipe = None;
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(_) => *pipe = None,
                }
            }
        }
        let [(_, out, out_fits), (_, err, err_fits)] = pipes;
        Ok(((out, out_fits), (err, err_fits)))
    }
}

/// A child's output or error pipe, locked, for [`read_pipes_until`].
#[cfg(unix)]
trait ReadFd {
    fn fd(&self) -> std::os::fd::RawFd;
    fn read_some(&mut self, buf: &mut [u8]) -> std::io::Result<usize>;
}

#[cfg(unix)]
impl<P: Read + std::os::fd::AsRawFd> ReadFd for std::sync::MutexGuard<'_, P> {
    fn fd(&self) -> std::os::fd::RawFd {
        (**self).as_raw_fd()
    }

    fn read_some(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        (**self).read(buf)
    }
}

/// Runs `f` on a thread of its own, waiting for it at most `wait`: its
/// value, or ETIMEDOUT (the thread is left to end on its own). For a
/// plugin's calls that would block (on a child's pipe), which the host
/// can't otherwise stop (on Unix, `poll` waits instead).
#[cfg(not(unix))]
fn within<T: Send + 'static>(
    wait: Duration,
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, i32> {
    let (send, recv) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("oxeon-plugin-wait".to_owned())
        .spawn(move || {
            let _ = send.send(f());
        })
        .map_err(|_| EAGAIN)?;
    recv.recv_timeout(wait).map_err(|_| ETIMEDOUT)
}

/// Waits for the child `entry` at most `wait` (asking whether it ended,
/// never holding its lock while it runs): how it ended, or ETIMEDOUT, the
/// child killed and reaped.
fn wait_within(entry: &Entry, wait: Duration) -> Result<std::process::ExitStatus, i32> {
    let Entry::Child(c) = entry else {
        return Err(EBADF);
    };
    let deadline = Instant::now() + wait;
    let mut pause = Duration::from_millis(1);
    loop {
        {
            let mut c = c.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(status) = c.try_wait().map_err(|e| errno(&e))? {
                return Ok(status);
            }
            if Instant::now() >= deadline {
                let _ = stop(&mut c, true);
                let _ = c.wait();
                return Err(ETIMEDOUT);
            }
        }
        std::thread::sleep(pause.min(deadline.saturating_duration_since(Instant::now())));
        pause = (pause * 2).min(Duration::from_millis(20));
    }
}

/// Reads at most `size` bytes of the child's output or error `pipe`,
/// waiting for some: for a plugin, no longer than its bound, past which
/// the child is killed (which ends the read) and ETIMEDOUT returned.
fn pipe_read(state: &ProcessState, pipe: i32, size: usize) -> Result<Vec<u8>, i32> {
    let entry = state.get(pipe).ok_or(EBADF)?;
    if !matches!(&*entry, Entry::Stdout(_) | Entry::Stderr(_)) {
        return Err(EBADF);
    }
    let read_from = move |entry: &Entry| {
        let mut bytes = vec![0u8; size];
        let read = match entry {
            Entry::Stdout(p) => p.lock().unwrap_or_else(|e| e.into_inner()).read(&mut bytes),
            Entry::Stderr(p) => p.lock().unwrap_or_else(|e| e.into_inner()).read(&mut bytes),
            _ => Err(ErrorKind::InvalidInput.into()),
        };
        read.map(|n| {
            bytes.truncate(n);
            bytes
        })
        .map_err(|e| errno(&e))
    };
    let Some(p) = &state.plugin else {
        return read_from(&entry);
    };
    // On Unix the read waits for the pipe to have something (or to end)
    // with `poll`, so nothing is left blocked on it; elsewhere a thread
    // reads it, which the end of the child's job (on Windows) ends.
    #[cfg(unix)]
    let read = {
        let deadline = Instant::now() + p.wait();
        let fd = match &*entry {
            Entry::Stdout(p) => fd_of(&*p.lock().unwrap_or_else(|e| e.into_inner())),
            Entry::Stderr(p) => fd_of(&*p.lock().unwrap_or_else(|e| e.into_inner())),
            _ => return Err(EBADF),
        };
        match ready(&mut [(fd, libc::POLLIN)], deadline) {
            Ok(true) => read_from(&entry),
            Ok(false) => Err(ETIMEDOUT),
            Err(e) => Err(e),
        }
    };
    #[cfg(not(unix))]
    let read = within(p.wait(), move || read_from(&entry)).and_then(|r| r);
    read.inspect_err(|e| {
        if *e == ETIMEDOUT {
            state.kill_owner(pipe);
        }
    })
}

/// Writes `bytes` to the child's input `pipe`: how much it took. For a
/// plugin, a child that takes none within its bound is killed (which
/// ends the write) and ETIMEDOUT returned.
fn pipe_write(state: &ProcessState, pipe: i32, bytes: Vec<u8>) -> Result<usize, i32> {
    let entry = state.get(pipe).ok_or(EBADF)?;
    if !matches!(&*entry, Entry::Stdin(_)) {
        return Err(EBADF);
    }
    // On Unix a plugin writes at most `PIPE_BUF` bytes at once, which go
    // without blocking once `poll` says the pipe has room.
    #[cfg(unix)]
    let bytes = match &state.plugin {
        Some(_) => bytes[..bytes.len().min(libc::PIPE_BUF)].to_vec(),
        None => bytes,
    };
    let write_to = move |entry: &Entry| match entry {
        Entry::Stdin(p) => p
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .write(&bytes)
            .map_err(|e| errno(&e)),
        _ => Err(EBADF),
    };
    let Some(p) = &state.plugin else {
        return write_to(&entry);
    };
    // Elsewhere a thread writes, which the child's end ends.
    #[cfg(unix)]
    let wrote = {
        let deadline = Instant::now() + p.wait();
        let Entry::Stdin(pipe_in) = &*entry else {
            return Err(EBADF);
        };
        let fd = fd_of(&*pipe_in.lock().unwrap_or_else(|e| e.into_inner()));
        match ready(&mut [(fd, libc::POLLOUT)], deadline) {
            Ok(true) => write_to(&entry),
            Ok(false) => Err(ETIMEDOUT),
            Err(e) => Err(e),
        }
    };
    #[cfg(not(unix))]
    let wrote = within(p.wait(), move || write_to(&entry)).and_then(|r| r);
    wrote.inspect_err(|e| {
        if *e == ETIMEDOUT {
            state.kill_owner(pipe);
        }
    })
}

/// `kill(child)`: stops the child `handle` (nothing if it has ended); a
/// plugin's with what it started ([`stop`]).
fn kill(state: &ProcessState, handle: i32) -> Result<(), i32> {
    let entry = state.get(handle).ok_or(EBADF)?;
    let Entry::Child(child) = &*entry else {
        return Err(EBADF);
    };
    let mut child = child.lock().unwrap_or_else(|e| e.into_inner());
    stop(&mut child, state.plugin.is_some()).map_err(|e| errno(&e))
}

/// Stops the child `c`; for a plugin's (`tree`) with every process in its
/// group (it leads one: see `spawn`), on Windows in its job, so what it
/// started goes too and no grandchild keeps its pipes open. (The job is
/// the child's own, so it's ended even once the child is reaped; a group
/// only while it isn't.)
fn stop(c: &mut Proc, tree: bool) -> std::io::Result<()> {
    #[cfg(unix)]
    if tree && !reaped(c) {
        // SAFETY: `kill` reads and writes no memory of ours. The child
        // isn't reaped (checked under its lock, which every wait for it
        // takes), so its id is still its group's, never another
        // process's.
        unsafe {
            libc::kill(-(c.id() as libc::pid_t), libc::SIGKILL);
        }
    }
    #[cfg(windows)]
    if tree && let Some(job) = &c.job {
        let _ = job.terminate();
    }
    #[cfg(not(any(unix, windows)))]
    let _ = tree;
    c.kill()
}

/// Ends a plugin's child `c` the plugin no longer holds, with its process
/// group ([`stop`], on Unix only while it isn't reaped) or its job,
/// without waiting for it: a closed one is reaped later
/// ([`ProcessState::room`]), and those the plugin's [`Children`] held when
/// they went by [`reap_later`].
fn end(c: &mut Proc) {
    let _ = stop(c, true);
}

/// Waits for the children `ended` (killed by [`end`]) on a thread of its
/// own, so they don't stay zombies, without holding the thread that let
/// them go.
#[cfg(unix)]
fn reap_later(ended: Vec<Arc<Entry>>) {
    if ended.is_empty() {
        return;
    }
    // (If no thread can start, they stay zombies until the editor ends.)
    let _ = std::thread::Builder::new()
        .name("oxeon-plugin-reap".to_owned())
        .spawn(move || {
            #[cfg(test)]
            drop(tests::REAP_HELD.lock().unwrap_or_else(|e| e.into_inner()));
            for entry in ended {
                if let Entry::Child(c) = &*entry {
                    let _ = c.lock().unwrap_or_else(|e| e.into_inner()).wait();
                }
            }
        });
}

/// On Windows a child leaves no zombie: its handle closes when dropped
/// (and its job's, which ends any of the job's processes left).
#[cfg(not(unix))]
fn reap_later(ended: Vec<Arc<Entry>>) {
    drop(ended);
}

/// Whether the child `c` was reaped (by std's `wait` or `try_wait`):
/// asked with `waitid`'s `WNOWAIT`, which leaves it to be reaped.
#[cfg(unix)]
fn reaped(c: &Child) -> bool {
    // SAFETY: a zeroed `siginfo_t` is a valid one for `waitid` to write
    // into, and `info` outlives the call.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        libc::waitid(
            libc::P_PID,
            c.id() as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        ) != 0
    }
}

#[cfg(unix)]
fn fd_of(pipe: &impl std::os::fd::AsRawFd) -> std::os::fd::RawFd {
    pipe.as_raw_fd()
}

/// Waits until one of `fds` is ready for what it asks (`POLLIN`,
/// `POLLOUT`), or ended, or `deadline` passes: true when one is (each
/// one's `events` replaced by what it's ready for), false at the
/// deadline.
#[cfg(unix)]
fn ready(fds: &mut [(std::os::fd::RawFd, libc::c_short)], deadline: Instant) -> Result<bool, i32> {
    loop {
        let mut polled: Vec<libc::pollfd> = fds
            .iter()
            .map(|&(fd, events)| libc::pollfd {
                fd,
                events,
                revents: 0,
            })
            .collect();
        let left = deadline.saturating_duration_since(Instant::now());
        let ms = left.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as libc::c_int;
        // SAFETY: `polled` is `polled.len()` valid `pollfd`s, alive for the
        // call; the descriptors are pipes this state holds (locked or
        // owned by the caller), so none closes meanwhile.
        let n = unsafe { libc::poll(polled.as_mut_ptr(), polled.len() as libc::nfds_t, ms) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(errno(&e));
        }
        if n > 0 {
            for (f, p) in fds.iter_mut().zip(&polled) {
                f.1 = p.revents;
            }
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
    }
}

/// The functions, added to a program's linker.
/// A child's entry, to kill should a plugin's call waiting on it be
/// dropped (the plugin unloaded): with what it started.
fn killer(entry: Option<&Arc<Entry>>) -> impl FnOnce() + Send + 'static {
    let entry = entry.map(Arc::downgrade);
    move || {
        if let Some(entry) = entry.and_then(|e| e.upgrade())
            && let Entry::Child(c) = &*entry
        {
            let _ = stop(&mut c.lock().unwrap_or_else(|e| e.into_inner()), true);
        }
    }
}

/// An editor plugin's `wait`, `wait_output`, `read` and `write`, in place
/// of [`add_to_linker`]'s: each waits on the plugin's machine thread
/// (`crate::machine`), its call suspended, so the editor's frame goes on;
/// still within `PluginBounds::wait`, past which the child is killed. That
/// thread also reaps a child killed there.
pub(crate) fn add_async_to_linker(linker: &mut Linker<HostState>) -> wasmtime::Result<()> {
    use crate::native::on_machine;
    let m = crate::PROCESS_MODULE;
    linker.func_wrap_async(
        m,
        "wait",
        |mut caller: Caller<'_, HostState>, (child, out): (i32, i32)| {
            Box::new(async move {
                let state = caller.data().net.processes.clone();
                let Some(p) = state.plugin.clone() else {
                    return EBADF;
                };
                let Some(entry) = state.get(child) else {
                    return EBADF;
                };
                let cancel = killer(Some(&entry));
                let job = move || wait_within(&entry, p.wait());
                match on_machine(&mut caller, job, cancel).await {
                    Some(Ok(s)) if write_u32s(&mut caller, out, &status_words(s)) => 0,
                    Some(Ok(_)) => EFAULT,
                    Some(Err(e)) => e,
                    None => EAGAIN,
                }
            })
        },
    )?;
    linker.func_wrap_async(
        m,
        "read",
        |mut caller: Caller<'_, HostState>, (pipe, buf, len, out): (i32, i32, i32, i32)| {
            Box::new(async move {
                let state = caller.data().net.processes.clone();
                let size = (len as u32 as usize).min(64 << 10);
                let owner = state.clone();
                let job = move || pipe_read(&state, pipe, size);
                let cancel = move || owner.kill_owner(pipe);
                match on_machine(&mut caller, job, cancel).await {
                    Some(Ok(bytes))
                        if write_bytes(&mut caller, buf, &bytes)
                            && write_u32s(&mut caller, out, &[bytes.len() as u32]) =>
                    {
                        0
                    }
                    Some(Ok(_)) => EFAULT,
                    Some(Err(e)) => e,
                    None => EAGAIN,
                }
            })
        },
    )?;
    linker.func_wrap_async(
        m,
        "write",
        |mut caller: Caller<'_, HostState>, (pipe, buf, len, out): (i32, i32, i32, i32)| {
            Box::new(async move {
                let Some(bytes) = read_bytes(&mut caller, buf, len) else {
                    return EFAULT;
                };
                let state = caller.data().net.processes.clone();
                let owner = state.clone();
                let job = move || pipe_write(&state, pipe, bytes);
                let cancel = move || owner.kill_owner(pipe);
                match on_machine(&mut caller, job, cancel).await {
                    Some(Ok(n)) if write_u32s(&mut caller, out, &[n as u32]) => 0,
                    Some(Ok(_)) => EFAULT,
                    Some(Err(e)) => e,
                    None => EAGAIN,
                }
            })
        },
    )?;
    linker.func_wrap_async(
        m,
        "wait_output",
        |mut caller: Caller<'_, HostState>, (child, out, err, result): (i32, i32, i32, i32)| {
            Box::new(async move {
                let state = caller.data().net.processes.clone();
                let cancel = killer(state.get(child).as_ref());
                let job = move || wait_output(&state, child, out, err);
                match on_machine(&mut caller, job, cancel).await {
                    Some(Ok(([a, b], o, e)))
                        if write_u32s(&mut caller, result, &[a, b, o as u32, e as u32]) =>
                    {
                        0
                    }
                    Some(Ok(_)) => EFAULT,
                    Some(Err(e)) => e,
                    None => EAGAIN,
                }
            })
        },
    )?;
    Ok(())
}

pub(crate) fn add_to_linker(linker: &mut Linker<HostState>) -> wasmtime::Result<()> {
    let m = crate::PROCESS_MODULE;
    // `spawn(program, len, args, args_len, env, env_len, dir, dir_len,
    // stdio, out)`: starts `program` (the text at `program`), if the
    // grants list it, with `args` (texts: see `texts`), the changes to its
    // environment at `env` (see `spawn`), in `dir` (`dir_len` -1: here),
    // and its input, output and error (`stdio`, two bits each: 0 null, 1
    // inherited, 2 piped, 3 the pipe whose handle is at `out` + 4, + 8 or
    // + 12, taken). Writes the child's handle and its pipes' at `out` (four
    // `u32`s, 0 for a pipe it doesn't have).
    linker.func_wrap(
        m,
        "spawn",
        |mut caller: Caller<'_, HostState>,
         program: i32,
         len: i32,
         args: i32,
         args_len: i32,
         env: i32,
         env_len: i32,
         dir: i32,
         dir_len: i32,
         stdio: i32,
         out: i32|
         -> i32 {
            let text = |caller: &mut Caller<'_, HostState>, at: i32, len: i32| {
                read_bytes(caller, at, len).and_then(|b| String::from_utf8(b).ok())
            };
            let Some(program) = text(&mut caller, program, len) else {
                return EFAULT;
            };
            let Some(args) = read_bytes(&mut caller, args, args_len).and_then(|b| texts(&b)) else {
                return EFAULT;
            };
            let Some(env) = read_bytes(&mut caller, env, env_len) else {
                return EFAULT;
            };
            let dir = if dir_len < 0 {
                None
            } else {
                match text(&mut caller, dir, dir_len) {
                    Some(d) => Some(d),
                    None => return EFAULT,
                }
            };
            // The pipes it's given, after where its handle goes (see
            // `stdio`). (All 16 bytes read, so the handles can be written
            // there once it has started.)
            let Some(words) = read_bytes(&mut caller, out, 16) else {
                return EFAULT;
            };
            let word =
                |i: usize| u32::from_le_bytes([words[i], words[i + 1], words[i + 2], words[i + 3]]);
            let pipes = [word(4), word(8), word(12)];
            let state = caller.data().net.processes.clone();
            let request = Request {
                program,
                args,
                env,
                dir,
                stdio,
                pipes,
            };
            match spawn(&state, request) {
                Ok(handles) if write_u32s(&mut caller, out, &handles) => 0,
                Ok(handles) => {
                    state.forget(handles);
                    EFAULT
                }
                Err(e) => e,
            }
        },
    )?;
    // `wait(child, out)`: waits for the child to end; writes how at `out`
    // (see `status_words`).
    linker.func_wrap(
        m,
        "wait",
        |mut caller: Caller<'_, HostState>, child: i32, out: i32| -> i32 {
            let state = &caller.data().net.processes;
            let waited = match &state.plugin {
                None => with_child(&caller, child, |c| c.wait()),
                Some(p) => match state.get(child) {
                    Some(entry) => wait_within(&entry, p.wait()),
                    None => Err(EBADF),
                },
            };
            match waited {
                Ok(s) if write_u32s(&mut caller, out, &status_words(s)) => 0,
                Ok(_) => EFAULT,
                Err(e) => e,
            }
        },
    )?;
    // `try_wait(child, out)`: whether the child has ended (1, and how, or
    // 0) at `out`, without waiting.
    linker.func_wrap(
        m,
        "try_wait",
        |mut caller: Caller<'_, HostState>, child: i32, out: i32| -> i32 {
            match with_child(&caller, child, |c| c.try_wait()) {
                Ok(s) => {
                    let words = match s {
                        Some(s) => {
                            let [a, b] = status_words(s);
                            [1, a, b]
                        }
                        None => [0, 0, 0],
                    };
                    if write_u32s(&mut caller, out, &words) {
                        0
                    } else {
                        EFAULT
                    }
                }
                Err(e) => e,
            }
        },
    )?;
    // `kill(child)`: stops it (nothing if it has ended).
    linker.func_wrap(
        m,
        "kill",
        |caller: Caller<'_, HostState>, child: i32| -> i32 {
            match kill(&caller.data().net.processes, child) {
                Ok(()) => 0,
                Err(e) => e,
            }
        },
    )?;
    // `self_id()`: the program's own process id (its runner's), which needs
    // no grant.
    linker.func_wrap(m, "self_id", |_: Caller<'_, HostState>| -> u32 {
        std::process::id()
    })?;
    // `id(child, out)`: its process id, at `out`.
    linker.func_wrap(
        m,
        "id",
        |mut caller: Caller<'_, HostState>, child: i32, out: i32| -> i32 {
            match with_child(&caller, child, |c| Ok(c.id())) {
                Ok(id) if write_u32s(&mut caller, out, &[id]) => 0,
                Ok(_) => EFAULT,
                Err(e) => e,
            }
        },
    )?;
    // `read(pipe, buf, len, out)`: reads the child's output or error into
    // `buf`, waiting for some; how much at `out` (0: it ended).
    linker.func_wrap(
        m,
        "read",
        |mut caller: Caller<'_, HostState>, pipe: i32, buf: i32, len: i32, out: i32| -> i32 {
            let state = caller.data().net.processes.clone();
            let read = pipe_read(&state, pipe, (len as u32 as usize).min(64 << 10));
            match read {
                Ok(bytes)
                    if write_bytes(&mut caller, buf, &bytes)
                        && write_u32s(&mut caller, out, &[bytes.len() as u32]) =>
                {
                    0
                }
                Ok(_) => EFAULT,
                Err(e) => e,
            }
        },
    )?;
    // `write(pipe, buf, len, out)`: writes `buf` to the child's input; how
    // much at `out`.
    linker.func_wrap(
        m,
        "write",
        |mut caller: Caller<'_, HostState>, pipe: i32, buf: i32, len: i32, out: i32| -> i32 {
            let Some(bytes) = read_bytes(&mut caller, buf, len) else {
                return EFAULT;
            };
            let state = caller.data().net.processes.clone();
            match pipe_write(&state, pipe, bytes) {
                Ok(n) if write_u32s(&mut caller, out, &[n as u32]) => 0,
                Ok(_) => EFAULT,
                Err(e) => e,
            }
        },
    )?;
    // `close(handle)`: closes a pipe (the child's input ends), or lets a
    // child go (it goes on running, as in Rust).
    linker.func_wrap(
        m,
        "close",
        |caller: Caller<'_, HostState>, handle: i32| -> i32 {
            if caller.data().net.processes.close(handle) {
                0
            } else {
                EBADF
            }
        },
    )?;
    // `wait_output(child, out, err, result)`: reads the pipes `out` and
    // `err` (0 for none) to their ends, at once, then waits for the child.
    // Writes how it ended and how much each held at `result` (four
    // `u32`s); `take` then gives each. More than the program's memory, with
    // what earlier calls read and the program hasn't taken, stops the
    // child (ENOMEM).
    linker.func_wrap(
        m,
        "wait_output",
        |mut caller: Caller<'_, HostState>, child: i32, out: i32, err: i32, result: i32| -> i32 {
            let state = caller.data().net.processes.clone();
            match wait_output(&state, child, out, err) {
                Ok(([a, b], o, e))
                    if write_u32s(&mut caller, result, &[a, b, o as u32, e as u32]) =>
                {
                    0
                }
                Ok(_) => EFAULT,
                Err(e) => e,
            }
        },
    )?;
    // `take(handle, buf)`: copies what `wait_output` read from a pipe into
    // `buf` (as long as it said), and closes it.
    linker.func_wrap(
        m,
        "take",
        |mut caller: Caller<'_, HostState>, handle: i32, buf: i32| -> i32 {
            let state = caller.data().net.processes.clone();
            if !state
                .get(handle)
                .is_some_and(|e| matches!(*e, Entry::Read(_)))
            {
                return EBADF;
            }
            let Some(entry) = state.table().remove(handle) else {
                return EBADF;
            };
            let Entry::Read(bytes) = &*entry else {
                return EBADF;
            };
            if write_bytes(&mut caller, buf, &bytes.bytes) {
                0
            } else {
                EFAULT
            }
        },
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DirGrant, OsGrants, ProcessGrant};

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("oxeon-process-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data/sub")).unwrap();
        std::fs::create_dir_all(dir.join("tools")).unwrap();
        std::fs::write(dir.join("tools/build.sh"), "").unwrap();
        dir
    }

    fn grants(dirs: &[(&Path, &str, bool)], process: &[(&str, Option<PathBuf>)]) -> OsGrants {
        OsGrants {
            dirs: dirs
                .iter()
                .map(|(h, g, w)| DirGrant {
                    host: h.to_path_buf(),
                    guest: g.to_string(),
                    write: *w,
                })
                .collect(),
            process: process
                .iter()
                .map(|(n, p)| ProcessGrant {
                    name: n.to_string(),
                    path: p.clone(),
                })
                .collect(),
            ..Default::default()
        }
    }

    /// `current_dir` stays in the program's directories: no absolute path,
    /// no empty part, no link out.
    #[test]
    fn current_dir_is_confined() {
        let dir = temp("dir");
        let real_dir = std::fs::canonicalize(&dir).unwrap();
        for guest in [".", "data"] {
            let host = if guest == "." {
                dir.clone()
            } else {
                dir.join("data")
            };
            let state =
                ProcessState::new(&grants(&[(&host, guest, true)], &[]), Vec::new(), 1 << 20);
            for bad in ["/etc", "./../tools", "data/../tools", "/"] {
                assert_eq!(host_dir(&state, bad), Err(DENIED_DIR), "{guest}: {bad}");
            }
            // `data//etc` is `data/etc`, as Rust reads it: under `data`, not
            // `/etc`.
            let inside = if guest == "." {
                Err(ENOENT)
            } else {
                Err(DENIED_DIR)
            };
            assert_eq!(host_dir(&state, "data//etc"), inside, "{guest}");
            let sub = if guest == "." {
                "data/sub"
            } else {
                "data/sub/"
            };
            assert_eq!(
                host_dir(&state, sub),
                Ok(real_dir.join("data/sub")),
                "{guest}"
            );
            assert_eq!(host_dir(&state, &format!("{sub}/none")), Err(ENOENT));
        }
        #[cfg(unix)]
        {
            let state = ProcessState::new(
                &grants(&[(&dir.join("data"), "data", true)], &[]),
                Vec::new(),
                1 << 20,
            );
            std::os::unix::fs::symlink(dir.join("tools"), dir.join("data/out")).unwrap();
            std::os::unix::fs::symlink(dir.join("data/sub"), dir.join("data/in")).unwrap();
            assert_eq!(host_dir(&state, "data/out"), Err(DENIED_DIR));
            assert_eq!(host_dir(&state, "data/in"), Ok(real_dir.join("data/sub")));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A program granted by path in (or through) a folder the program may
    /// write is refused with it; elsewhere, or with the folder read-only,
    /// it isn't.
    #[test]
    fn a_path_grant_in_a_writable_folder_is_refused() {
        let dir = temp("grant");
        let tool = Some(dir.join("tools/build.sh"));
        let not_yet = Some(dir.join("data/new/tool"));
        let fine = [
            grants(&[(&dir, ".", false)], &[("./tools/build.sh", tool.clone())]),
            grants(
                &[(&dir.join("data"), "data", true)],
                &[("./tools/build.sh", tool.clone())],
            ),
            grants(&[(&dir, ".", true)], &[]),
        ];
        for g in &fine {
            assert!(resolve_grants(g).is_ok(), "{g:?}");
        }
        let refused = [
            grants(&[(&dir, ".", true)], &[("./tools/build.sh", tool.clone())]),
            grants(
                &[(&dir.join("tools"), "tools", true)],
                &[("./tools/build.sh", tool.clone())],
            ),
            grants(
                &[(&dir.join("data"), "data", true)],
                &[("./data/new/tool", not_yet)],
            ),
        ];
        for g in &refused {
            let err = resolve_grants(g).unwrap_err();
            assert!(
                err.contains("in `process` lies in `")
                    && err.contains("which `fs` lets the program write"),
                "{err}"
            );
        }
        #[cfg(unix)]
        {
            // Through a link in a writable folder, to a tool outside it: the
            // program could change the link.
            std::os::unix::fs::symlink(dir.join("tools"), dir.join("data/link")).unwrap();
            let g = grants(
                &[(&dir.join("data"), "data", true)],
                &[("./data/link/build.sh", Some(dir.join("data/link/build.sh")))],
            );
            assert!(resolve_grants(&g).is_err());
            // A link outside to a tool in a writable folder.
            std::os::unix::fs::symlink(dir.join("data"), dir.join("tools/to-data")).unwrap();
            let g = grants(
                &[(&dir.join("data"), "data", true)],
                &[("./tools/to-data/x", Some(dir.join("tools/to-data/x")))],
            );
            assert!(resolve_grants(&g).is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A folder of the children's `PATH` that the program may write is
    /// refused with any `process` grant.
    #[test]
    fn a_writable_path_folder_is_refused() {
        let folder = oxeon_host::child::child_path_dirs().pop().unwrap();
        // (A name not on the host's `PATH`: one that is, in that folder,
        // would be refused for itself.)
        let tool = "oxeon-no-such-tool";
        let g = grants(&[(&folder, "bin", true)], &[(tool, None)]);
        let err = resolve_grants(&g).unwrap_err();
        assert!(
            err.contains("where `process` finds commands by name"),
            "{err}"
        );
        let g = grants(&[(&folder, "bin", false)], &[(tool, None)]);
        assert!(resolve_grants(&g).is_ok());
    }

    /// Output held for the program and not taken counts against its
    /// memory, all of it together; what's dropped is given back.
    #[test]
    fn held_output_is_bounded() {
        let room = Arc::new(AtomicUsize::new(10));
        let mut a = Held {
            bytes: Vec::new(),
            room: room.clone(),
        };
        let mut b = Held {
            bytes: Vec::new(),
            room: room.clone(),
        };
        assert!(a.extend(&[0; 6]));
        assert!(!b.extend(&[0; 6]));
        assert!(b.extend(&[0; 4]));
        assert!(!a.extend(&[0; 1]));
        drop(a);
        assert_eq!(room.load(Ordering::Relaxed), 6);
        drop(b);
        assert_eq!(room.load(Ordering::Relaxed), 10);
    }

    /// A plugin's grants for `dir`, running `sh` and `sleep` (on Windows
    /// `cmd`), waiting at most `wait`.
    #[cfg(any(unix, windows))]
    fn plugin_state(dir: &Path, wait: Duration) -> ProcessState {
        let mut g = grants(&[], &[]);
        g.plugin = Some(crate::PluginBounds {
            wait,
            call_wait: Duration::from_secs(30),
            dir: dir.to_path_buf(),
            reserved_ports: Vec::new(),
            ports: None,
        });
        let names: &[&str] = if cfg!(windows) {
            &["cmd"]
        } else {
            &["sh", "sleep"]
        };
        let found = names
            .iter()
            .map(|n| ProcessGrant {
                name: n.to_string(),
                path: on_path(n),
            })
            .collect();
        ProcessState::new(&g, found, 1 << 20)
    }

    #[cfg(any(unix, windows))]
    fn start(state: &ProcessState, program: &str, args: &[&str], stdio: i32) -> [u32; 4] {
        spawn(
            state,
            Request {
                program: program.to_owned(),
                args: args.iter().map(|a| a.to_string()).collect(),
                env: Vec::new(),
                dir: None,
                stdio,
                pipes: [0; 3],
            },
        )
        .unwrap()
    }

    /// A child the program can't be told of (`spawn`'s handles not
    /// written) is stopped and counted until it's reaped, its pipes
    /// closed; one closed while another thread waits for it stays counted
    /// too. Neither escapes `MAX_CHILDREN` or, for a plugin, the kill at
    /// unload.
    #[cfg(unix)]
    #[test]
    fn children_let_go_of_stay_counted_until_reaped() {
        let dir = std::fs::canonicalize(temp("let-go")).unwrap();
        let state = plugin_state(&dir, Duration::from_secs(20));
        let children = || state.children.detached.lock().unwrap().len();
        // Output piped (2 << 2).
        let handles = start(&state, "sleep", &["30"], 2 << 2);
        state.forget(handles);
        assert!(state.get(handles[0] as i32).is_none());
        assert!(state.get(handles[2] as i32).is_none());
        assert_eq!(state.table().len(), 0);
        // Killed: it ends, and is reaped once `room` looks.
        let deadline = Instant::now() + Duration::from_secs(10);
        while {
            let _ = state.room();
            children() > 0
        } {
            assert!(Instant::now() < deadline, "the forgotten child still runs");
            std::thread::sleep(Duration::from_millis(20));
        }
        // A program's child closed while another of its threads holds it
        // (as `wait` does, under the child's lock).
        let program = ProcessState::new(
            &grants(&[], &[]),
            vec![ProcessGrant {
                name: "sleep".to_owned(),
                path: on_path("sleep"),
            }],
            1 << 20,
        );
        let [child, ..] = start(&program, "sleep", &["30"], 0);
        let entry = program.get(child as i32).unwrap();
        let Entry::Child(c) = &*entry else {
            panic!("not a child")
        };
        let mut held = c.lock().unwrap();
        let closing = program.clone();
        std::thread::spawn(move || assert!(closing.close(child as i32)))
            .join()
            .unwrap();
        assert_eq!(
            program.children.detached.lock().unwrap().len(),
            1,
            "a closed child another thread waits for isn't counted"
        );
        let _ = held.kill();
        let _ = held.wait();
        drop(held);
        let _ = program.room();
        assert_eq!(program.children.detached.lock().unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A plugin's children and pipes together are capped: no child starts
    /// without room for its handle and its three pipes'.
    #[cfg(unix)]
    #[test]
    fn a_plugins_handles_are_capped() {
        let dir = std::fs::canonicalize(temp("handles-cap")).unwrap();
        let state = plugin_state(&dir, Duration::from_secs(20));
        let held = |state: &ProcessState| {
            Entry::Read(Held {
                bytes: Vec::new(),
                room: state.room_held.clone(),
            })
        };
        let max = crate::handles::PLUGIN_MAX_HANDLES;
        let hs: Vec<u32> = (0..max - 4).map(|_| state.add(held(&state))).collect();
        assert!(state.room());
        let extra = state.add(held(&state));
        assert!(!state.room());
        let request = Request {
            program: "sleep".to_owned(),
            args: vec!["30".to_owned()],
            env: Vec::new(),
            dir: None,
            stdio: 0,
            pipes: [0; 3],
        };
        assert_eq!(spawn(&state, request).err(), Some(EAGAIN));
        // A closed handle's slot is given out again.
        assert!(state.close(extra as i32));
        assert!(state.room());
        assert_eq!(state.add(held(&state)), extra);
        assert_eq!(hs.len() + 1, state.table().len());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A pipe given to a child (3) is copied, its handle still the
    /// program's; `wait_output` failing closes the pipes it was given (the
    /// library doesn't close them again), and nothing else.
    #[cfg(unix)]
    #[test]
    fn given_pipes_are_kept_and_failed_waits_close_theirs() {
        let dir = std::fs::canonicalize(temp("given-pipes")).unwrap();
        let state = plugin_state(&dir, Duration::from_secs(20));
        let [first, _, out, _] = start(&state, "sh", &["-c", "echo hi"], 2 << 2);
        let request = || Request {
            program: "sh".to_owned(),
            args: vec!["-c".to_owned(), "cat".to_owned()],
            env: Vec::new(),
            dir: None,
            stdio: 3 | (2 << 2),
            pipes: [out, 0, 0],
        };
        let [one, _, one_out, _] = spawn(&state, request()).unwrap();
        assert!(matches!(
            state.get(out as i32).as_deref(),
            Some(Entry::Stdout(_))
        ));
        let [two, _, two_out, _] = spawn(&state, request()).unwrap();
        assert!(![one_out, two, two_out].contains(&out));
        // `err` isn't a pipe (a child): both closed, the child kept.
        let open = state.table().len();
        assert_eq!(
            wait_output(&state, one as i32, out as i32, first as i32),
            Err(EBADF)
        );
        assert!(state.get(out as i32).is_none());
        assert!(state.get(first as i32).is_some());
        assert_eq!(state.table().len(), open - 1);
        let read = |child: u32, pipe: u32| {
            let (_, len, _) = wait_output(&state, child as i32, pipe as i32, 0).unwrap();
            let Some(entry) = state.get(pipe as i32) else {
                panic!("no output held")
            };
            let Entry::Read(held) = &*entry else {
                panic!("not read")
            };
            String::from_utf8_lossy(&held.bytes[..len]).into_owned()
        };
        assert_eq!(read(one, one_out) + &read(two, two_out), "hi\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A plugin's child starts in the plugin's folder, with no input of
    /// the editor's (even asked to inherit it) and `GIT_TERMINAL_PROMPT=0`.
    #[cfg(unix)]
    #[test]
    fn a_plugins_child_starts_in_its_folder_without_input() {
        let dir = std::fs::canonicalize(temp("plugin-child")).unwrap();
        let state = plugin_state(&dir, Duration::from_secs(20));
        // Input inherited (1), output piped (2 << 2).
        let [child, _, out, _] = start(
            &state,
            "sh",
            &["-c", "pwd; echo \"$GIT_TERMINAL_PROMPT\"; cat; echo end"],
            1 | (2 << 2),
        );
        let (status, len, _) = wait_output(&state, child as i32, out as i32, 0).unwrap();
        assert_eq!(status, [0, 0]);
        let Some(entry) = state.get(out as i32) else {
            panic!("no output held")
        };
        let Entry::Read(held) = &*entry else {
            panic!("not read")
        };
        let text = String::from_utf8_lossy(&held.bytes[..len]).into_owned();
        assert_eq!(text, format!("{}\n0\nend\n", dir.display()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A plugin's child never writes to the editor's output or error
    /// (headless, its output carries the editor's answers): asked to
    /// inherit them, it gets none, as with its input.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_plugins_child_never_inherits_the_editors_output() {
        let dir = std::fs::canonicalize(temp("plugin-output")).unwrap();
        let state = plugin_state(&dir, Duration::from_secs(20));
        // Output inherited (1 << 2), error inherited (1 << 4).
        let [child, ..] = start(
            &state,
            "sh",
            &[
                "-c",
                // Read before redirecting: a shell may apply a command's
                // redirection to itself first (dash does).
                "o=$(readlink /proc/$$/fd/1); e=$(readlink /proc/$$/fd/2); \\
                 printf '%s\\n%s\\n' \"$o\" \"$e\" > where",
            ],
            (1 << 2) | (1 << 4),
        );
        let entry = state.get(child as i32).unwrap();
        assert!(
            wait_within(&entry, Duration::from_secs(20))
                .unwrap()
                .success()
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("where")).unwrap(),
            "/dev/null\n/dev/null\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A plugin's child is stopped with what it started: past the bound,
    /// or killed, its whole process group goes, so no grandchild keeps a
    /// pipe the plugin waits on open (nor runs on); the wait ends at the
    /// bound either way.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_plugins_child_is_killed_with_its_children() {
        let dir = std::fs::canonicalize(temp("plugin-tree")).unwrap();
        let wait = Duration::from_millis(300);
        let state = plugin_state(&dir, wait);
        let pid = |file: &str| -> u32 {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if let Ok(text) = std::fs::read_to_string(dir.join(file))
                    && let Ok(pid) = text.trim().parse()
                {
                    return pid;
                }
                assert!(Instant::now() < deadline, "no {file}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        // Gone, or ended and not yet reaped by whoever adopted it.
        let gone = |pid: u32| {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                    Err(_) => return,
                    Ok(stat)
                        if stat
                            .rsplit_once(") ")
                            .is_some_and(|(_, s)| s.starts_with('Z')) =>
                    {
                        return;
                    }
                    Ok(_) => {}
                }
                assert!(Instant::now() < deadline, "{pid} still runs");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        // `wait_output`, the grandchild holding the output.
        let began = Instant::now();
        let [child, _, out, _] = start(
            &state,
            "sh",
            &["-c", "sleep 30 & echo $! > one; wait"],
            2 << 2,
        );
        assert_eq!(
            wait_output(&state, child as i32, out as i32, 0),
            Err(ETIMEDOUT)
        );
        assert!(began.elapsed() < Duration::from_secs(5));
        gone(pid("one"));
        // Reading its output.
        let began = Instant::now();
        let [_, _, out, _] = start(
            &state,
            "sh",
            &["-c", "sleep 30 & echo $! > two; exec sleep 30"],
            2 << 2,
        );
        assert_eq!(pipe_read(&state, out as i32, 16), Err(ETIMEDOUT));
        assert!(began.elapsed() < Duration::from_secs(5));
        gone(pid("two"));
        // Killed by the plugin.
        let [child, ..] = start(&state, "sh", &["-c", "sleep 30 & echo $! > three; wait"], 0);
        let grandchild = pid("three");
        assert_eq!(kill(&state, child as i32), Ok(()));
        gone(grandchild);
        // Its handle closed before it was waited for.
        let [child, ..] = start(
            &state,
            "sh",
            &["-c", "echo $$ > four-sh; sleep 30 & echo $! > four; wait"],
            0,
        );
        let (sh, grandchild) = (pid("four-sh"), pid("four"));
        assert!(state.close(child as i32));
        gone(sh);
        gone(grandchild);
        // The plugin's state dropped (unloaded, reloaded, the editor
        // ending), its handle still open.
        start(
            &state,
            "sh",
            &["-c", "echo $$ > five-sh; sleep 30 & echo $! > five; wait"],
            0,
        );
        let (sh, grandchild) = (pid("five-sh"), pid("five"));
        drop(state);
        gone(sh);
        gone(grandchild);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// On Windows a plugin's child is stopped with what it started, its
    /// job ended (as `a_plugins_child_is_killed_with_its_children` on
    /// Linux): past the bound, killed, closed or dropped, `cmd` goes with
    /// the `ping` it runs, and no wait outlasts the bound by much.
    #[cfg(windows)]
    #[test]
    fn a_plugins_child_is_killed_with_its_job() {
        use std::os::windows::io::OwnedHandle;
        let dir = temp("plugin-job");
        let wait = Duration::from_millis(300);
        let state = plugin_state(&dir, wait);
        let ping = ["/c", "ping", "-n", "30", "127.0.0.1"];
        // The child `cmd`, and the `ping` it started (waited for).
        let both = |state: &ProcessState, child: u32| -> [OwnedHandle; 2] {
            let pid = {
                let entry = state.get(child as i32).unwrap();
                let Entry::Child(c) = &*entry else { panic!() };
                c.lock().unwrap().id()
            };
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if let Some(ping) = job::probe::children_named(pid, "ping.exe")
                    .into_iter()
                    .find_map(job::probe::open)
                {
                    return [job::probe::open(pid).expect("cmd ended"), ping];
                }
                assert!(Instant::now() < deadline, "no ping");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let gone = |what: &str, process: &OwnedHandle| {
            assert!(
                job::probe::ended_within(process, Duration::from_secs(10)),
                "{what} still runs"
            );
        };
        // `wait_output`, the grandchild holding the output.
        let [child, _, out, _] = start(&state, "cmd", &ping, 2 << 2);
        let [_, grandchild] = both(&state, child);
        let began = Instant::now();
        assert_eq!(
            wait_output(&state, child as i32, out as i32, 0),
            Err(ETIMEDOUT)
        );
        assert!(began.elapsed() < Duration::from_secs(5));
        gone("wait_output's ping", &grandchild);
        // Reading its output.
        let [child, _, out, _] = start(&state, "cmd", &ping, 2 << 2);
        let [cmd, grandchild] = both(&state, child);
        // (`ping` writes at once, then once a second: reads until one
        // finds nothing within the bound.)
        let began = Instant::now();
        loop {
            match pipe_read(&state, out as i32, 4096) {
                Ok(_) => assert!(began.elapsed() < Duration::from_secs(10)),
                Err(e) => {
                    assert_eq!(e, ETIMEDOUT);
                    break;
                }
            }
        }
        gone("read's cmd", &cmd);
        gone("read's ping", &grandchild);
        // Killed by the plugin.
        let [child, ..] = start(&state, "cmd", &ping, 0);
        let [cmd, grandchild] = both(&state, child);
        assert_eq!(kill(&state, child as i32), Ok(()));
        gone("killed cmd", &cmd);
        gone("killed ping", &grandchild);
        // Its handle closed before it was waited for.
        let [child, ..] = start(&state, "cmd", &ping, 0);
        let [cmd, grandchild] = both(&state, child);
        assert!(state.close(child as i32));
        gone("closed cmd", &cmd);
        gone("closed ping", &grandchild);
        // Waited for, the grandchild left running: it goes when the
        // handle is closed.
        let [child, ..] = start(
            &state,
            "cmd",
            &["/c", "start", "/b", "ping", "-n", "30", "127.0.0.1"],
            0,
        );
        let [_, grandchild] = both(&state, child);
        let entry = state.get(child as i32).unwrap();
        assert!(
            wait_within(&entry, Duration::from_secs(10))
                .unwrap()
                .success()
        );
        drop(entry);
        assert!(!job::probe::ended_within(&grandchild, Duration::ZERO));
        assert!(state.close(child as i32));
        gone("waited for cmd's ping", &grandchild);
        // The plugin's state dropped (unloaded, reloaded, the editor
        // ending), its handle still open.
        let [child, ..] = start(&state, "cmd", &ping, 0);
        let [cmd, grandchild] = both(&state, child);
        drop(state);
        gone("dropped cmd", &cmd);
        gone("dropped ping", &grandchild);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// On Windows a job's processes end when its handle closes, however
    /// it closes (the editor crashing too): what `KILL_ON_JOB_CLOSE`
    /// does, without `TerminateJobObject`.
    #[cfg(windows)]
    #[test]
    fn a_jobs_processes_end_when_it_closes() {
        use std::os::windows::process::CommandExt;
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "ping", "-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .creation_flags(job::START_SUSPENDED)
            .spawn()
            .unwrap();
        let job = job::confine(&child).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let ping = loop {
            if let Some(ping) = job::probe::children_named(child.id(), "ping.exe")
                .into_iter()
                .find_map(job::probe::open)
            {
                break ping;
            }
            assert!(Instant::now() < deadline, "no ping");
            std::thread::sleep(Duration::from_millis(10));
        };
        let cmd = job::probe::open(child.id()).unwrap();
        drop(job);
        // (Killed so, they end with status 0: ended is what's checked.)
        assert!(job::probe::ended_within(&ping, Duration::from_secs(10)));
        assert!(job::probe::ended_within(&cmd, Duration::from_secs(10)));
        let _ = child.wait();
    }

    /// Holds back [`reap_later`]'s threads while a test holds it.
    #[cfg(unix)]
    pub(super) static REAP_HELD: Mutex<()> = Mutex::new(());

    /// A plugin's wait for a child ends with its call: no later than the
    /// call's time limit, though its bound is longer.
    #[cfg(unix)]
    #[test]
    fn a_plugins_wait_ends_with_its_call() {
        let dir = temp("plugin-call-limit");
        let state = plugin_state(&dir, Duration::from_secs(20));
        let plugin = state.plugin.clone().unwrap();
        let [child, ..] = start(&state, "sleep", &["30"], 0);
        let entry = state.get(child as i32).unwrap();
        plugin.call_starts(Some(Duration::from_millis(200)));
        let began = Instant::now();
        assert_eq!(wait_within(&entry, plugin.wait()), Err(ETIMEDOUT));
        let took = began.elapsed();
        assert!(took < Duration::from_secs(2), "{took:?}");
        // A wait past the call's end still gets a moment, not none.
        assert_eq!(plugin.wait(), Duration::from_millis(1));
        // Without a time limit, the bound.
        plugin.call_starts(None);
        assert_eq!(plugin.wait(), Duration::from_secs(20));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A plugin's children left running when it goes are killed at once,
    /// and reaped on a thread of their own: dropping them never waits for
    /// one to end.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_plugins_children_are_reaped_off_the_dropping_thread() {
        let dir = temp("plugin-reap");
        let state = plugin_state(&dir, Duration::from_secs(20));
        let [child, ..] = start(&state, "sleep", &["30"], 0);
        let pid = {
            let entry = state.get(child as i32).unwrap();
            let Entry::Child(c) = &*entry else { panic!() };
            c.lock().unwrap().id()
        };
        let stat = || std::fs::read_to_string(format!("/proc/{pid}/stat")).ok();
        let zombie = |stat: &str| {
            stat.rsplit_once(") ")
                .is_some_and(|(_, s)| s.starts_with('Z'))
        };
        let held = REAP_HELD.lock().unwrap();
        drop(state);
        // Killed, and not reaped while the reaper is held.
        let deadline = Instant::now() + Duration::from_secs(10);
        while !stat().is_some_and(|s| zombie(&s)) {
            assert!(
                Instant::now() < deadline,
                "{pid} isn't a zombie: {:?}",
                stat()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(held);
        let deadline = Instant::now() + Duration::from_secs(10);
        while stat().is_some() {
            assert!(
                Instant::now() < deadline,
                "{pid} isn't reaped: {:?}",
                stat()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A plugin's wait for a child, its output or its input lasts no
    /// longer than its bound: TimedOut, and the child killed.
    #[cfg(unix)]
    #[test]
    fn a_plugins_waits_for_a_child_are_bounded() {
        let dir = temp("plugin-wait");
        let wait = Duration::from_millis(300);
        let state = plugin_state(&dir, wait);
        let killed = |child: u32| {
            let entry = state.get(child as i32).unwrap();
            let Entry::Child(c) = &*entry else { panic!() };
            let ended = c.lock().unwrap().try_wait().unwrap();
            assert!(ended.is_some(), "the child still runs");
        };
        // `wait`.
        let began = Instant::now();
        let [child, ..] = start(&state, "sleep", &["30"], 0);
        let entry = state.get(child as i32).unwrap();
        assert_eq!(wait_within(&entry, wait), Err(ETIMEDOUT));
        killed(child);
        // `wait_output`.
        let [child, _, out, _] = start(&state, "sleep", &["30"], 2 << 2);
        assert_eq!(
            wait_output(&state, child as i32, out as i32, 0),
            Err(ETIMEDOUT)
        );
        killed(child);
        // Reading its output.
        let [child, _, out, _] = start(&state, "sleep", &["30"], 2 << 2);
        assert_eq!(pipe_read(&state, out as i32, 16), Err(ETIMEDOUT));
        std::thread::sleep(Duration::from_millis(100));
        killed(child);
        // Writing its input, which it never reads: the pipe fills.
        let [child, input, ..] = start(&state, "sleep", &["30"], 2);
        let mut timed_out = false;
        for _ in 0..64 {
            match pipe_write(&state, input as i32, vec![0; 64 << 10]) {
                Ok(_) => {}
                Err(e) => {
                    assert_eq!(e, ETIMEDOUT);
                    timed_out = true;
                    break;
                }
            }
        }
        assert!(timed_out);
        std::thread::sleep(Duration::from_millis(100));
        killed(child);
        assert!(
            began.elapsed() < Duration::from_secs(20),
            "{:?}",
            began.elapsed()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
