//! The operating system a program sees in the browser: WASI Preview 1's
//! functions that Oxeon's `std` imports, over what a page has. Output goes
//! to the page (the console, or a sink), the clocks are `Date.now()` and
//! `performance.now()`, the arguments and variables are the grants', and
//! each directory granted is an in-memory one, empty at the start and gone
//! with the instance. The input is empty.
//!
//! It's plain Rust over a [`Memory`], so it's tested natively; `web.rs`
//! gives it the module's memory and the page's clocks.
#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

use std::collections::BTreeMap;

use crate::OsGrants;

/// WASI's error numbers (`errno`), as `std`'s `io::wasi_error` reads them.
pub(crate) mod errno {
    pub const SUCCESS: i32 = 0;
    pub const BADF: i32 = 8;
    pub const EXIST: i32 = 20;
    pub const INVAL: i32 = 28;
    pub const ISDIR: i32 = 31;
    pub const NOENT: i32 = 44;
    pub const NOTDIR: i32 = 54;
    pub const NOTEMPTY: i32 = 55;
    pub const NOTCAPABLE: i32 = 76;
    /// The module gave an address outside its memory.
    pub const FAULT: i32 = 21;
}

/// The WASI functions the shim gives, by name: every one `std` imports.
/// A program importing another is refused when it loads.
pub(crate) const FUNCTIONS: &[&str] = &[
    "args_sizes_get",
    "args_get",
    "environ_sizes_get",
    "environ_get",
    "fd_write",
    "fd_read",
    "fd_close",
    "fd_fdstat_get",
    "clock_time_get",
    "sched_yield",
    "poll_oneoff",
    "fd_prestat_get",
    "fd_prestat_dir_name",
    "path_open",
    "fd_readdir",
    "path_create_directory",
    "path_remove_directory",
    "path_unlink_file",
    "path_rename",
    "path_filestat_get",
];

/// A module that gives `path_open` (nine arguments) to the browser:
/// it calls the import `h.f` without `rights_inheriting`, which the shim
/// doesn't use, as JavaScript closures from Rust take at most eight.
/// [`PATH_OPEN_ADAPTER_WAT`], assembled (a test checks it).
pub(crate) const PATH_OPEN_ADAPTER: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, 0x01, 0x1a, 0x02, 0x60, 0x08, 0x7f, 0x7f, 0x7f,
    0x7f, 0x7f, 0x7e, 0x7f, 0x7f, 0x01, 0x7f, 0x60, 0x09, 0x7f, 0x7f, 0x7f, 0x7f, 0x7f, 0x7e, 0x7e,
    0x7f, 0x7f, 0x01, 0x7f, 0x02, 0x07, 0x01, 0x01, 0x68, 0x01, 0x66, 0x00, 0x00, 0x03, 0x02, 0x01,
    0x01, 0x07, 0x05, 0x01, 0x01, 0x66, 0x00, 0x01, 0x0a, 0x16, 0x01, 0x14, 0x00, 0x20, 0x00, 0x20,
    0x01, 0x20, 0x02, 0x20, 0x03, 0x20, 0x04, 0x20, 0x05, 0x20, 0x07, 0x20, 0x08, 0x10, 0x00, 0x0b,
];

