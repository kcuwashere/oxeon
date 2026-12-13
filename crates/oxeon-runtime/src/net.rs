//! A program's sockets (`std::net`'s `TcpStream`, `TcpListener` and
//! `UdpSocket`): host functions of
//! Oxeon's own, imported from [`crate::NET_MODULE`], since WASI Preview 1
//! can't open a connection and Preview 2's sockets are only for components.
//!
//! Each returns a WASI error number (0 for none), so the library turns it
//! into an `io::Error` as it does a file's. The host blocks as `std::net`
//! does. Where a program may connect is its grants' `connect` list, checked
//! here before any name is looked up ([`crate::connect_allowed`]).
//!
//! UDP uses the same two lists: binding a socket is listening (anyone may
//! send to it, as anyone may connect to a listener), so it needs `listen`;
//! sending is reaching out, so it needs `connect`, except to an address the
//! socket has heard from, as an accepted connection answers whoever opened
//! it.

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use wasmtime::{Caller, Linker};

use crate::native::{GuestMemory, HostState};

/// A program's connections, and where it may connect. Its threads share
/// them (a clone is the same table): the table is locked only to find a
/// socket, not while it's used, so one thread waiting to read doesn't hold
/// up the others.
#[derive(Default, Clone)]
pub(crate) struct NetState {
    /// Where it may connect: `host:port` or `host:*`.
    pub(crate) connect: Vec<String>,
    /// Where it may listen, the same way.
    pub(crate) listen: Vec<String>,
    /// By handle, less one: `None` once closed.
    streams: Arc<Mutex<Vec<Option<Arc<Socket>>>>>,
    /// The programs it runs (`std::process::Command`), shared the same way.
    pub(crate) processes: crate::process::ProcessState,
    /// What it may do with the terminal (`crossterm::terminal`).
    pub(crate) terminal: crate::term::TermState,
    /// The host extensions it was granted, each with its state for this
    /// program, which its threads share: by the index their functions
    /// were linked with (`extensions.rs`).
    pub(crate) extensions: Arc<Vec<(String, Mutex<oxeon_host::State>)>>,
    /// An editor plugin's bounds: no call waits longer than they allow,
    /// and a plugin reaches neither the editor's ports nor, through a name,
    /// this machine (`None` for a program).
    /// Its children's too ([`crate::process::ProcessState::plugin`]).
    pub(crate) plugin: Option<Arc<crate::PluginWaits>>,
}

/// A socket's read and write timeouts (`write` picks which).
trait Timeouts {
    fn timeout(&self, write: bool) -> std::io::Result<Option<Duration>>;
    fn set_timeout(&self, write: bool, timeout: Option<Duration>) -> std::io::Result<()>;
}

impl Timeouts for TcpStream {
    fn timeout(&self, write: bool) -> std::io::Result<Option<Duration>> {
        if write {
            self.write_timeout()
        } else {
            self.read_timeout()
        }
    }

    fn set_timeout(&self, write: bool, timeout: Option<Duration>) -> std::io::Result<()> {
        if write {
            self.set_write_timeout(timeout)
        } else {
            self.set_read_timeout(timeout)
        }
    }
}

impl Timeouts for UdpSocket {
    fn timeout(&self, write: bool) -> std::io::Result<Option<Duration>> {
        if write {
            self.write_timeout()
        } else {
            self.read_timeout()
        }
    }

    fn set_timeout(&self, write: bool, timeout: Option<Duration>) -> std::io::Result<()> {
        if write {
            self.set_write_timeout(timeout)
        } else {
            self.set_read_timeout(timeout)
        }
    }
}

/// What a handle is: a connection, a socket listening for them, or a UDP
/// socket.
enum Socket {
    Stream(TcpStream),
    /// With, for an editor plugin's, the port it took from the editor
    /// ([`crate::PluginBounds::ports`]), given back when it closes (kept
    /// for its `Drop`).
    Listener(TcpListener, #[allow(dead_code)] Option<PortHeld>),
    Udp(UdpSocket, Arc<Mutex<Heard>>),
    /// TLS over a connection the program opened (`native_tls`): one
    /// thread at a time reads or writes it.
    #[cfg(feature = "tls")]
    Tls(Box<Mutex<crate::tls::Stream>>),
}

/// A port a plugin's listener took from the editor's
/// [`crate::PluginPorts`]: given back when the listener is dropped.
struct PortHeld {
    port: u16,
    ports: Arc<dyn crate::PluginPorts>,
}

impl Drop for PortHeld {
    fn drop(&mut self) {
        self.ports.give_back(self.port);
    }
}

/// The addresses a UDP socket has received from, which it may answer
/// without a `connect` grant: the most recent [`Heard::MAX`], so a flood
/// of senders can't grow it. Clones of the socket share it.
#[derive(Default)]
struct Heard {
    /// Each address, and when it was last heard from.
    at: HashMap<SocketAddr, u64>,
    clock: u64,
}

impl Heard {
    const MAX: usize = 1024;

