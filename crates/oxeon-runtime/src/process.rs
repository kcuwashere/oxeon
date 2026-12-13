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
//! input) lasts at most the bound, past which the call fails with
//! `TimedOut` and the child is killed; a child starts in the plugin's
//! folder unless told otherwise, with no input of the editor's, and git
//! never prompts (`GIT_TERMINAL_PROMPT=0`).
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
    /// By handle, less one: `None` once closed.
    table: Arc<Mutex<Vec<Option<Arc<Entry>>>>>,
    /// Children the program let go of that may still be running: they
    /// count against [`MAX_CHILDREN`] until they end.
    detached: Arc<Mutex<Vec<Child>>>,
    /// An editor plugin's bounds (`None` for a program).
    plugin: Option<Arc<crate::PluginBounds>>,
    /// For a plugin, the child each pipe's handle came from: killed when
    /// a wait on the pipe outlasts the bound.
    owners: Arc<Mutex<std::collections::HashMap<u32, Weak<Entry>>>>,
}

/// How many children a program may have at once, running or not yet
/// waited for: enough for a parallel build, not enough to fill the
/// machine. One more is `WouldBlock`, as when the system refuses one.
const MAX_CHILDREN: usize = 256;

/// What a handle is: a child, one of its pipes, or what `wait_output`
/// read from one, waiting to be taken.
enum Entry {
    Child(Mutex<Child>),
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
            table: Arc::default(),
            detached: Arc::default(),
            plugin: grants.plugin.clone().map(Arc::new),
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
            let _ = c.lock().unwrap_or_else(|e| e.into_inner()).kill();
        }
    }

    /// Whether the program may start another child: it has fewer than
    /// [`MAX_CHILDREN`], counting those it let go of that still run (the
    /// ones that have ended are reaped here).
    fn room(&self) -> bool {
        let mut detached = self.detached.lock().unwrap_or_else(|e| e.into_inner());
        detached.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
        let held = self
            .table()
            .iter()
            .flatten()
            .filter(|e| matches!(***e, Entry::Child(_)))
            .count();
        held + detached.len() < MAX_CHILDREN
    }

    /// Closes `handle`; a child goes on running, watched until it ends.
    fn close(&self, handle: i32) -> bool {
        let Some(entry) = self.take(handle) else {
            return false;
        };
        if let Ok(Entry::Child(child)) = Arc::try_unwrap(entry) {
            let mut child = child.into_inner().unwrap_or_else(|e| e.into_inner());
            if matches!(child.try_wait(), Ok(None)) {
                self.detached
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(child);
            }
        }
        true
    }

    fn table(&self) -> std::sync::MutexGuard<'_, Vec<Option<Arc<Entry>>>> {
        self.table.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn add(&self, entry: Entry) -> u32 {
        let mut table = self.table();
        table.push(Some(Arc::new(entry)));
        table.len() as u32
    }

    fn get(&self, handle: i32) -> Option<Arc<Entry>> {
        let i = (handle as u32 as usize).checked_sub(1)?;
        self.table().get(i)?.clone()
    }

    /// Takes `handle` out of the table.
    fn take(&self, handle: i32) -> Option<Arc<Entry>> {
        let i = (handle as u32 as usize).checked_sub(1)?;
        self.table().get_mut(i)?.take()
    }

    fn put(&self, handle: i32, entry: Entry) {
        let i = handle as u32 as usize - 1;
        if let Some(slot) = self.table().get_mut(i) {
            *slot = Some(Arc::new(entry));
        }
    }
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
/// gives it `pipe`, one of another child's (`a | b`), which it takes.
fn stdio(state: &ProcessState, code: i32, granted: bool, pipe: u32) -> Result<Stdio, i32> {
    Ok(match code {
        1 if granted => Stdio::inherit(),
        2 => Stdio::piped(),
        3 => {
            let entry = state.take(pipe as i32).ok_or(EBADF)?;
            // (Not while another thread of the program reads from it.)
            match Arc::try_unwrap(entry) {
                Ok(Entry::Stdout(p)) => {
                    Stdio::from(p.into_inner().unwrap_or_else(|e| e.into_inner()))
                }
                Ok(Entry::Stderr(p)) => {
                    Stdio::from(p.into_inner().unwrap_or_else(|e| e.into_inner()))
                }
                Ok(Entry::Stdin(p)) => {
                    Stdio::from(p.into_inner().unwrap_or_else(|e| e.into_inner()))
                }
                Ok(other) => {
                    state.put(pipe as i32, other);
                    return Err(EBADF);
                }
                Err(entry) => {
                    state.table()[pipe as usize - 1] = Some(entry);
                    return Err(EBADF);
                }
            }
        }
        _ => Stdio::null(),
    })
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
            command.current_dir(&p.dir);
        }
        (None, None) => {}
    }
    let code = request.stdio;
    let [p_in, p_out, p_err] = request.pipes;
    // (A plugin has no input of its own to share: its child's is null,
    // unless piped.)
    let stdin_granted = state.stdin && state.plugin.is_none();
    command.stdin(stdio(state, code & 3, stdin_granted, p_in)?);
    command.stdout(stdio(state, (code >> 2) & 3, true, p_out)?);
    command.stderr(stdio(state, (code >> 4) & 3, true, p_err)?);
    let mut child = command.spawn().map_err(|e| errno(&e))?;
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
    let handle = state.add(Entry::Child(Mutex::new(child)));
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
        match state.take(h) {
            Some(e) if matches!(*e, Entry::Stdout(_) | Entry::Stderr(_)) => Ok(Some(e)),
            _ => Err(EBADF),
        }
    };
    let (out_pipe, err_pipe) = (pipe(out)?, pipe(err)?);
    let ((out_bytes, out_fits), (err_bytes, err_fits)) = match &state.plugin {
        None => read_pipes(state, out_pipe, err_pipe),
        Some(p) => {
            let deadline = Instant::now() + p.wait;
            let reading = state.clone();
            match within(p.wait, move || read_pipes(&reading, out_pipe, err_pipe)) {
                Ok(read) => {
                    let entry = state.get(child).ok_or(EBADF)?;
                    let left = deadline.saturating_duration_since(Instant::now());
                    let status = wait_within(&entry, left)?;
                    return finish_output(state, out, err, status, read);
                }
                Err(e) => {
                    // The child outlasted the bound: stopped, and reaped.
                    if let Some(entry) = state.get(child)
                        && let Entry::Child(c) = &*entry
                    {
                        let mut c = c.lock().unwrap_or_else(|e| e.into_inner());
                        let _ = c.kill();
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
        state.put(out, Entry::Read(out_bytes));
    }
    if err != 0 {
        state.put(err, Entry::Read(err_bytes));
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

/// Runs `f` on a thread of its own, waiting for it at most `wait`: its
/// value, or ETIMEDOUT (the thread is left to end on its own). For a
/// plugin's calls that would block (on a child's pipe), which the host
/// can't otherwise stop.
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
                let _ = c.kill();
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
    match &state.plugin {
        None => read_from(&entry),
        Some(p) => within(p.wait, move || read_from(&entry)).unwrap_or_else(|e| {
            state.kill_owner(pipe);
            Err(e)
        }),
    }
}

/// Writes `bytes` to the child's input `pipe`: how much it took. For a
/// plugin, a child that takes none within its bound is killed (which
/// ends the write) and ETIMEDOUT returned.
fn pipe_write(state: &ProcessState, pipe: i32, bytes: Vec<u8>) -> Result<usize, i32> {
    let entry = state.get(pipe).ok_or(EBADF)?;
    if !matches!(&*entry, Entry::Stdin(_)) {
        return Err(EBADF);
    }
    let write_to = move |entry: &Entry| match entry {
        Entry::Stdin(p) => p
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .write(&bytes)
            .map_err(|e| errno(&e)),
        _ => Err(EBADF),
    };
    match &state.plugin {
        None => write_to(&entry),
        Some(p) => within(p.wait, move || write_to(&entry)).unwrap_or_else(|e| {
            state.kill_owner(pipe);
            Err(e)
        }),
    }
}

/// The functions, added to a program's linker.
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
            // `stdio`).
            let Some(words) = read_bytes(&mut caller, out.wrapping_add(4), 12) else {
                return EFAULT;
            };
            let word =
                |i: usize| u32::from_le_bytes([words[i], words[i + 1], words[i + 2], words[i + 3]]);
            let pipes = [word(0), word(4), word(8)];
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
                    // The program can't hear of it: let it go.
                    for h in handles {
                        state.take(h as i32);
                    }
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
                    Some(entry) => wait_within(&entry, p.wait),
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
            match with_child(&caller, child, |c| c.kill()) {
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
            let Some(entry) = state.take(handle) else {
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

    /// A plugin's grants for `dir`, running `sh` and `sleep`, waiting at
    /// most `wait`.
    #[cfg(unix)]
    fn plugin_state(dir: &Path, wait: Duration) -> ProcessState {
        let mut g = grants(&[], &[]);
        g.plugin = Some(crate::PluginBounds {
            wait,
            dir: dir.to_path_buf(),
            reserved_ports: Vec::new(),
        });
        let found = ["sh", "sleep"]
            .iter()
            .map(|n| ProcessGrant {
                name: n.to_string(),
                path: on_path(n),
            })
            .collect();
        ProcessState::new(&g, found, 1 << 20)
    }

    #[cfg(unix)]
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
