//! The programs a program runs (`std::process::Command`): host functions
//! of Oxeon's own, imported from [`crate::PROCESS_MODULE`], as WASI has no
//! processes.
//!
//! A program may run only what its grants list (`process = ["git"]`), by
//! the name it was granted as. A bare name is looked up on the host's
//! `PATH` when it runs, never on a `PATH` the program sets, so a program
//! can't put its own `git` first. There's no shell: arguments go to the
//! program as they are. A program it runs isn't in the sandbox: it can do
//! whatever its user can, which is why each is listed.
//!
//! Each function returns a WASI error number (0 for none), or one of
//! Oxeon's own (`DENIED_*`) that the library explains.

use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Stdio};
use std::sync::{Arc, Mutex};

use wasmtime::{Caller, Linker};

use crate::native::{GuestMemory, HostState};

/// A program's processes, and what it may run. Its threads share them (a
/// clone is the same table), as they share connections.
#[derive(Default, Clone)]
pub(crate) struct ProcessState {
    /// What it may run.
    grants: Arc<Vec<crate::ProcessGrant>>,
    /// Its directories, for `current_dir`.
    dirs: Arc<Vec<crate::DirGrant>>,
    /// Whether it has its input (`stdin`), which a child may then share.
    stdin: bool,
    /// The most it may read from a child at once (`output`): its memory.
    max_bytes: usize,
    /// By handle, less one: `None` once closed.
    table: Arc<Mutex<Vec<Option<Arc<Entry>>>>>,
    /// Children the program let go of that may still be running: they
    /// count against [`MAX_CHILDREN`] until they end.
    detached: Arc<Mutex<Vec<Child>>>,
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
    Read(Vec<u8>),
}

impl ProcessState {
    pub(crate) fn new(grants: &crate::OsGrants, max_bytes: usize) -> ProcessState {
        ProcessState {
            grants: Arc::new(grants.process.clone()),
            dirs: Arc::new(grants.dirs.clone()),
            stdin: grants.stdin,
            max_bytes,
            table: Arc::default(),
            detached: Arc::default(),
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
    let memory = GuestMemory::of(caller)?;
    let mut bytes = vec![0; len];
    memory
        .read(&*caller, at as u32 as usize, &mut bytes)
        .then_some(bytes)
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

/// Where `name` is on the host's `PATH`, as the system would find it: the
/// first directory with a file of that name (on Windows, with one of
/// `PATHEXT`'s extensions if it has none).
fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let names: Vec<String> = if cfg!(windows) && Path::new(name).extension().is_none() {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned())
            .split(';')
            .filter(|e| !e.is_empty())
            .map(|e| format!("{name}{}", e.to_ascii_lowercase()))
            .collect()
    } else {
        vec![name.to_owned()]
    };
    std::env::split_paths(&path)
        .filter(|d| d.is_absolute())
        .flat_map(|d| names.iter().map(move |n| d.join(n)))
        .find(|p| p.is_file())
}

/// Where the program at `name` is, if its grants list it.
fn program(state: &ProcessState, name: &str) -> Result<PathBuf, i32> {
    let grant = state
        .grants
        .iter()
        .find(|g| g.name == name)
        .ok_or(DENIED_PROGRAM)?;
    match &grant.path {
        Some(path) => Ok(path.clone()),
        None => on_path(name).ok_or(ENOENT),
    }
}

/// The host directory for the program's `dir`: in one of its
/// directories, without `..`.
fn host_dir(state: &ProcessState, dir: &str) -> Result<PathBuf, i32> {
    let dir = dir.trim_start_matches("./");
    let dir = if dir.len() > 1 {
        dir.trim_end_matches('/')
    } else {
        dir
    };
    if dir.split(['/', '\\']).any(|p| p == "..") {
        return Err(DENIED_DIR);
    }
    for grant in state.dirs.iter() {
        let guest = grant.guest.as_str();
        if dir == guest || guest == "." {
            let rest = if dir == guest { "" } else { dir };
            return Ok(grant.host.join(rest));
        }
        if let Some(rest) = dir.strip_prefix(guest)
            && let Some(rest) = rest.strip_prefix('/')
        {
            return Ok(grant.host.join(rest));
        }
    }
    Err(DENIED_DIR)
}

/// Whether a variable set for a child would have the system load code
/// into it (`LD_PRELOAD`, `DYLD_INSERT_LIBRARIES`): with a directory it
/// may write, a program would then run code of its own outside the
/// sandbox, through any program it may run.
fn loads_code(key: &str) -> bool {
    let key = key.to_ascii_uppercase();
    key.starts_with("LD_") || key.starts_with("DYLD_")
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
                if op == 1 {
                    let value = take().ok_or(EINVAL)?;
                    if loads_code(&key) {
                        return Err(DENIED_VARIABLE);
                    }
                    command.env(key, value);
                } else {
                    command.env_remove(key);
                }
            }
            _ => return Err(EINVAL),
        }
    }
    if let Some(dir) = &request.dir {
        command.current_dir(host_dir(state, dir)?);
    }
    let code = request.stdio;
    let [p_in, p_out, p_err] = request.pipes;
    command.stdin(stdio(state, code & 3, state.stdin, p_in)?);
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