    fn add(&mut self, from: SocketAddr) {
        self.clock += 1;
        if self.at.len() >= Self::MAX && !self.at.contains_key(&from) {
            let oldest = self.at.iter().min_by_key(|(_, t)| **t).map(|(a, _)| *a);
            if let Some(oldest) = oldest {
                self.at.remove(&oldest);
            }
        }
        self.at.insert(from, self.clock);
    }
}

impl NetState {
    pub(crate) fn new(
        connect: Vec<String>,
        listen: Vec<String>,
        processes: crate::process::ProcessState,
    ) -> NetState {
        NetState {
            connect,
            listen,
            streams: Arc::default(),
            processes,
            terminal: Default::default(),
            extensions: Arc::default(),
            plugin: None,
        }
    }

    /// The timeout a socket gets when the program asks for `asked`: for a
    /// plugin, never longer than its bound (nor none).
    fn timeout(&self, asked: Option<Duration>) -> Option<Duration> {
        match &self.plugin {
            None => asked,
            Some(p) => Some(asked.map_or(p.bounds.wait, |t| t.min(p.bounds.wait))),
        }
    }

    /// Of `addrs`, what `text` was looked up as to connect to, those the
    /// program may reach: for a plugin, a loopback address only through a
    /// grant naming this machine (`crate::plugin_may_reach`).
    fn reachable(&self, text: &str, addrs: Vec<SocketAddr>) -> Result<Vec<SocketAddr>, i32> {
        if self.plugin.is_none() {
            return Ok(addrs);
        }
        let kept: Vec<SocketAddr> = addrs
            .into_iter()
            .filter(|a| crate::plugin_may_reach(text, &self.connect, *a))
            .collect();
        if kept.is_empty() {
            Err(EACCES)
        } else {
            Ok(kept)
        }
    }

    /// Whether a plugin is refused listening at one of `addrs`: the
    /// editor's own ports.
    fn reserved(&self, addrs: &[SocketAddr]) -> bool {
        self.plugin.as_ref().is_some_and(|p| {
            addrs
                .iter()
                .any(|a| p.bounds.reserved_ports.contains(&a.port()))
        })
    }

    /// Takes `port` from the editor for a plugin's listener: `Ok(None)`
    /// for a program, or a plugin the editor shares no ports with; EACCES
    /// if one of the editor's sessions holds it.
    fn take_port(&self, port: u16) -> Result<Option<PortHeld>, i32> {
        let Some(ports) = self.plugin.as_ref().and_then(|p| p.bounds.ports.as_ref()) else {
            return Ok(None);
        };
        if !ports.0.take(port) {
            return Err(EACCES);
        }
        Ok(Some(PortHeld {
            port,
            ports: ports.0.clone(),
        }))
    }

    /// Listens at `text` (`host:port`), if the grants list it: the
    /// listener's handle. A plugin's is refused the editor's ports and its
    /// sessions' (an explicit port taken before binding, so a session
    /// never connects to it meanwhile; port 0's once bound), and doesn't
    /// block: `tcp_accept` waits for it within the bound.
    fn listen(&self, text: &str) -> Result<u32, i32> {
        if !crate::connect_allowed(text, &self.listen) {
            return Err(EACCES);
        }
        let addrs = to_addrs(text, self.plugin.as_deref())?;
        if self.reserved(&addrs) {
            return Err(EACCES);
        }
        // (Every address `host:port` is looked up as has its port.)
        let asked = addrs.first().map_or(0, |a| a.port());
        let early = if asked == 0 {
            None
        } else {
            self.take_port(asked)?
        };
        let listener = TcpListener::bind(&addrs[..])
            .and_then(|l| l.set_nonblocking(self.plugin.is_some()).map(|()| l))
            .map_err(|e| errno(&e))?;
        let held = match early {
            Some(held) => Some(held),
            None if asked == 0 => {
                let port = listener.local_addr().map_err(|e| errno(&e))?.port();
                self.take_port(port)?
            }
            None => None,
        };
        Ok(self.add(Socket::Listener(listener, held)))
    }

    /// A socket's timeouts as a plugin's start: its bound.
    fn bound_stream(&self, s: &TcpStream) -> std::io::Result<()> {
        if let Some(p) = &self.plugin {
            s.set_read_timeout(Some(p.bounds.wait))?;
            s.set_write_timeout(Some(p.bounds.wait))?;
        }
        Ok(())
    }

    /// Runs `op`, reading (`write` false) or writing the socket `s`: for a
    /// plugin, with the socket's timeout for it cut to what's left of the
    /// call ([`crate::PluginWaits::wait`]) and put back after.
    fn within_call<T>(
        &self,
        s: &impl Timeouts,
        write: bool,
        op: impl FnOnce() -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        let Some(p) = &self.plugin else {
            return op();
        };
        let standing = s.timeout(write)?;
        let cut = p.within(standing.unwrap_or(p.bounds.wait));
        if standing == Some(cut) {
            return op();
        }
        s.set_timeout(write, Some(cut))?;
        let done = op();
        let _ = s.set_timeout(write, standing);
        done
    }

    fn table(&self) -> std::sync::MutexGuard<'_, Vec<Option<Arc<Socket>>>> {
        self.streams.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A new handle for `socket`.
    fn add(&self, socket: Socket) -> u32 {
        let mut table = self.table();
        table.push(Some(Arc::new(socket)));
        table.len() as u32
    }

    /// The open socket `handle`.
    fn get(&self, handle: i32) -> Option<Arc<Socket>> {
        let i = (handle as u32 as usize).checked_sub(1)?;
        self.table().get(i)?.clone()
    }

