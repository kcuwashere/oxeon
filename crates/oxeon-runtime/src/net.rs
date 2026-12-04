//! A program's connections (`std::net::TcpStream`): host functions of
//! Oxeon's own, imported from [`crate::NET_MODULE`], since WASI Preview 1
//! can't open a connection and Preview 2's sockets are only for components.
//!
//! Each returns a WASI error number (0 for none), so the library turns it
//! into an `io::Error` as it does a file's. The host blocks as `std::net`
//! does. Where a program may connect is its grants' `connect` list, checked
//! here before any name is looked up ([`crate::connect_allowed`]).

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::time::Duration;

use wasmtime::{Caller, Linker};

use crate::native::HostState;

/// The connections of one instance, and where it may connect.
#[derive(Default)]
pub(crate) struct NetState {
    /// Where it may connect: `host:port` or `host:*`.
    pub(crate) connect: Vec<String>,
    /// Where it may listen, the same way.
    pub(crate) listen: Vec<String>,
    /// By handle, less one: `None` once closed.
    streams: Vec<Option<Socket>>,
}

/// What a handle is: a connection, or a socket listening for them.
enum Socket {
    Stream(TcpStream),
    Listener(TcpListener),
}

impl NetState {
    /// A new handle for `socket`.
    fn add(&mut self, socket: Socket) -> u32 {
        self.streams.push(Some(socket));
        self.streams.len() as u32
    }
}

// WASI's error numbers.
const EACCES: i32 = 2;
const EADDRINUSE: i32 = 3;
const EADDRNOTAVAIL: i32 = 4;
const EAGAIN: i32 = 6;
const EBADF: i32 = 8;
const ECONNABORTED: i32 = 13;
const ECONNREFUSED: i32 = 14;
const ECONNRESET: i32 = 15;
const EFAULT: i32 = 21;
const EHOSTUNREACH: i32 = 23;
const EINVAL: i32 = 28;
const EIO: i32 = 29;
const ENETUNREACH: i32 = 40;
const ENOTCONN: i32 = 53;
const EPIPE: i32 = 64;
const ETIMEDOUT: i32 = 73;
/// Not WASI's: a name that couldn't be looked up, which Rust reports as
/// "failed to lookup address information".
pub(crate) const ELOOKUP: i32 = 1000;

/// The WASI error number for an error of the operating system's.
fn errno(e: &std::io::Error) -> i32 {
    match e.kind() {
        ErrorKind::PermissionDenied => EACCES,
        ErrorKind::ConnectionRefused => ECONNREFUSED,
        ErrorKind::ConnectionReset => ECONNRESET,
        ErrorKind::ConnectionAborted => ECONNABORTED,
        ErrorKind::NotConnected => ENOTCONN,
        ErrorKind::AddrInUse => EADDRINUSE,
        ErrorKind::AddrNotAvailable => EADDRNOTAVAIL,
        ErrorKind::BrokenPipe => EPIPE,
        ErrorKind::WouldBlock => EAGAIN,
        ErrorKind::TimedOut => ETIMEDOUT,
        ErrorKind::InvalidInput => EINVAL,
        ErrorKind::HostUnreachable => EHOSTUNREACH,
        ErrorKind::NetworkUnreachable => ENETUNREACH,
        _ => EIO,
    }
}

/// The exported memory's bytes `[at, at + len)`, if they're all in it.
fn read_bytes(caller: &mut Caller<'_, HostState>, at: i32, len: i32) -> Option<Vec<u8>> {
    let memory = caller.get_export("memory")?.into_memory()?;
    let mut bytes = vec![0; len as u32 as usize];
    memory.read(&*caller, at as u32 as usize, &mut bytes).ok()?;
    Some(bytes)
}

fn write_bytes(caller: &mut Caller<'_, HostState>, at: i32, bytes: &[u8]) -> bool {
    caller
        .get_export("memory")
        .and_then(wasmtime::Extern::into_memory)
        .is_some_and(|m| m.write(&mut *caller, at as u32 as usize, bytes).is_ok())
}

fn write_u32(caller: &mut Caller<'_, HostState>, at: i32, value: u32) -> bool {
    write_bytes(caller, at, &value.to_le_bytes())
}