/// Reads all of `pipe` into `out`, until it ends or `out` would hold more
/// than `max` (false).
fn read_all(pipe: &mut dyn Read, out: &mut Vec<u8>, max: &std::sync::atomic::AtomicUsize) -> bool {
    use std::sync::atomic::Ordering;
    let mut buf = [0u8; 8192];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) => return true,
            Ok(n) => {
                // Both pipes draw on the one allowance.
                let left = max.load(Ordering::Relaxed);
                if n > left {
                    max.store(0, Ordering::Relaxed);
                    return false;
                }
                max.fetch_sub(n, Ordering::Relaxed);
                out.extend_from_slice(&buf[..n]);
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
    let max = std::sync::atomic::AtomicUsize::new(state.max_bytes);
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
    let read = |entry: Option<Arc<Entry>>| -> (Vec<u8>, bool) {
        let mut bytes = Vec::new();
        let fits = match entry.as_deref() {
            Some(Entry::Stdout(p)) => read_all(
                &mut *p.lock().unwrap_or_else(|e| e.into_inner()),
                &mut bytes,
                &max,
            ),
            Some(Entry::Stderr(p)) => read_all(
                &mut *p.lock().unwrap_or_else(|e| e.into_inner()),
                &mut bytes,
                &max,
            ),
            _ => true,
        };
        (bytes, fits)
    };
    let ((out_bytes, out_fits), (err_bytes, err_fits)) = std::thread::scope(|s| {
        let other = s.spawn(|| read(err_pipe));
        let mine = read(out_pipe);
        (mine, other.join().unwrap_or_default())
    });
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
    let (out_len, err_len) = (out_bytes.len(), err_bytes.len());
    if out != 0 {
        state.put(out, Entry::Read(out_bytes));
    }
    if err != 0 {
        state.put(err, Entry::Read(err_bytes));
    }
    Ok((status_words(status), out_len, err_len))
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
            match with_child(&caller, child, |c| c.wait()) {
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
            let Some(entry) = caller.data().net.processes.get(pipe) else {
                return EBADF;
            };
            let mut bytes = vec![0u8; (len as u32 as usize).min(64 << 10)];
            let read = match &*entry {
                Entry::Stdout(p) => p.lock().unwrap_or_else(|e| e.into_inner()).read(&mut bytes),
                Entry::Stderr(p) => p.lock().unwrap_or_else(|e| e.into_inner()).read(&mut bytes),
                _ => return EBADF,
            };
            match read {
                Ok(n)
                    if write_bytes(&mut caller, buf, &bytes[..n])
                        && write_u32s(&mut caller, out, &[n as u32]) =>
                {
                    0
                }
                Ok(_) => EFAULT,
                Err(e) => errno(&e),
            }
        },
    )?;
    // `write(pipe, buf, len, out)`: writes `buf` to the child's input; how
    // much at `out`.
    linker.func_wrap(
        m,
        "write",
        |mut caller: Caller<'_, HostState>, pipe: i32, buf: i32, len: i32, out: i32| -> i32 {
            let Some(entry) = caller.data().net.processes.get(pipe) else {
                return EBADF;
            };
            let Entry::Stdin(p) = &*entry else {
                return EBADF;
            };
            let Some(bytes) = read_bytes(&mut caller, buf, len) else {
                return EFAULT;
            };
            let written = p.lock().unwrap_or_else(|e| e.into_inner()).write(&bytes);
            match written {
                Ok(n) if write_u32s(&mut caller, out, &[n as u32]) => 0,
                Ok(_) => EFAULT,
                Err(e) => errno(&e),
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
    // `u32`s); `take` then gives each. More than the program's memory
    // stops the child (ENOMEM).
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
            if write_bytes(&mut caller, buf, bytes) {
                0
            } else {
                EFAULT
            }
        },
    )?;
    Ok(())
}