    /// Closes `handle` (a thread using it meanwhile finishes first);
    /// false if it wasn't open.
    fn close(&self, handle: i32) -> bool {
        let i = (handle as u32 as usize).wrapping_sub(1);
        self.table().get_mut(i).and_then(Option::take).is_some()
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

/// The exported memory's bytes `[at, at + len)`, if they're all in it
/// (checked before anything is allocated for them).
pub(crate) fn read_bytes(caller: &mut Caller<'_, HostState>, at: i32, len: i32) -> Option<Vec<u8>> {
    let memory = GuestMemory::of(caller)?;
    let end = (at as u32 as usize).checked_add(len as u32 as usize)?;
    if end > memory.size(&*caller) {
        return None;
    }
    let mut bytes = vec![0; len as u32 as usize];
    memory
        .read(&*caller, at as u32 as usize, &mut bytes)
        .then_some(bytes)
}

pub(crate) fn write_bytes(caller: &mut Caller<'_, HostState>, at: i32, bytes: &[u8]) -> bool {
    GuestMemory::of(caller).is_some_and(|m| m.write(&mut *caller, at as u32 as usize, bytes))
}

pub(crate) fn write_u32(caller: &mut Caller<'_, HostState>, at: i32, value: u32) -> bool {
    write_bytes(caller, at, &value.to_le_bytes())
}

/// The open socket `handle`.
fn socket(caller: &Caller<'_, HostState>, handle: i32) -> Option<Arc<Socket>> {
    caller.data().net.get(handle)
}

/// The open connection `handle` (not a listener).
fn stream(caller: &Caller<'_, HostState>, handle: i32) -> Option<Arc<Socket>> {
    socket(caller, handle).filter(|s| matches!(**s, Socket::Stream(_)))
}

/// The open UDP socket `handle`, and whom it has heard from.
fn udp(caller: &Caller<'_, HostState>, handle: i32) -> Option<(Arc<Socket>, Arc<Mutex<Heard>>)> {
    let s = socket(caller, handle)?;
    let heard = match &*s {
        Socket::Udp(_, heard) => heard.clone(),
        _ => return None,
    };
    Some((s, heard))
}

impl Socket {
    /// The connection (a socket [`stream`] found).
    fn tcp(&self) -> &TcpStream {
        match self {
            Socket::Stream(s) => s,
            _ => unreachable!("found as a stream"),
        }
    }

    /// The UDP socket (a socket [`udp`] found).
    fn udp(&self) -> &UdpSocket {
        match self {
            Socket::Udp(s, _) => s,
            _ => unreachable!("found as a UDP socket"),
        }
    }
}

/// The text at `[at, at + len)`, as UTF-8.
fn read_text(caller: &mut Caller<'_, HostState>, at: i32, len: i32) -> Result<String, i32> {
    let bytes = read_bytes(caller, at, len).ok_or(EFAULT)?;
    String::from_utf8(bytes).map_err(|_| EINVAL)
}

/// Where `host:port` (`text`) is, if the grants list it, as Rust's
/// `ToSocketAddrs` gives it: the first address it looks up.
fn lookup(
    text: &str,
    grants: &[String],
    plugin: Option<&crate::PluginWaits>,
) -> Result<Vec<SocketAddr>, i32> {
    if !crate::connect_allowed(text, grants) {
        return Err(EACCES);
    }
    to_addrs(text, plugin)
}

/// What `text` (`host:port`) is looked up as: for a plugin, within its
/// bound and its call (a lookup can wait on a slow resolver), ETIMEDOUT
/// past it.
fn to_addrs(text: &str, plugin: Option<&crate::PluginWaits>) -> Result<Vec<SocketAddr>, i32> {
    let look = |text: String| -> Result<Vec<SocketAddr>, i32> {
        let addrs: Vec<SocketAddr> = std::net::ToSocketAddrs::to_socket_addrs(text.as_str())
            .map_err(|_| ELOOKUP)?
            .collect();
        if addrs.is_empty() {
            Err(ELOOKUP)
        } else {
            Ok(addrs)
        }
    };
    let Some(p) = plugin else {
        return look(text.to_owned());
    };
    let (send, recv) = std::sync::mpsc::channel();
    let text = text.to_owned();
    std::thread::Builder::new()
        .name("oxeon-plugin-lookup".to_owned())
        .spawn(move || {
            let _ = send.send(look(text));
        })
        .map_err(|_| EAGAIN)?;
    recv.recv_timeout(p.wait()).unwrap_or(Err(ETIMEDOUT))
}

/// Where a UDP socket may send to `text`: an address its grants' `connect`
/// list, or one it has heard from (an address, not a name, so nothing is
/// looked up for it).
fn send_target(text: &str, net: &NetState, heard: &Mutex<Heard>) -> Result<SocketAddr, i32> {
    if let Ok(addr) = text.parse::<SocketAddr>() {
        let heard = heard.lock().unwrap_or_else(|e| e.into_inner());
        if heard.at.contains_key(&addr) {
            return Ok(addr);
        }
    }
    let addrs = lookup(text, &net.connect, net.plugin.as_deref())?;
    net.reachable(text, addrs).map(|a| a[0])
}

/// A socket address as the library passes it: its version (4 or 6), a
/// byte of nothing, its port (little-endian), and the address's bytes (an
/// IPv4 address in the first 4 of 16).
const ADDR_BYTES: usize = 20;

fn addr_to_bytes(addr: SocketAddr) -> [u8; ADDR_BYTES] {
    let mut b = [0; ADDR_BYTES];
    b[2..4].copy_from_slice(&addr.port().to_le_bytes());
    match addr.ip() {
        std::net::IpAddr::V4(ip) => {
            b[0] = 4;
            b[4..8].copy_from_slice(&ip.octets());
        }
        std::net::IpAddr::V6(ip) => {
            b[0] = 6;
            b[4..20].copy_from_slice(&ip.octets());
        }
    }
    b
}

fn addr_from_bytes(b: &[u8]) -> Option<SocketAddr> {
    let port = u16::from_le_bytes([b[2], b[3]]);
    let ip: std::net::IpAddr = match b[0] {
        4 => <[u8; 4]>::try_from(&b[4..8]).ok()?.into(),
        6 => <[u8; 16]>::try_from(&b[4..20]).ok()?.into(),
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

/// Sends `bytes` from the UDP socket `h` to `to` (`None`: the address it's
/// connected to), and writes how many went at `out`.
fn udp_send(
    caller: &mut Caller<'_, HostState>,
    h: i32,
    bytes: &[u8],
    to: Option<Result<SocketAddr, String>>,
    out: i32,
) -> i32 {
    let Some((s, heard)) = udp(caller, h) else {
        return EBADF;
    };
    let to = match to {
        None => None,
        Some(Ok(addr)) => {
            let heard_from = heard
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .at
                .contains_key(&addr);
            if !heard_from && !crate::connect_allowed(&addr.to_string(), &caller.data().net.connect)
            {
                return EACCES;
            }
            Some(addr)
        }
        Some(Err(text)) => match send_target(&text, &caller.data().net, &heard) {
            Ok(addr) => Some(addr),
            Err(e) => return e,
        },
    };
    let sent = caller.data().net.within_call(s.udp(), true, || match to {
        None => s.udp().send(bytes),
        Some(to) => s.udp().send_to(bytes, to),
    });
    match sent {
        Ok(n) if write_u32(caller, out, n as u32) => 0,
        Ok(_) => EFAULT,
        Err(e) => errno(&e),
    }
}

/// The TLS stream `s`, even if a thread panicked holding it.
#[cfg(feature = "tls")]
fn lock<T>(s: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

/// A new handle for the TLS stream `s`.
#[cfg(feature = "tls")]
pub(crate) fn add_tls(caller: &Caller<'_, HostState>, s: crate::tls::Stream) -> u32 {
    caller.data().net.add(Socket::Tls(Box::new(Mutex::new(s))))
}

/// A copy of the connection `handle` (not a listener, a UDP socket or
/// TLS): what TLS runs over.
#[cfg(feature = "tls")]
pub(crate) fn tcp_copy(caller: &Caller<'_, HostState>, handle: i32) -> Result<TcpStream, i32> {
    let s = stream(caller, handle).ok_or(EBADF)?;
    s.tcp().try_clone().map_err(|e| errno(&e))
}

/// Connects to the first of `addrs` that answers, as `TcpStream::connect`
/// does, but waiting no longer than `wait` in all.
fn connect_within(addrs: &[SocketAddr], wait: Duration) -> std::io::Result<TcpStream> {
    let deadline = std::time::Instant::now() + wait;
    let mut last = std::io::Error::new(ErrorKind::InvalidInput, "no address to connect to");
    for addr in addrs {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        match TcpStream::connect_timeout(addr, left) {
            Ok(s) => return Ok(s),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Waits for a connection on `l` (which doesn't block) no longer than
/// `wait`: `TimedOut` past it.
fn accept_within(l: &TcpListener, wait: Duration) -> std::io::Result<(TcpStream, SocketAddr)> {
    let deadline = std::time::Instant::now() + wait;
    loop {
        match l.accept() {
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                let now = std::time::Instant::now();
                if now >= deadline {
                    return Err(ErrorKind::TimedOut.into());
                }
                std::thread::sleep((deadline - now).min(Duration::from_millis(5)));
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            other => return other,
        }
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
            let addrs = match to_addrs(&text, caller.data().net.plugin.as_deref()) {
                Ok(a) => a,
                Err(e) => return e,
            };
            let net = &caller.data().net;
            let addrs = match net.reachable(&text, addrs) {
                Ok(a) => a,
                Err(e) => return e,
            };
            let stream = match &net.plugin {
                None => TcpStream::connect(&addrs[..]),
                // Each address in turn, as `connect` tries them, within
                // the bound.
                Some(p) => connect_within(&addrs, p.wait()),
            };
            let stream = match stream.and_then(|s| net.bound_stream(&s).map(|()| s)) {
                Ok(s) => s,
                Err(e) => return errno(&e),
            };
            let handle = caller.data().net.add(Socket::Stream(stream));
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
            let Some(s) = socket(&caller, h) else {
                return EBADF;
            };
            let net = &caller.data().net;
            let read = match &*s {
                Socket::Stream(s) => net.within_call(s, false, || (&*s).read(&mut bytes)),
                #[cfg(feature = "tls")]
                Socket::Tls(s) => {
                    let mut s = lock(s);
                    s.sock
                        .try_clone()
                        .and_then(|sock| net.within_call(&sock, false, || s.read(&mut bytes)))
                }
                _ => return EBADF,
            };
            let n = match read {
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
            let Some(s) = socket(&caller, h) else {
                return EBADF;
            };
            let net = &caller.data().net;
            let written = match &*s {
                Socket::Stream(s) => net.within_call(s, true, || (&*s).write(&bytes)),
                // Sent as it's written, as a connection's bytes are.
                #[cfg(feature = "tls")]
                Socket::Tls(s) => {
                    let mut s = lock(s);
                    s.sock.try_clone().and_then(|sock| {
                        net.within_call(&sock, true, || {
                            s.write(&bytes).and_then(|n| s.flush().map(|()| n))
                        })
                    })
                }
                _ => return EBADF,
            };
            let n = match written {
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
            let handle = match caller.data().net.listen(&text) {
                Ok(h) => h,
                Err(e) => return e,
            };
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
            let Some(socket) = socket(&caller, h) else {
                return EBADF;
            };
            let net = &caller.data().net;
            let accepted = match (&*socket, &net.plugin) {
                (Socket::Listener(l, _), None) => l.accept(),
                (Socket::Listener(l, _), Some(p)) => {
                    accept_within(l, p.wait()).and_then(|(s, from)| {
                        s.set_nonblocking(false)?;
                        net.bound_stream(&s)?;
                        Ok((s, from))
                    })
                }
                _ => return EINVAL,
            };
            let (stream, from) = match accepted {
                Ok(a) => a,
                Err(e) => return errno(&e),
            };
            let text = from.to_string();
            if text.len() > len as u32 as usize {
                return EINVAL;
            }
            let handle = caller.data().net.add(Socket::Stream(stream));
            if !write_u32(&mut caller, out, handle)
                || !write_bytes(&mut caller, buf, text.as_bytes())
                || !write_u32(&mut caller, out_len, text.len() as u32)
            {
                return EFAULT;
            }
            0
        },
    )?;
    // `tcp_clone(h, out)`: another handle to the connection or UDP socket
    // `h`, at `out`.
    linker.func_wrap(
        m,
        "tcp_clone",
        |mut caller: Caller<'_, HostState>, h: i32, out: i32| -> i32 {
            let Some(s) = socket(&caller, h) else {
                return EBADF;
            };
            let copy = match &*s {
                Socket::Stream(s) => s.try_clone().map(Socket::Stream),
                Socket::Udp(s, heard) => s.try_clone().map(|c| Socket::Udp(c, heard.clone())),
                Socket::Listener(..) => return EINVAL,
                #[cfg(feature = "tls")]
                Socket::Tls(_) => return EINVAL,
            };
            let copy = match copy {
                Ok(c) => c,
                Err(e) => return errno(&e),
            };
            let handle = caller.data().net.add(copy);
            if !write_u32(&mut caller, out, handle) {
                return EFAULT;
            }
            0
        },
    )?;
    // `tcp_shutdown(h, how)`: 0 reading, 1 writing, 2 both. On TLS, says
    // it's done (`close_notify`), whatever `how`.
    linker.func_wrap(
        m,
        "tcp_shutdown",
        |caller: Caller<'_, HostState>, h: i32, how: i32| -> i32 {
            #[cfg(feature = "tls")]
            if let Some(s) = socket(&caller, h)
                && let Socket::Tls(s) = &*s
            {
                return crate::tls::close_notify(&mut lock(s)).map_or_else(|e| errno(&e), |()| 0);
            }
            let how = match how {
                0 => Shutdown::Read,
                1 => Shutdown::Write,
                2 => Shutdown::Both,
                _ => return EINVAL,
            };
            match stream(&caller, h).map(|s| s.tcp().shutdown(how)) {
                None => EBADF,
                Some(Ok(())) => 0,
                Some(Err(e)) => errno(&e),
            }
        },
    )?;
    // `tcp_close(h)`: closes the socket (of any kind); the handle is never
    // reused.
    linker.func_wrap(
        m,
        "tcp_close",
        |caller: Caller<'_, HostState>, h: i32| -> i32 {
            if caller.data().net.close(h) { 0 } else { EBADF }
        },
    )?;
    // `tcp_set_timeout(h, which, nanos)`: reading's (0) or writing's (1)
    // timeout; 0 for none.
    linker.func_wrap(
        m,
        "tcp_set_timeout",
        |caller: Caller<'_, HostState>, h: i32, which: i32, nanos: i64| -> i32 {
            let timeout = (nanos != 0).then(|| Duration::from_nanos(nanos as u64));
            let timeout = caller.data().net.timeout(timeout);
            let Some(s) = stream(&caller, h) else {
                return EBADF;
            };
            let set = match which {
                0 => s.tcp().set_read_timeout(timeout),
                1 => s.tcp().set_write_timeout(timeout),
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
            let Some(socket) = socket(&caller, h) else {
                return EBADF;
            };
            let addr = match &*socket {
                Socket::Stream(s) if peer == 1 => s.peer_addr(),
                Socket::Stream(s) => s.local_addr(),
                Socket::Listener(..) if peer == 1 => return ENOTCONN,
                Socket::Listener(l, _) => l.local_addr(),
                Socket::Udp(s, _) if peer == 1 => s.peer_addr(),
                Socket::Udp(s, _) => s.local_addr(),
                #[cfg(feature = "tls")]
                Socket::Tls(_) => return EINVAL,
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
    // `udp_bind(addr, len, out)`: a UDP socket at `host:port` (the text at
    // `addr`), if the grants' `listen` lists it, its handle at `out`.
    linker.func_wrap(
        m,
        "udp_bind",
        |mut caller: Caller<'_, HostState>, addr: i32, len: i32, out: i32| -> i32 {
            let text = match read_text(&mut caller, addr, len) {
                Ok(t) => t,
                Err(e) => return e,
            };
            let net = &caller.data().net;
            let addrs = match lookup(&text, &net.listen, net.plugin.as_deref()) {
                Ok(a) => a,
                Err(e) => return e,
            };
            if net.reserved(&addrs) {
                return EACCES;
            }
            let bounded = |s: &UdpSocket| match &net.plugin {
                None => Ok(()),
                Some(p) => s
                    .set_read_timeout(Some(p.bounds.wait))
                    .and_then(|()| s.set_write_timeout(Some(p.bounds.wait))),
            };
            let socket = match UdpSocket::bind(&addrs[..]).and_then(|s| bounded(&s).map(|()| s)) {
                Ok(s) => s,
                Err(e) => return errno(&e),
            };
            let handle = caller.data().net.add(Socket::Udp(socket, Arc::default()));
            if !write_u32(&mut caller, out, handle) {
                return EFAULT;
            }
            0
        },
    )?;
    // `udp_connect(h, addr, len)`: sends to `host:port` (the text at `addr`)
    // by default, and receives only from it.
    linker.func_wrap(
        m,
        "udp_connect",
        |mut caller: Caller<'_, HostState>, h: i32, addr: i32, len: i32| -> i32 {
            let text = match read_text(&mut caller, addr, len) {
                Ok(t) => t,
                Err(e) => return e,
            };
            let Some((s, heard)) = udp(&caller, h) else {
                return EBADF;
            };
            let to = match send_target(&text, &caller.data().net, &heard) {
                Ok(a) => a,
                Err(e) => return e,
            };
            s.udp().connect(to).map_or_else(|e| errno(&e), |()| 0)
        },
    )?;
    // `udp_send(h, buf, len, addr, addr_len, out)`: sends the `len` bytes at
    // `buf` as one datagram to `host:port` (the text at `addr`), or, with
    // `addr_len` 0, to the address it's connected to; how many it sent at
    // `out`.
    linker.func_wrap(
        m,
        "udp_send",
        |mut caller: Caller<'_, HostState>,
         h: i32,
         buf: i32,
         len: i32,
         addr: i32,
         addr_len: i32,
         out: i32|
         -> i32 {
            let Some(bytes) = read_bytes(&mut caller, buf, len) else {
                return EFAULT;
            };
            let to = if addr_len == 0 {
                None
            } else {
                match read_text(&mut caller, addr, addr_len) {
                    Ok(t) => Some(Err(t)),
                    Err(e) => return e,
                }
            };
            udp_send(&mut caller, h, &bytes, to, out)
        },
    )?;
    // `udp_send_addr(h, buf, len, addr, out)`: `udp_send` to the address at
    // `addr` (20 bytes: [`ADDR_BYTES`]), with nothing to look up.
    linker.func_wrap(
        m,
        "udp_send_addr",
        |mut caller: Caller<'_, HostState>,
         h: i32,
         buf: i32,
         len: i32,
         addr: i32,
         out: i32|
         -> i32 {
            let Some(bytes) = read_bytes(&mut caller, buf, len) else {
                return EFAULT;
            };
            let Some(to) = read_bytes(&mut caller, addr, ADDR_BYTES as i32) else {
                return EFAULT;
            };
            let Some(to) = addr_from_bytes(&to) else {
                return EINVAL;
            };
            udp_send(&mut caller, h, &bytes, Some(Ok(to)), out)
        },
    )?;
    // `udp_recv(h, buf, len, peek, out, from)`: waits for a datagram and
    // reads at most `len` bytes of it into `buf` (the rest is lost), or
    // only looks at it with `peek` 1; how many at `out`, and the address it
    // came from at `from` (20 bytes: [`ADDR_BYTES`]), unless `from` is 0.
    linker.func_wrap(
        m,
        "udp_recv",
        |mut caller: Caller<'_, HostState>,
         h: i32,
         buf: i32,
         len: i32,
         peek: i32,
         out: i32,
         from: i32|
         -> i32 {
            // No datagram is larger than 64 KiB.
            let mut bytes = vec![0; (len as u32 as usize).min(1 << 16)];
            let Some((s, heard)) = udp(&caller, h) else {
                return EBADF;
            };
            let got = caller.data().net.within_call(s.udp(), false, || {
                if peek == 1 {
                    s.udp().peek_from(&mut bytes)
                } else {
                    s.udp().recv_from(&mut bytes)
                }
            });
            let (n, addr) = match got {
                Ok(g) => g,
                Err(e) => {
                    // Windows fills the buffer with the start of a datagram
                    // longer than it, and gives an error (WSAEMSGSIZE), as
                    // Rust's `recv_from` documents: the program gets both.
                    if cfg!(windows)
                        && e.raw_os_error() == Some(10040)
                        && !write_bytes(&mut caller, buf, &bytes)
                    {
                        return EFAULT;
                    }
                    return errno(&e);
                }
            };
            heard.lock().unwrap_or_else(|e| e.into_inner()).add(addr);
            if !write_bytes(&mut caller, buf, &bytes[..n]) || !write_u32(&mut caller, out, n as u32)
            {
                return EFAULT;
            }
            if from != 0 && !write_bytes(&mut caller, from, &addr_to_bytes(addr)) {
                return EFAULT;
            }
            0
        },
    )?;
    // `udp_set(h, which, value)`: the read (0) or write (1) timeout in
    // nanoseconds (0, none), broadcasting (2), the time to live (3), or
    // not blocking (4).
    linker.func_wrap(
        m,
        "udp_set",
        |caller: Caller<'_, HostState>, h: i32, which: i32, value: i64| -> i32 {
            let Some((s, _)) = udp(&caller, h) else {
                return EBADF;
            };
            let s = s.udp();
            let timeout = (value != 0).then(|| Duration::from_nanos(value as u64));
            let timeout = caller.data().net.timeout(timeout);
            let set = match which {
                0 => s.set_read_timeout(timeout),
                1 => s.set_write_timeout(timeout),
                2 => s.set_broadcast(value != 0),
                3 => match u32::try_from(value) {
                    Ok(ttl) => s.set_ttl(ttl),
                    Err(_) => return EINVAL,
                },
                4 => s.set_nonblocking(value != 0),
                _ => return EINVAL,
            };
            set.map_or_else(|e| errno(&e), |()| 0)
        },
    )?;
    // `udp_get(h, which, out)`: what `udp_set` sets (0 to 3), as a `u64` at
    // `out`.
    linker.func_wrap(
        m,
        "udp_get",
        |mut caller: Caller<'_, HostState>, h: i32, which: i32, out: i32| -> i32 {
            let Some((s, _)) = udp(&caller, h) else {
                return EBADF;
            };
            let s = s.udp();
            let nanos = |d: Option<Duration>| d.map_or(0, |d| d.as_nanos() as u64);
            let got = match which {
                0 => s.read_timeout().map(nanos),
                1 => s.write_timeout().map(nanos),
                2 => s.broadcast().map(u64::from),
                3 => s.ttl().map(u64::from),
                _ => return EINVAL,
            };
            match got {
                Ok(v) if write_bytes(&mut caller, out, &v.to_le_bytes()) => 0,
                Ok(_) => EFAULT,
                Err(e) => errno(&e),
            }
        },
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin_net(connect: &[&str], wait: Duration) -> NetState {
        let mut net = NetState::new(
            connect.iter().map(|c| c.to_string()).collect(),
            vec!["127.0.0.1:*".to_owned()],
            Default::default(),
        );
        net.plugin = Some(Arc::new(crate::PluginWaits::new(crate::PluginBounds {
            wait,
            call_wait: std::time::Duration::from_secs(30),
            dir: std::env::temp_dir(),
            reserved_ports: vec![15702, 4000],
            ports: None,
        })));
        net
    }

    /// The addresses a name granted resolves to are checked: one of this
    /// machine or the local network only when the grant names it.
    #[test]
    fn a_plugins_name_never_resolves_to_this_machine() {
        let net = plugin_net(
            &[
                "example.com:*",
                "127.0.0.1:80",
                "localhost:8080",
                "192.168.1.5:22",
            ],
            Duration::from_secs(1),
        );
        let at = |s: &str| s.parse::<SocketAddr>().unwrap();
        for (text, to) in [
            ("example.com:80", "127.0.0.1:80"),
            ("example.com:80", "10.0.0.1:80"),
            ("example.com:80", "192.168.1.5:80"),
            ("example.com:80", "169.254.169.254:80"),
            ("example.com:80", "0.0.0.0:80"),
            ("example.com:80", "[::1]:80"),
            ("example.com:80", "[::ffff:127.0.0.1]:80"),
            ("example.com:80", "[fd00::1]:80"),
            ("example.com:80", "[fe80::1]:80"),
            ("localhost:8080", "192.168.1.5:8080"),
        ] {
            assert_eq!(
                net.reachable(text, vec![at(to)]),
                Err(EACCES),
                "{text} {to}"
            );
        }
        for (text, to) in [
            ("example.com:80", "93.184.216.34:80"),
            ("example.com:80", "[2606:2800:220:1::1]:80"),
            ("127.0.0.1:80", "127.0.0.1:80"),
            ("localhost:8080", "127.0.0.1:8080"),
            ("localhost:8080", "[::1]:8080"),
            ("192.168.1.5:22", "192.168.1.5:22"),
        ] {
            assert_eq!(
                net.reachable(text, vec![at(to)]),
                Ok(vec![at(to)]),
                "{text} {to}"
            );
        }
        // Of several, only the public ones.
        assert_eq!(
            net.reachable(
                "example.com:80",
                vec![at("127.0.0.1:80"), at("93.184.216.34:80")]
            ),
            Ok(vec![at("93.184.216.34:80")])
        );
        // A program's grants aren't checked so.
        let program = NetState::new(
            vec!["example.com:*".to_owned()],
            Vec::new(),
            Default::default(),
        );
        assert!(
            program
                .reachable("example.com:80", vec![at("127.0.0.1:80")])
                .is_ok()
        );
    }

    /// The editor's ports are refused to a plugin, whatever it may listen on.
    #[test]
    fn a_plugin_never_listens_on_the_editors_ports() {
        let net = plugin_net(&[], Duration::from_secs(1));
        let at = |s: &str| s.parse::<SocketAddr>().unwrap();
        assert!(net.reserved(&[at("127.0.0.1:15702")]));
        assert!(net.reserved(&[at("0.0.0.0:4000")]));
        assert!(!net.reserved(&[at("127.0.0.1:15703")]));
        let program = NetState::new(Vec::new(), Vec::new(), Default::default());
        assert!(!program.reserved(&[at("127.0.0.1:15702")]));
    }

    /// The editor's side of the ports in a test: the sessions' ports, and
    /// those plugins' listeners took.
    #[derive(Default)]
    struct Ports {
        sessions: Mutex<Vec<u16>>,
        taken: Mutex<Vec<u16>>,
    }

    impl crate::PluginPorts for Ports {
        fn take(&self, port: u16) -> bool {
            if self.sessions.lock().unwrap().contains(&port) {
                return false;
            }
            self.taken.lock().unwrap().push(port);
            true
        }

        fn give_back(&self, port: u16) {
            let mut taken = self.taken.lock().unwrap();
            let at = taken.iter().position(|p| *p == port).unwrap();
            taken.remove(at);
        }
    }

    /// A plugin's listener takes its port from the editor, refused one a
    /// session holds (port 0's once bound), and gives it back closed.
    #[test]
    fn a_plugins_listeners_take_their_ports_from_the_editor() {
        let ports = Arc::new(Ports::default());
        let mut net = plugin_net(&[], Duration::from_secs(1));
        let mut bounds = net.plugin.as_ref().unwrap().bounds.clone();
        bounds.ports = Some(crate::SharedPorts(ports.clone()));
        net.plugin = Some(Arc::new(crate::PluginWaits::new(bounds)));
        // A session's port, free on this machine (the game not started).
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        ports.sessions.lock().unwrap().push(port);
        assert_eq!(net.listen(&format!("127.0.0.1:{port}")), Err(EACCES));
        assert!(ports.taken.lock().unwrap().is_empty());
        ports.sessions.lock().unwrap().clear();
        let h = net.listen(&format!("127.0.0.1:{port}")).unwrap();
        assert_eq!(*ports.taken.lock().unwrap(), vec![port]);
        assert!(net.close(h as i32));
        assert!(ports.taken.lock().unwrap().is_empty());
        // Port 0: the port bound is taken.
        let h = net.listen("127.0.0.1:0").unwrap();
        let socket = net.get(h as i32).unwrap();
        let Socket::Listener(l, _) = &*socket else {
            panic!("not a listener")
        };
        let bound = l.local_addr().unwrap().port();
        drop(socket);
        assert_eq!(*ports.taken.lock().unwrap(), vec![bound]);
        assert!(net.close(h as i32));
        assert!(ports.taken.lock().unwrap().is_empty());
        // A program's listener takes nothing.
        let program = NetState::new(
            Vec::new(),
            vec!["127.0.0.1:*".to_owned()],
            Default::default(),
        );
        program.listen("127.0.0.1:0").unwrap();
        assert!(ports.taken.lock().unwrap().is_empty());
    }

    /// A plugin's read waits no longer than what's left of its call,
    /// though its bound is longer, and the socket keeps its timeout.
    #[test]
    fn a_plugins_read_ends_with_its_call() {
        let net = plugin_net(&[], Duration::from_secs(20));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (_server, _) = listener.accept().unwrap();
        net.bound_stream(&client).unwrap();
        net.plugin
            .as_ref()
            .unwrap()
            .call_starts(Some(Duration::from_millis(200)));
        let began = std::time::Instant::now();
        let err = net
            .within_call(&client, false, || (&client).read(&mut [0u8; 4]))
            .unwrap_err();
        assert!(
            matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
            "{err}"
        );
        assert!(
            began.elapsed() < Duration::from_secs(2),
            "{:?}",
            began.elapsed()
        );
        assert_eq!(
            client.read_timeout().unwrap(),
            Some(Duration::from_secs(20))
        );
    }

    /// Accepting and connecting wait no longer than the bound; a socket's
    /// timeout is never longer, nor none.
    #[test]
    fn a_plugins_network_waits_are_bounded() {
        let wait = Duration::from_millis(200);
        let net = plugin_net(&[], wait);
        assert_eq!(net.timeout(None), Some(wait));
        assert_eq!(net.timeout(Some(Duration::from_secs(60))), Some(wait));
        assert_eq!(
            net.timeout(Some(Duration::from_millis(5))),
            Some(Duration::from_millis(5))
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let began = std::time::Instant::now();
        let err = accept_within(&listener, wait).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::TimedOut);
        assert!(began.elapsed() < Duration::from_secs(5));
        // A connection made is accepted, and reads within the bound.
        let at = listener.local_addr().unwrap();
        let _client = connect_within(&[at], wait).unwrap();
        let (s, _) = accept_within(&listener, wait).unwrap();
        s.set_nonblocking(false).unwrap();
        net.bound_stream(&s).unwrap();
        let began = std::time::Instant::now();
        let err = (&s).read(&mut [0u8; 4]).unwrap_err();
        assert!(
            matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
            "{err}"
        );
        assert!(began.elapsed() < Duration::from_secs(5));
    }
}