/// What [`PATH_OPEN_ADAPTER`] is.
#[cfg(test)]
const PATH_OPEN_ADAPTER_WAT: &str = r#"(module
  (type (func (param i32 i32 i32 i32 i32 i64 i32 i32) (result i32)))
  (type (func (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
  (import "h" "f" (func (type 0)))
  (func (export "f") (type 1)
    local.get 0 local.get 1 local.get 2 local.get 3 local.get 4
    local.get 5 local.get 7 local.get 8
    call 0))"#;

/// A module's memory, as the shim reads and writes it.
pub(crate) trait Memory {
    /// `len` bytes at `ptr`, or `None` past the end.
    fn read(&self, ptr: u32, len: u32) -> Option<Vec<u8>>;
    /// Writes `bytes` at `ptr`; `false` past the end.
    fn write(&mut self, ptr: u32, bytes: &[u8]) -> bool;
}

const FILETYPE_DIRECTORY: u8 = 3;
const FILETYPE_REGULAR: u8 = 4;
const RIGHT_FD_READ: u64 = 1 << 1;
const RIGHT_FD_WRITE: u64 = 1 << 6;
const O_CREAT: u32 = 1;
const O_DIRECTORY: u32 = 2;
const O_EXCL: u32 = 4;
const O_TRUNC: u32 = 8;
const FDFLAG_APPEND: u32 = 1;

/// A file or directory: by its directory granted (an index into
/// `roots`) and its path in it (`""` for the directory itself, `a/b`).
type Key = (usize, String);

enum Node {
    Dir,
    /// The file's contents, in `BrowserOs::files`.
    File(usize),
}

enum Fd {
    Dir(Key),
    File {
        id: usize,
        pos: usize,
        read: bool,
        write: bool,
        append: bool,
    },
}

/// One instance's operating system.
pub(crate) struct BrowserOs {
    args: Vec<String>,
    env: Vec<String>,
    /// The directories granted: where the program sees each, and whether
    /// it may change it.
    roots: Vec<(String, bool)>,
    nodes: BTreeMap<Key, Node>,
    files: Vec<Vec<u8>>,
    fds: BTreeMap<u32, Fd>,
    next_fd: u32,
}

impl BrowserOs {
    pub(crate) fn new(grants: &OsGrants) -> BrowserOs {
        // A directory granted for reading and for writing is one
        // directory, which may be changed (as natively).
        let mut roots: Vec<(String, bool)> = Vec::new();
        for dir in &grants.dirs {
            match roots.iter_mut().find(|(guest, _)| *guest == dir.guest) {
                Some((_, write)) => *write |= dir.write,
                None => roots.push((dir.guest.clone(), dir.write)),
            }
        }
        let mut nodes = BTreeMap::new();
        let mut fds = BTreeMap::new();
        for (i, _) in roots.iter().enumerate() {
            nodes.insert((i, String::new()), Node::Dir);
            fds.insert(3 + i as u32, Fd::Dir((i, String::new())));
        }
        BrowserOs {
            args: grants.args.clone(),
            env: grants.env.iter().map(|(k, v)| format!("{k}={v}")).collect(),
            next_fd: 3 + roots.len() as u32,
            roots,
            nodes,
            files: Vec::new(),
            fds,
        }
    }

    // ---- Arguments and variables ---------------------------------------

    fn sizes(list: &[String], mem: &mut dyn Memory, count: u32, size: u32) -> i32 {
        let bytes: usize = list.iter().map(|s| s.len() + 1).sum();
        put_u32(mem, count, list.len() as u32) | put_u32(mem, size, bytes as u32)
    }

    fn strings(list: &[String], mem: &mut dyn Memory, ptrs: u32, buf: u32) -> i32 {
        let mut at = buf;
        for (i, s) in list.iter().enumerate() {
            let mut bytes = s.as_bytes().to_vec();
            bytes.push(0);
            if put_u32(mem, ptrs + 4 * i as u32, at) != 0 || !mem.write(at, &bytes) {
                return errno::FAULT;
            }
            at += bytes.len() as u32;
        }
        errno::SUCCESS
    }

    pub(crate) fn args_sizes_get(&self, mem: &mut dyn Memory, count: u32, size: u32) -> i32 {
        Self::sizes(&self.args, mem, count, size)
    }

    pub(crate) fn args_get(&self, mem: &mut dyn Memory, ptrs: u32, buf: u32) -> i32 {
        Self::strings(&self.args, mem, ptrs, buf)
    }

    pub(crate) fn environ_sizes_get(&self, mem: &mut dyn Memory, count: u32, size: u32) -> i32 {
        Self::sizes(&self.env, mem, count, size)
    }

    pub(crate) fn environ_get(&self, mem: &mut dyn Memory, ptrs: u32, buf: u32) -> i32 {
        Self::strings(&self.env, mem, ptrs, buf)
    }

    // ---- Reading and writing -------------------------------------------

    /// The buffers of an `iovec` list: each one's address and length.
    fn iovecs(mem: &dyn Memory, iovs: u32, len: u32) -> Option<Vec<(u32, u32)>> {
        let raw = mem.read(iovs, len.checked_mul(8)?)?;
        Some(
            raw.as_chunks::<8>()
                .0
                .iter()
                .map(|c| (u32_at(c, 0), u32_at(c, 4)))
                .collect(),
        )
    }

    /// `fd_write`: standard output and error go to `out` (with the
    /// descriptor), files into their contents.
    pub(crate) fn fd_write(
        &mut self,
        mem: &mut dyn Memory,
        fd: u32,
        iovs: u32,
        len: u32,
        written: u32,
        out: &mut dyn FnMut(u32, &[u8]),
    ) -> i32 {
        let Some(bufs) = Self::iovecs(mem, iovs, len) else {
            return errno::FAULT;
        };
        let mut data = Vec::new();
        for (ptr, len) in bufs {
            match mem.read(ptr, len) {
                Some(b) => data.extend_from_slice(&b),
                None => return errno::FAULT,
            }
        }
        match fd {
            1 | 2 => out(fd, &data),
            _ => match self.fds.get_mut(&fd) {
                Some(Fd::File {
                    id,
                    pos,
                    write: true,
                    append,
                    ..
                }) => {
                    let file = &mut self.files[*id];
                    if *append {
                        *pos = file.len();
                    }
                    let end = *pos + data.len();
                    if file.len() < end {
                        file.resize(end, 0);
                    }
                    file[*pos..end].copy_from_slice(&data);
                    *pos = end;
                }
                Some(Fd::Dir(_)) => return errno::ISDIR,
                _ => return errno::BADF,
            },
        }
        put_u32(mem, written, data.len() as u32)
    }

    /// `fd_read`: the input is empty; files from where they were left.
    pub(crate) fn fd_read(
        &mut self,
        mem: &mut dyn Memory,
        fd: u32,
        iovs: u32,
        len: u32,
        read: u32,
    ) -> i32 {
        let Some(bufs) = Self::iovecs(mem, iovs, len) else {
            return errno::FAULT;
        };
        let mut total = 0u32;
        match fd {
            0 => {}
            _ => match self.fds.get_mut(&fd) {
                Some(Fd::File {
                    id,
                    pos,
                    read: true,
                    ..
                }) => {
                    let file = &self.files[*id];
                    for (ptr, len) in bufs {
                        let start = (*pos).min(file.len());
                        let end = (start + len as usize).min(file.len());
                        if !mem.write(ptr, &file[start..end]) {
                            return errno::FAULT;
                        }
                        *pos = end;
                        total += (end - start) as u32;
                        if end - start < len as usize {
                            break;
                        }
                    }
                }
                Some(Fd::Dir(_)) => return errno::ISDIR,
                _ => return errno::BADF,
            },
        }
        put_u32(mem, read, total)
    }

    pub(crate) fn fd_close(&mut self, fd: u32) -> i32 {
        if fd < 3 + self.roots.len() as u32 {
            // Standard streams and the directories granted stay.
            return if fd < 3 || self.fds.contains_key(&fd) {
                errno::SUCCESS
            } else {
                errno::BADF
            };
        }
        match self.fds.remove(&fd) {
            Some(_) => errno::SUCCESS,
            None => errno::BADF,
        }
    }

    /// What descriptor `fd` is: the standard streams are never a
    /// terminal in the browser (`IsTerminal` is false).
    pub(crate) fn fd_fdstat_get(&self, mem: &mut dyn Memory, fd: u32, buf: u32) -> i32 {
        let filetype = if fd < 3 {
            0
        } else if fd < 3 + self.roots.len() as u32 {
            FILETYPE_DIRECTORY
        } else {
            match self.fds.get(&fd) {
                Some(Fd::Dir(_)) => FILETYPE_DIRECTORY,
                Some(_) => FILETYPE_REGULAR,
                None => return errno::BADF,
            }
        };
        let mut stat = [0u8; 24];
        stat[0] = filetype;
        if mem.write(buf, &stat) {
            errno::SUCCESS
        } else {
            errno::FAULT
        }
    }

    // ---- Directories granted --------------------------------------------

    pub(crate) fn fd_prestat_get(&self, mem: &mut dyn Memory, fd: u32, buf: u32) -> i32 {
        let Some((name, _)) = fd.checked_sub(3).and_then(|i| self.roots.get(i as usize)) else {
            return errno::BADF;
        };
        let mut stat = [0u8; 8];
        stat[4..].copy_from_slice(&(name.len() as u32).to_le_bytes());
        if mem.write(buf, &stat) {
            errno::SUCCESS
        } else {
            errno::FAULT
        }
    }

    pub(crate) fn fd_prestat_dir_name(
        &self,
        mem: &mut dyn Memory,
        fd: u32,
        ptr: u32,
        len: u32,
    ) -> i32 {
        let Some((name, _)) = fd.checked_sub(3).and_then(|i| self.roots.get(i as usize)) else {
            return errno::BADF;
        };
        let n = name.len().min(len as usize);
        if mem.write(ptr, &name.as_bytes()[..n]) {
            errno::SUCCESS
        } else {
            errno::FAULT
        }
    }

    // ---- Paths -----------------------------------------------------------

    /// `path` under the directory `dirfd`: its key. `..` can't leave the
    /// directory granted, and an absolute path isn't in it.
    fn resolve(&self, mem: &dyn Memory, dirfd: u32, ptr: u32, len: u32) -> Result<Key, i32> {
        let Some(Fd::Dir((root, base))) = self.fds.get(&dirfd) else {
            return Err(errno::BADF);
        };
        let bytes = mem.read(ptr, len).ok_or(errno::FAULT)?;
        let path = String::from_utf8(bytes).map_err(|_| errno::INVAL)?;
        if path.starts_with('/') {
            return Err(errno::NOTCAPABLE);
        }
        let mut parts: Vec<&str> = base.split('/').filter(|p| !p.is_empty()).collect();
        for part in path.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    if parts.pop().is_none() {
                        return Err(errno::NOTCAPABLE);
                    }
                }
                p => parts.push(p),
            }
        }
        Ok((*root, parts.join("/")))
    }

    /// The directory `key` is in, if it has one.
    fn parent(key: &Key) -> Option<Key> {
        if key.1.is_empty() {
            return None;
        }
        Some((
            key.0,
            key.1.rsplit_once('/').map_or("", |(p, _)| p).to_owned(),
        ))
    }

    /// Whether a new entry can be made at `key`: its directory is there.
    fn parent_ok(&self, key: &Key) -> Result<(), i32> {
        match Self::parent(key).map(|p| self.nodes.get(&p)) {
            Some(Some(Node::Dir)) => Ok(()),
            Some(Some(Node::File(_))) => Err(errno::NOTDIR),
            Some(None) => Err(errno::NOENT),
            None => Err(errno::EXIST),
        }
    }

    fn writable(&self, key: &Key) -> Result<(), i32> {
        if self.roots[key.0].1 {
            Ok(())
        } else {
            Err(errno::NOTCAPABLE)
        }
    }

    /// The entries directly in the directory `key`, by name.
    fn children(&self, key: &Key) -> Vec<(String, u8, u64)> {
        let prefix = if key.1.is_empty() {
            String::new()
        } else {
            format!("{}/", key.1)
        };
        self.nodes
            .range((key.0, prefix.clone())..)
            .take_while(|((root, path), _)| *root == key.0 && path.starts_with(&prefix))
            .filter(|((_, path), _)| {
                path.len() > prefix.len() && !path[prefix.len()..].contains('/')
            })
            .enumerate()
            .map(|(i, ((_, path), node))| {
                let kind = match node {
                    Node::Dir => FILETYPE_DIRECTORY,
                    Node::File(_) => FILETYPE_REGULAR,
                };
                (path[prefix.len()..].to_owned(), kind, i as u64 + 1)
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn path_open(
        &mut self,
        mem: &mut dyn Memory,
        dirfd: u32,
        ptr: u32,
        len: u32,
        oflags: u32,
        rights: u64,
        fdflags: u32,
        out: u32,
    ) -> i32 {
        match self.open(mem, dirfd, ptr, len, oflags, rights, fdflags) {
            Ok(fd) => put_u32(mem, out, fd),
            Err(e) => e,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn open(
        &mut self,
        mem: &dyn Memory,
        dirfd: u32,
        ptr: u32,
        len: u32,
        oflags: u32,
        rights: u64,
        fdflags: u32,
    ) -> Result<u32, i32> {
        let key = self.resolve(mem, dirfd, ptr, len)?;
        let read = rights & RIGHT_FD_READ != 0;
        let write = rights & RIGHT_FD_WRITE != 0;
        let changes = write || oflags & (O_CREAT | O_TRUNC) != 0;
        let fd = match self.nodes.get(&key) {
            Some(_) if oflags & O_CREAT != 0 && oflags & O_EXCL != 0 => return Err(errno::EXIST),
            Some(Node::Dir) if changes => return Err(errno::ISDIR),
            Some(Node::Dir) => Fd::Dir(key),
            Some(Node::File(_)) if oflags & O_DIRECTORY != 0 => return Err(errno::NOTDIR),
            Some(Node::File(id)) => {
                let id = *id;
                if changes {
                    self.writable(&key)?;
                }
                if oflags & O_TRUNC != 0 {
                    self.files[id].clear();
                }
                Fd::File {
                    id,
                    pos: 0,
                    read,
                    write,
                    append: fdflags & FDFLAG_APPEND != 0,
                }
            }
            None if oflags & O_CREAT != 0 && oflags & O_DIRECTORY == 0 => {
                self.writable(&key)?;
                self.parent_ok(&key)?;
                let id = self.files.len();
                self.files.push(Vec::new());
                self.nodes.insert(key, Node::File(id));
                Fd::File {
                    id,
                    pos: 0,
                    read,
                    write,
                    append: fdflags & FDFLAG_APPEND != 0,
                }
            }
            None => {
                // (`a/b` where `a` is a file: not a directory.)
                return Err(match Self::parent(&key).map(|p| self.nodes.get(&p)) {
                    Some(Some(Node::File(_))) => errno::NOTDIR,
                    _ => errno::NOENT,
                });
            }
        };
        let n = self.next_fd;
        self.next_fd += 1;
        self.fds.insert(n, fd);
        Ok(n)
    }

    pub(crate) fn fd_readdir(
        &self,
        mem: &mut dyn Memory,
        fd: u32,
        buf: u32,
        len: u32,
        cookie: u64,
        used: u32,
    ) -> i32 {
        let Some(Fd::Dir(key)) = self.fds.get(&fd) else {
            return match self.fds.get(&fd) {
                Some(_) => errno::NOTDIR,
                None => errno::BADF,
            };
        };
        let mut bytes = Vec::new();
        for (name, kind, next) in self.children(key).into_iter().skip(cookie as usize) {
            bytes.extend_from_slice(&next.to_le_bytes());
            bytes.extend_from_slice(&next.to_le_bytes());
            bytes.extend_from_slice(&(name.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&[kind, 0, 0, 0]);
            bytes.extend_from_slice(name.as_bytes());
            if bytes.len() >= len as usize {
                break;
            }
        }
        bytes.truncate(len as usize);
        if !mem.write(buf, &bytes) {
            return errno::FAULT;
        }
        put_u32(mem, used, bytes.len() as u32)
    }

    pub(crate) fn path_filestat_get(
        &self,
        mem: &mut dyn Memory,
        dirfd: u32,
        ptr: u32,
        len: u32,
        buf: u32,
    ) -> i32 {
        let key = match self.resolve(mem, dirfd, ptr, len) {
            Ok(k) => k,
            Err(e) => return e,
        };
        let (kind, size, ino) = match self.nodes.get(&key) {
            Some(Node::Dir) => (FILETYPE_DIRECTORY, 0, 0),
            Some(Node::File(id)) => (
                FILETYPE_REGULAR,
                self.files[*id].len() as u64,
                *id as u64 + 1,
            ),
            None => return errno::NOENT,
        };
        let mut stat = [0u8; 64];
        stat[8..16].copy_from_slice(&ino.to_le_bytes());
        stat[16] = kind;
        stat[24..32].copy_from_slice(&1u64.to_le_bytes());
        stat[32..40].copy_from_slice(&size.to_le_bytes());
        if mem.write(buf, &stat) {
            errno::SUCCESS
        } else {
            errno::FAULT
        }
    }

    pub(crate) fn path_create_directory(
        &mut self,
        mem: &dyn Memory,
        dirfd: u32,
        ptr: u32,
        len: u32,
    ) -> i32 {
        let key = match self.resolve(mem, dirfd, ptr, len) {
            Ok(k) => k,
            Err(e) => return e,
        };
        if self.nodes.contains_key(&key) {
            return errno::EXIST;
        }
        if let Err(e) = self.writable(&key).and_then(|()| self.parent_ok(&key)) {
            return e;
        }
        self.nodes.insert(key, Node::Dir);
        errno::SUCCESS
    }

    pub(crate) fn path_remove_directory(
        &mut self,
        mem: &dyn Memory,
        dirfd: u32,
        ptr: u32,
        len: u32,
    ) -> i32 {
        let key = match self.resolve(mem, dirfd, ptr, len) {
            Ok(k) => k,
            Err(e) => return e,
        };
        match self.nodes.get(&key) {
            None => return errno::NOENT,
            Some(Node::File(_)) => return errno::NOTDIR,
            Some(Node::Dir) if key.1.is_empty() => return errno::NOTCAPABLE,
            Some(Node::Dir) => {}
        }
        if let Err(e) = self.writable(&key) {
            return e;
        }
        if !self.children(&key).is_empty() {
            return errno::NOTEMPTY;
        }
        self.nodes.remove(&key);
        errno::SUCCESS
    }

    pub(crate) fn path_unlink_file(
        &mut self,
        mem: &dyn Memory,
        dirfd: u32,
        ptr: u32,
        len: u32,
    ) -> i32 {
        let key = match self.resolve(mem, dirfd, ptr, len) {
            Ok(k) => k,
            Err(e) => return e,
        };
        match self.nodes.get(&key) {
            None => return errno::NOENT,
            Some(Node::Dir) => return errno::ISDIR,
            Some(Node::File(_)) => {}
        }
        if let Err(e) = self.writable(&key) {
            return e;
        }
        // (A file still open keeps its contents, as on Linux.)
        self.nodes.remove(&key);
        errno::SUCCESS
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn path_rename(
        &mut self,
        mem: &dyn Memory,
        from_fd: u32,
        from_ptr: u32,
        from_len: u32,
        to_fd: u32,
        to_ptr: u32,
        to_len: u32,
    ) -> i32 {
        let (from, to) = match (
            self.resolve(mem, from_fd, from_ptr, from_len),
            self.resolve(mem, to_fd, to_ptr, to_len),
        ) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => return e,
        };
        if let Err(e) = self.writable(&from).and_then(|()| self.writable(&to)) {
            return e;
        }
        let is_dir = match self.nodes.get(&from) {
            None => return errno::NOENT,
            Some(Node::Dir) if from.1.is_empty() => return errno::NOTCAPABLE,
            Some(Node::Dir) => true,
            Some(Node::File(_)) => false,
        };
        if from == to {
            return errno::SUCCESS;
        }
        // A directory can't go inside itself.
        if is_dir && from.0 == to.0 && to.1.starts_with(&format!("{}/", from.1)) {
            return errno::INVAL;
        }
        match self.nodes.get(&to) {
            Some(Node::Dir) if !is_dir => return errno::ISDIR,
            Some(Node::File(_)) if is_dir => return errno::NOTDIR,
            Some(Node::Dir) if !self.children(&to).is_empty() => return errno::NOTEMPTY,
            Some(_) => {}
            None => {
                if let Err(e) = self.parent_ok(&to) {
                    return e;
                }
            }
        }
        // Everything under `from` moves with it.
        let prefix = format!("{}/", from.1);
        let moved: Vec<Key> = self
            .nodes
            .keys()
            .filter(|(root, path)| {
                *root == from.0 && (*path == from.1 || path.starts_with(&prefix))
            })
            .cloned()
            .collect();
        self.nodes.remove(&to);
        for key in moved {
            let node = self.nodes.remove(&key).expect("listed");
            let rest = &key.1[from.1.len()..];
            self.nodes.insert((to.0, format!("{}{rest}", to.1)), node);
        }
        errno::SUCCESS
    }

    // ---- Time ------------------------------------------------------------

    /// `poll_oneoff` for `std::thread::sleep`: waits (with `wait_until`,
    /// given a time on the clock `now` reads, in nanoseconds) until the
    /// first clock's time, and reports those that are due; a descriptor's
    /// is due at once.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn poll_oneoff(
        &self,
        mem: &mut dyn Memory,
        subs: u32,
        events: u32,
        count: u32,
        written: u32,
        now: &mut dyn FnMut(u32) -> u64,
        wait_until: &mut dyn FnMut(u32, u64),
    ) -> i32 {
        if count == 0 {
            return errno::INVAL;
        }
        let Some(raw) = count.checked_mul(48).and_then(|n| mem.read(subs, n)) else {
            return errno::FAULT;
        };
        // Each: its user data, its kind (0: a clock), and when it's due.
        let mut due: Vec<Due> = Vec::new();
        for sub in raw.as_chunks::<48>().0 {
            let userdata = u64_at(sub, 0);
            let tag = sub[8];
            if tag == 0 {
                let clock = u32_at(sub, 16);
                let timeout = u64_at(sub, 24);
                let absolute = u16::from_le_bytes([sub[40], sub[41]]) & 1 != 0;
                let at = if absolute {
                    timeout
                } else {
                    now(clock).saturating_add(timeout)
                };
                due.push((userdata, tag, Some((clock, at))));
            } else {
                due.push((userdata, tag, None));
            }
        }
        let ready: Vec<&Due> = if due.iter().any(|(_, _, at)| at.is_none()) {
            due.iter().filter(|(_, _, at)| at.is_none()).collect()
        } else {
            let (clock, first) = due
                .iter()
                .filter_map(|(_, _, at)| *at)
                .min_by_key(|(_, at)| *at)
                .expect("one clock at least");
            wait_until(clock, first);
            due.iter()
                .filter(|(_, _, at)| at.is_some_and(|(c, t)| t <= now(c)))
                .collect()
        };
        for (i, (userdata, tag, _)) in ready.iter().enumerate() {
            let mut event = [0u8; 32];
            event[..8].copy_from_slice(&userdata.to_le_bytes());
            event[10] = *tag;
            if !mem.write(events + 32 * i as u32, &event) {
                return errno::FAULT;
            }
        }
        put_u32(mem, written, ready.len() as u32)
    }
}

/// A subscription of `poll_oneoff`: its user data, its kind (0: a clock),
/// and for a clock's, the clock and when it's due.
type Due = (u64, u8, Option<(u32, u64)>);

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("4 bytes"))
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().expect("8 bytes"))
}

/// Writes `v` at `ptr`: `SUCCESS`, or `FAULT` past the end.
fn put_u32(mem: &mut dyn Memory, ptr: u32, v: u32) -> i32 {
    if mem.write(ptr, &v.to_le_bytes()) {
        errno::SUCCESS
    } else {
        errno::FAULT
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DirGrant;

    impl Memory for Vec<u8> {
        fn read(&self, ptr: u32, len: u32) -> Option<Vec<u8>> {
            self.get(ptr as usize..ptr as usize + len as usize)
                .map(<[u8]>::to_vec)
        }
        fn write(&mut self, ptr: u32, bytes: &[u8]) -> bool {
            match self.get_mut(ptr as usize..ptr as usize + bytes.len()) {
                Some(dst) => {
                    dst.copy_from_slice(bytes);
                    true
                }
                None => false,
            }
        }
    }

    /// An OS with `data` (writable) and `ro` (read-only), and a memory
    /// whose first 1024 bytes are for paths.
    fn os() -> (BrowserOs, Vec<u8>) {
        let grants = OsGrants {
            args: vec!["prog".into(), "x".into()],
            env: vec![("HOME".into(), "/home".into())],
            dirs: vec![
                DirGrant {
                    host: "".into(),
                    guest: "data".into(),
                    write: true,
                },
                DirGrant {
                    host: "".into(),
                    guest: "ro".into(),
                    write: false,
                },
            ],
            ..OsGrants::default()
        };
        (BrowserOs::new(&grants), vec![0; 4096])
    }

    /// Puts `path` at 0: its length.
    fn path(mem: &mut [u8], path: &str) -> u32 {
        mem[..path.len()].copy_from_slice(path.as_bytes());
        path.len() as u32
    }

    fn open(
        os: &mut BrowserOs,
        mem: &mut Vec<u8>,
        dir: u32,
        p: &str,
        oflags: u32,
        rights: u64,
    ) -> Result<u32, i32> {
        let n = path(mem, p);
        match os.path_open(mem, dir, 0, n, oflags, rights, 0, 1000) {
            0 => Ok(u32_at(mem, 1000)),
            e => Err(e),
        }
    }

    fn write(os: &mut BrowserOs, mem: &mut Vec<u8>, fd: u32, data: &[u8]) -> i32 {
        mem[2000..2000 + data.len()].copy_from_slice(data);
        mem[1100..1104].copy_from_slice(&2000u32.to_le_bytes());
        mem[1104..1108].copy_from_slice(&(data.len() as u32).to_le_bytes());
        os.fd_write(mem, fd, 1100, 1, 1108, &mut |_, _| {})
    }

    fn read(os: &mut BrowserOs, mem: &mut Vec<u8>, fd: u32, len: u32) -> Vec<u8> {
        mem[1100..1104].copy_from_slice(&3000u32.to_le_bytes());
        mem[1104..1108].copy_from_slice(&len.to_le_bytes());
        assert_eq!(os.fd_read(mem, fd, 1100, 1, 1108), 0);
        let n = u32_at(mem, 1108) as usize;
        mem[3000..3000 + n].to_vec()
    }

    #[test]
    fn files_are_written_and_read_back() {
        let (mut os, mut mem) = os();
        let fd = open(
            &mut os,
            &mut mem,
            3,
            "notes.txt",
            O_CREAT | O_TRUNC,
            RIGHT_FD_WRITE,
        )
        .unwrap();
        assert_eq!(write(&mut os, &mut mem, fd, b"hello"), 0);
        assert_eq!(os.fd_close(fd), 0);
        let fd = open(&mut os, &mut mem, 3, "./notes.txt", 0, RIGHT_FD_READ).unwrap();
        assert_eq!(read(&mut os, &mut mem, fd, 3), b"hel");
        assert_eq!(read(&mut os, &mut mem, fd, 100), b"lo");
        assert_eq!(read(&mut os, &mut mem, fd, 100), b"");
        // Appending.
        let fd = open(&mut os, &mut mem, 3, "notes.txt", 0, RIGHT_FD_WRITE).unwrap();
        os.fds.insert(
            fd,
            Fd::File {
                id: 0,
                pos: 0,
                read: false,
                write: true,
                append: true,
            },
        );
        write(&mut os, &mut mem, fd, b"!");
        let n = path(&mut mem, "notes.txt");
        assert_eq!(os.path_filestat_get(&mut mem, 3, 0, n, 1200), 0);
        assert_eq!((mem[1216], u64_at(&mem, 1232)), (FILETYPE_REGULAR, 6));
        // Missing, and a file used as a directory.
        assert_eq!(
            open(&mut os, &mut mem, 3, "nope", 0, RIGHT_FD_READ),
            Err(errno::NOENT)
        );
        assert_eq!(
            open(&mut os, &mut mem, 3, "notes.txt/x", 0, RIGHT_FD_READ),
            Err(errno::NOTDIR)
        );
        assert_eq!(
            open(
                &mut os,
                &mut mem,
                3,
                "notes.txt",
                O_CREAT | O_EXCL,
                RIGHT_FD_WRITE
            ),
            Err(errno::EXIST)
        );
    }

    #[test]
    fn directories_are_kept_apart_and_read_only_ones_stay_unchanged() {
        let (mut os, mut mem) = os();
        assert_eq!(
            open(&mut os, &mut mem, 3, "../ro/x", O_CREAT, RIGHT_FD_WRITE),
            Err(errno::NOTCAPABLE)
        );
        assert_eq!(
            open(&mut os, &mut mem, 3, "/etc/passwd", 0, RIGHT_FD_READ),
            Err(errno::NOTCAPABLE)
        );
        assert_eq!(
            open(&mut os, &mut mem, 4, "x", O_CREAT, RIGHT_FD_WRITE),
            Err(errno::NOTCAPABLE)
        );
        let n = path(&mut mem, "sub");
        assert_eq!(os.path_create_directory(&mem, 4, 0, n), errno::NOTCAPABLE);
        assert_eq!(os.path_create_directory(&mem, 3, 0, n), 0);
        assert_eq!(os.path_create_directory(&mem, 3, 0, n), errno::EXIST);
        open(&mut os, &mut mem, 3, "sub/a.txt", O_CREAT, RIGHT_FD_WRITE).unwrap();
        open(&mut os, &mut mem, 3, "b.txt", O_CREAT, RIGHT_FD_WRITE).unwrap();
        let n = path(&mut mem, "sub");
        assert_eq!(os.path_remove_directory(&mem, 3, 0, n), errno::NOTEMPTY);
        // Listing: `data` holds `b.txt` and `sub`, not what's in `sub`.
        let dir = open(&mut os, &mut mem, 3, ".", O_DIRECTORY, 0).unwrap();
        assert_eq!(os.fd_readdir(&mut mem, dir, 2000, 1000, 0, 1100), 0);
        let used = u32_at(&mem, 1100) as usize;
        let mut names = Vec::new();
        let mut at = 2000;
        while at < 2000 + used {
            let len = u32_at(&mem, at + 16) as usize;
            names.push((
                String::from_utf8(mem[at + 24..at + 24 + len].to_vec()).unwrap(),
                mem[at + 20],
            ));
            at += 24 + len;
        }
        assert_eq!(
            names,
            [
                ("b.txt".to_owned(), FILETYPE_REGULAR),
                ("sub".to_owned(), FILETYPE_DIRECTORY)
            ]
        );
        // A short buffer: as much as fits, all of it used.
        assert_eq!(os.fd_readdir(&mut mem, dir, 2000, 10, 0, 1100), 0);
        assert_eq!(u32_at(&mem, 1100), 10);
        // Renaming a directory moves what's in it.
        mem[100..104].copy_from_slice(b"moov");
        let n = path(&mut mem, "sub");
        assert_eq!(os.path_rename(&mem, 3, 0, n, 3, 100, 4), 0);
        assert_eq!(
            open(&mut os, &mut mem, 3, "moov/a.txt", 0, RIGHT_FD_READ).map(|_| ()),
            Ok(())
        );
        let a = path(&mut mem, "moov/a.txt");
        assert_eq!(os.path_unlink_file(&mem, 3, 0, a), 0);
        let m = path(&mut mem, "moov");
        assert_eq!(os.path_unlink_file(&mem, 3, 0, m), errno::ISDIR);
        assert_eq!(os.path_remove_directory(&mem, 3, 0, m), 0);
    }

    #[test]
    fn arguments_variables_and_the_directories_granted() {
        let (os, mut mem) = os();
        assert_eq!(os.args_sizes_get(&mut mem, 0, 4), 0);
        assert_eq!((u32_at(&mem, 0), u32_at(&mem, 4)), (2, 7));
        assert_eq!(os.args_get(&mut mem, 100, 200), 0);
        assert_eq!(&mem[200..207], b"prog\0x\0");
        assert_eq!(u32_at(&mem, 104), 205);
        assert_eq!(os.environ_get(&mut mem, 100, 200), 0);
        assert_eq!(&mem[200..211], b"HOME=/home\0");
        assert_eq!(os.fd_prestat_get(&mut mem, 4, 0), 0);
        assert_eq!(u32_at(&mem, 4), 2);
        assert_eq!(os.fd_prestat_dir_name(&mut mem, 4, 10, 2), 0);
        assert_eq!(&mem[10..12], b"ro");
        assert_eq!(os.fd_prestat_get(&mut mem, 5, 0), errno::BADF);
    }

    #[test]
    fn the_path_open_adapter_is_its_text() {
        assert_eq!(
            wat::parse_str(PATH_OPEN_ADAPTER_WAT).unwrap(),
            PATH_OPEN_ADAPTER
        );
    }

    #[test]
    fn sleeping_waits_for_the_clock() {
        let (os, mut mem) = os();
        let mut sub = [0u8; 48];
        sub[..8].copy_from_slice(&7u64.to_le_bytes());
        sub[16..20].copy_from_slice(&1u32.to_le_bytes());
        sub[24..32].copy_from_slice(&5_000u64.to_le_bytes());
        mem[..48].copy_from_slice(&sub);
        let time = std::cell::Cell::new(1_000u64);
        let mut waited = None;
        let r = os.poll_oneoff(
            &mut mem,
            0,
            100,
            1,
            200,
            &mut |_| time.get(),
            &mut |clock, at| {
                waited = Some((clock, at));
                time.set(at);
            },
        );
        assert_eq!(
            (r, waited, u32_at(&mem, 200), u64_at(&mem, 100)),
            (0, Some((1, 6_000)), 1, 7)
        );
    }
}