/// The open socket `handle`.
fn socket<'a>(caller: &'a mut Caller<'_, HostState>, handle: i32) -> Option<&'a mut Socket> {
    let i = (handle as u32 as usize).checked_sub(1)?;
    caller.data_mut().net.streams.get_mut(i)?.as_mut()
}

/// The open connection `handle` (not a listener).
fn stream<'a>(caller: &'a mut Caller<'_, HostState>, handle: i32) -> Option<&'a mut TcpStream> {
    match socket(caller, handle)? {
        Socket::Stream(s) => Some(s),
        Socket::Listener(_) => None,
    }
}

/// The functions, added to a program's linker.
pub(crate) fn add_to_linker(linker: &mut Linker<HostState>) -> wasmtime::Result<()> {
    let m = crate::NET_MODULE;
    // `tcp_connect(addr, len, out)`: connects to `host:port` (the text at
    // `addr`), if the grants list it, and writes the connection's handle
    // at `out`.
    linker.func_wrap(
        m,
        "tcp_connect",
        |mut caller: Caller<'_, HostState>, addr: i32, len: i32, out: i32| -> i32 {
            let Some(text) = read_bytes(&mut caller, addr, len) else {
                return EFAULT;
            };
            let Ok(text) = String::from_utf8(text) else {
                return EINVAL;
            };
            if !crate::connect_allowed(&text, &caller.data().net.connect) {
                return EACCES;
            }
            let addrs: Vec<std::net::SocketAddr> =
                match std::net::ToSocketAddrs::to_socket_addrs(text.as_str()) {
                    Ok(a) => a.collect(),
                    Err(_) => return ELOOKUP,
                };
            let stream = match TcpStream::connect(&addrs[..]) {
                Ok(s) => s,
                Err(e) => return errno(&e),
            };
            let handle = caller.data_mut().net.add(Socket::Stream(stream));
            if !write_u32(&mut caller, out, handle) {
                return EFAULT;
            }
            0
        },
    )?;
    // `tcp_read(h, buf, len, out)`: reads at most `len` bytes into `buf`,
    // and how many at `out` (0 at the end).
    linker.func_wrap(
        m,
        "tcp_read",
        |mut caller: Caller<'_, HostState>, h: i32, buf: i32, len: i32, out: i32| -> i32 {
            let mut bytes = vec![0; (len as u32 as usize).min(1 << 20)];
            let Some(s) = stream(&mut caller, h) else {
                return EBADF;
            };
            let n = match s.read(&mut bytes) {
                Ok(n) => n,
                Err(e) => return errno(&e),
            };
            if !write_bytes(&mut caller, buf, &bytes[..n]) || !write_u32(&mut caller, out, n as u32)
            {
                return EFAULT;
            }
            0
        },
    )?;
    // `tcp_write(h, buf, len, out)`: writes some of the `len` bytes at
    // `buf`, and how many at `out`.
    linker.func_wrap(
        m,
        "tcp_write",
        |mut caller: Caller<'_, HostState>, h: i32, buf: i32, len: i32, out: i32| -> i32 {
            let Some(bytes) = read_bytes(&mut caller, buf, len) else {
                return EFAULT;
            };
            let Some(s) = stream(&mut caller, h) else {
                return EBADF;
            };
            let n = match s.write(&bytes) {
                Ok(n) => n,
                Err(e) => return errno(&e),
            };
            if !write_u32(&mut caller, out, n as u32) {
                return EFAULT;
            }
            0
        },
    )?;
    // `tcp_listen(addr, len, out)`: listens at `host:port` (the text at
    // `addr`), if the grants list it, and writes the listener's handle at
    // `out`.
    linker.func_wrap(
        m,
        "tcp_listen",
        |mut caller: Caller<'_, HostState>, addr: i32, len: i32, out: i32| -> i32 {
            let Some(text) = read_bytes(&mut caller, addr, len) else {
                return EFAULT;
            };
            let Ok(text) = String::from_utf8(text) else {
                return EINVAL;
            };
            if !crate::connect_allowed(&text, &caller.data().net.listen) {
                return EACCES;
            }
            let addrs: Vec<std::net::SocketAddr> =
                match std::net::ToSocketAddrs::to_socket_addrs(text.as_str()) {
                    Ok(a) => a.collect(),
                    Err(_) => return ELOOKUP,
                };
            let listener = match TcpListener::bind(&addrs[..]) {
                Ok(l) => l,
                Err(e) => return errno(&e),
            };
            let handle = caller.data_mut().net.add(Socket::Listener(listener));
            if !write_u32(&mut caller, out, handle) {
                return EFAULT;
            }
            0
        },
    )?;
    // `tcp_accept(h, out, buf, len, out_len)`: waits for a connection on
    // the listener `h`; writes its handle at `out`, and the address it's
    // from, as text, in `buf` (at most `len` bytes) and its length at
    // `out_len`.
    linker.func_wrap(
        m,
        "tcp_accept",
        |mut caller: Caller<'_, HostState>,
         h: i32,
         out: i32,
         buf: i32,
         len: i32,
         out_len: i32|
         -> i32 {
            let accepted = match socket(&mut caller, h) {
                Some(Socket::Listener(l)) => l.accept(),
                Some(Socket::Stream(_)) => return EINVAL,
                None => return EBADF,
            };
            let (stream, from) = match accepted {
                Ok(a) => a,
                Err(e) => return errno(&e),
            };
            let text = from.to_string();
            if text.len() > len as u32 as usize {
                return EINVAL;
            }
            let handle = caller.data_mut().net.add(Socket::Stream(stream));
            if !write_u32(&mut caller, out, handle)
                || !write_bytes(&mut caller, buf, text.as_bytes())
                || !write_u32(&mut caller, out_len, text.len() as u32)
            {
                return EFAULT;
            }
            0
        },
    )?;
    // `tcp_shutdown(h, how)`: 0 reading, 1 writing, 2 both.
    linker.func_wrap(
        m,
        "tcp_shutdown",
        |mut caller: Caller<'_, HostState>, h: i32, how: i32| -> i32 {
            let how = match how {
                0 => Shutdown::Read,
                1 => Shutdown::Write,
                2 => Shutdown::Both,
                _ => return EINVAL,
            };
            match stream(&mut caller, h).map(|s| s.shutdown(how)) {
                None => EBADF,
                Some(Ok(())) => 0,
                Some(Err(e)) => errno(&e),
            }
        },
    )?;
    // `tcp_close(h)`: closes the connection; the handle is never reused.
    linker.func_wrap(
        m,
        "tcp_close",
        |mut caller: Caller<'_, HostState>, h: i32| -> i32 {
            let i = (h as u32 as usize).wrapping_sub(1);
            match caller
                .data_mut()
                .net
                .streams
                .get_mut(i)
                .and_then(Option::take)
            {
                Some(_) => 0,
                None => EBADF,
            }
        },
    )?;
    // `tcp_set_timeout(h, which, nanos)`: reading's (0) or writing's (1)
    // timeout; 0 for none.
    linker.func_wrap(
        m,
        "tcp_set_timeout",
        |mut caller: Caller<'_, HostState>, h: i32, which: i32, nanos: i64| -> i32 {
            let timeout = (nanos != 0).then(|| Duration::from_nanos(nanos as u64));
            let Some(s) = stream(&mut caller, h) else {
                return EBADF;
            };
            let set = match which {
                0 => s.set_read_timeout(timeout),
                1 => s.set_write_timeout(timeout),
                _ => return EINVAL,
            };
            set.map_or_else(|e| errno(&e), |()| 0)
        },
    )?;
    // `tcp_addr(h, peer, buf, len, out)`: the address of the other end
    // (`peer` 1) or of this one, as text, in `buf` (at most `len` bytes),
    // and its length at `out`.
    linker.func_wrap(
        m,
        "tcp_addr",
        |mut caller: Caller<'_, HostState>,
         h: i32,
         peer: i32,
         buf: i32,
         len: i32,
         out: i32|
         -> i32 {
            let addr = match socket(&mut caller, h) {
                None => return EBADF,
                Some(Socket::Stream(s)) if peer == 1 => s.peer_addr(),
                Some(Socket::Stream(s)) => s.local_addr(),
                Some(Socket::Listener(_)) if peer == 1 => return ENOTCONN,
                Some(Socket::Listener(l)) => l.local_addr(),
            };
            let text = match addr {
                Ok(a) => a.to_string(),
                Err(e) => return errno(&e),
            };
            if text.len() > len as u32 as usize {
                return EINVAL;
            }
            if !write_bytes(&mut caller, buf, text.as_bytes())
                || !write_u32(&mut caller, out, text.len() as u32)
            {
                return EFAULT;
            }
            0
        },
    )?;
    Ok(())
}
