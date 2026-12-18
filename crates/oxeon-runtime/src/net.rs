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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
    /// By handle, at most [`crate::handles::MAX_HANDLES`] open (a
    /// plugin's [`crate::handles::PLUGIN_MAX_HANDLES`]), clones and TLS
    /// included: each holds a descriptor of the host's.
    streams: Arc<Mutex<crate::handles::Handles<Socket>>>,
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
    // (Every plugin's waits off Unix.)
    #[cfg_attr(unix, allow(dead_code))]
    fn set_timeout(&self, write: bool, timeout: Option<Duration>) -> std::io::Result<()>;
    #[cfg(unix)]
    fn set_nonblocking(&self, on: bool) -> std::io::Result<()>;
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

    #[cfg(unix)]
    fn set_nonblocking(&self, on: bool) -> std::io::Result<()> {
        TcpStream::set_nonblocking(self, on)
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

    #[cfg(unix)]
    fn set_nonblocking(&self, on: bool) -> std::io::Result<()> {
        UdpSocket::set_nonblocking(self, on)
    }
}

/// What a handle is: a connection, a socket listening for them, or a UDP
/// socket.
pub(crate) enum Socket {
    Stream(TcpStream),
    /// With, for an editor plugin's, the port it took from the editor
    /// ([`crate::PluginBounds::ports`]), given back when it closes (kept
    /// for its `Drop`).
    Listener(TcpListener, #[allow(dead_code)] Option<PortHeld>),
    Udp(UdpSocket, Arc<Mutex<Heard>>),
    /// TLS over a connection the program opened (`native_tls`).
    #[cfg(feature = "tls")]
    Tls(Box<TlsSocket>),
}

/// A TLS stream: one thread at a time reads or writes it.
#[cfg(feature = "tls")]
pub(crate) struct TlsSocket {
    stream: Mutex<crate::tls::Stream>,
    /// Its connection's descriptor, which `stream` holds open: whether
    /// the program made it non-blocking is read without the lock
    /// ([`chose_nonblocking`]), which a cancelled wait may still hold on
    /// the machine thread.
    #[cfg(unix)]
    fd: std::os::fd::RawFd,
}

/// A port a plugin's listener took from the editor's
/// [`crate::PluginPorts`]: given back when the listener is dropped.
pub(crate) struct PortHeld {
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
pub(crate) struct Heard {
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
        // A program's granted name reaches whatever it resolves to, this
        // machine and private networks included (DNS rebinding), on
        // purpose: the user granted that name, and internal hosts are
        // legitimate. The capabilities docs say so.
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
    /// listener, for the caller to add. A plugin's is refused the editor's
    /// ports and its sessions' (an explicit port taken before binding, so a
    /// session never connects to it meanwhile; port 0's once bound), and
    /// doesn't block: `tcp_accept` waits for it within the bound.
    fn listen(&self, text: &str, cancel: Option<&Cancelled>) -> Result<Socket, i32> {
        if !crate::connect_allowed(text, &self.listen) {
            return Err(EACCES);
        }
        let addrs = to_addrs(text, self.plugin.as_deref(), cancel)?;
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
        Ok(Socket::Listener(listener, held))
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
    /// plugin, waiting no longer than the socket's own timeout or
    /// [`crate::PluginWaits::wait`] (its bound, or, on the frame, what's
    /// left of its call), as `wait` says ([`wait_ready`]).
    fn wait_on<S: Waits, T>(
        &self,
        s: &S,
        write: bool,
        wait: Wait<'_>,
        mut op: impl FnMut() -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        match &self.plugin {
            None => op(),
            Some(p) => wait_ready(s, write, wait.bound(p), wait.cancel(), op),
        }
    }

    /// The TLS connection `sock` as rustls reads and writes it, waiting
    /// as `wait` says ([`Waiting`]).
    #[cfg(feature = "tls")]
    pub(crate) fn waiting<'a>(&self, sock: &'a TcpStream, wait: Wait<'a>) -> Waiting<'a> {
        Waiting {
            sock,
            deadline: self.plugin.as_ref().map(|p| Instant::now() + wait.bound(p)),
            cancel: wait.cancel(),
        }
    }

    fn table(&self) -> std::sync::MutexGuard<'_, crate::handles::Handles<Socket>> {
        self.streams.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// How many sockets it may hold open at once.
    fn max_open(&self) -> usize {
        match self.plugin {
            None => crate::handles::MAX_HANDLES,
            Some(_) => crate::handles::PLUGIN_MAX_HANDLES,
        }
    }

    /// A new handle for `socket`; EMFILE (and `socket` closed) when the
    /// program holds as many as it may ([`NetState::max_open`]).
    fn add(&self, socket: Socket) -> Result<u32, i32> {
        self.table().add(socket, self.max_open()).ok_or(EMFILE)
    }

    /// Whether it may open another socket.
    fn room(&self) -> bool {
        self.table().len() < self.max_open()
    }

    /// The open socket `handle`.
    fn get(&self, handle: i32) -> Option<Arc<Socket>> {
        self.table().get(handle)
    }

    /// Closes `handle` (a thread using it meanwhile finishes first);
    /// false if it wasn't open.
    fn close(&self, handle: i32) -> bool {
        self.table().remove(handle).is_some()
    }
}

// WASI's error numbers.
const EACCES: i32 = 2;
const EADDRINUSE: i32 = 3;
const EADDRNOTAVAIL: i32 = 4;
const EAGAIN: i32 = 6;
const EBADF: i32 = 8;
const ECANCELED: i32 = 11;
const ECONNABORTED: i32 = 13;
const ECONNREFUSED: i32 = 14;
const ECONNRESET: i32 = 15;
const EFAULT: i32 = 21;
const EHOSTUNREACH: i32 = 23;
const EINVAL: i32 = 28;
const EIO: i32 = 29;
/// Too many open: a program at its cap of sockets.
pub(crate) const EMFILE: i32 = 33;
const ENETUNREACH: i32 = 40;
const ENOTCONN: i32 = 53;
const EPIPE: i32 = 64;
const ETIMEDOUT: i32 = 73;
/// Not WASI's: a name that couldn't be looked up, which Rust reports as
/// "failed to lookup address information".
pub(crate) const ELOOKUP: i32 = 1000;

/// What ends an editor plugin's socket wait on its machine thread early
/// ([`cancellable`]): the call waiting was dropped (the plugin unloaded or
/// reloaded, its call past the pending limit), so the thread is free at
/// once and lets the socket go.
pub(crate) struct Cancelled {
    /// The end of a socket pair the wait polls beside its socket: the
    /// cancel closes the other end, which wakes the `poll`.
    #[cfg(unix)]
    end: std::os::unix::net::UnixStream,
    set: Arc<AtomicBool>,
}

impl Cancelled {
    fn is_set(&self) -> bool {
        self.set.load(Ordering::SeqCst)
    }
}

/// How a read, write or accept waits: here, as `std::net` does (a
/// plugin's within its call: [`crate::PluginWaits::wait`]); on Unix not at
/// all (`Now`: a plugin's that would wait goes to its machine thread
/// instead); or on the machine thread, ending at once once cancelled.
#[derive(Clone, Copy)]
pub(crate) enum Wait<'a> {
    Here,
    #[cfg(unix)]
    Now,
    Machine(&'a Cancelled),
}

impl<'a> Wait<'a> {
    fn cancel(self) -> Option<&'a Cancelled> {
        match self {
            Wait::Machine(c) => Some(c),
            _ => None,
        }
    }

    /// How long a plugin `p`'s wait may last.
    fn bound(self, p: &crate::PluginWaits) -> Duration {
        match self {
            #[cfg(unix)]
            Wait::Now => Duration::ZERO,
            _ => p.wait(),
        }
    }
}

/// A [`Cancelled`], and the cancel that sets it (for `on_machine`). Off
/// Unix, the cancel also shuts `socket` down (a connection's), which ends
/// a read or write waiting on it, if the system does.
fn cancellable(
    #[cfg_attr(unix, allow(unused_variables))] socket: Option<&Arc<Socket>>,
) -> Result<(Cancelled, impl FnOnce() + Send + 'static), i32> {
    let set = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    let (end, other) = std::os::unix::net::UnixStream::pair().map_err(|e| errno(&e))?;
    #[cfg(not(unix))]
    let socket = socket.map(Arc::downgrade);
    let setting = set.clone();
    let cancel = move || {
        setting.store(true, Ordering::SeqCst);
        #[cfg(unix)]
        drop(other);
        #[cfg(not(unix))]
        if let Some(s) = socket.and_then(|s| s.upgrade())
            && let Socket::Stream(s) = &*s
        {
            let _ = s.shutdown(Shutdown::Both);
        }
    };
    Ok((
        Cancelled {
            #[cfg(unix)]
            end,
            set,
        },
        cancel,
    ))
}

/// Runs `job` for an editor plugin on its machine thread, its call
/// suspended meanwhile if it may be (`crate::native::on_machine`), with a
/// [`Cancelled`] its cancel sets; EAGAIN if no thread could start.
pub(crate) async fn on_machine<T: Send + 'static>(
    caller: &mut Caller<'_, HostState>,
    socket: Option<&Arc<Socket>>,
    job: impl FnOnce(&Cancelled) -> Result<T, i32> + Send + 'static,
) -> Result<T, i32> {
    let (cancelled, cancel) = cancellable(socket)?;
    crate::native::on_machine(caller, move || job(&cancelled), cancel)
        .await
        .unwrap_or(Err(EAGAIN))
}

/// A socket a plugin's read or write waits on ([`wait_ready`]).
#[cfg(unix)]
trait Waits: Timeouts + std::os::fd::AsRawFd {}
#[cfg(unix)]
impl<S: Timeouts + std::os::fd::AsRawFd> Waits for S {}
#[cfg(not(unix))]
trait Waits: Timeouts {}
#[cfg(not(unix))]
impl<S: Timeouts> Waits for S {}

/// Runs `op` on a plugin's socket `s`, reading (`write` false) or
/// writing, waiting at most its own timeout or `wait`: on Unix the socket
/// doesn't block meanwhile and the wait is a `poll` that `cancel` also
/// ends, so nothing is ever left blocked on it; past the wait it fails as
/// the socket's own timeout does (`WouldBlock`). A socket the program made
/// non-blocking never waits.
#[cfg(unix)]
fn wait_ready<S: Waits, T>(
    s: &S,
    write: bool,
    wait: Duration,
    cancel: Option<&Cancelled>,
    mut op: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
    let fd = s.as_raw_fd();
    if nonblocking(fd)? {
        return op();
    }
    let wait = s.timeout(write)?.map_or(wait, |t| t.min(wait));
    let deadline = Instant::now() + wait;
    let events = if write { libc::POLLOUT } else { libc::POLLIN };
    s.set_nonblocking(true)?;
    let done = loop {
        match op() {
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            done => break done,
        }
        match ready(fd, events, cancel, deadline) {
            Ok(Woke::Ready) => {}
            Ok(Woke::TimedOut) => break Err(ErrorKind::WouldBlock.into()),
            Ok(Woke::Cancelled) => break Err(ErrorKind::Interrupted.into()),
            Err(e) => break Err(e),
        }
    };
    // Put back even once cancelled: a call dropped at the pending limit
    // leaves its plugin loaded, and a socket left non-blocking would
    // answer its later reads `WouldBlock` as if the program had chosen it
    // ([`now`]). A frame's quick path racing a cancelled wait's last
    // instants can find it blocking for its `op`, bounded by the socket's
    // timeout.
    let _ = s.set_nonblocking(false);
    done
}

/// [`wait_ready`] off Unix: the socket's timeout cut to `wait` while `op`
/// runs, and put back after. A cancel shuts a connection down
/// ([`cancellable`]); a UDP socket's wait lasts until its timeout.
#[cfg(not(unix))]
fn wait_ready<S: Waits, T>(
    s: &S,
    write: bool,
    wait: Duration,
    _: Option<&Cancelled>,
    mut op: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
    let standing = s.timeout(write)?;
    let cut = standing.map_or(wait, |t| t.min(wait));
    if standing == Some(cut) {
        return op();
    }
    s.set_timeout(write, Some(cut))?;
    let done = op();
    let _ = s.set_timeout(write, standing);
    done
}

/// A TLS stream's connection as rustls reads and writes it. For an editor
/// plugin, each read or write of the socket waits as [`wait_ready`] does,
/// until `deadline` in all, and on Unix until `cancel` is set too, so
/// rustls's loops, which go on where they stopped after a `WouldBlock`,
/// wait on the machine thread (or not at all: `Wait::Now`). A cancel is
/// `ConnectionAborted`, never `Interrupted`, which rustls tries again. A
/// program's (`deadline` `None`) reads and writes as the socket does.
#[cfg(feature = "tls")]
pub(crate) struct Waiting<'a> {
    sock: &'a TcpStream,
    deadline: Option<Instant>,
    cancel: Option<&'a Cancelled>,
}

#[cfg(feature = "tls")]
impl Waiting<'_> {
    /// Whether it waits for a plugin (else as the socket does).
    pub(crate) fn bounded(&self) -> bool {
        self.deadline.is_some()
    }

    fn on<T>(
        &mut self,
        write: bool,
        mut op: impl FnMut(&TcpStream) -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        let Some(deadline) = self.deadline else {
            return op(self.sock);
        };
        if self.cancel.is_some_and(Cancelled::is_set) {
            return Err(ErrorKind::ConnectionAborted.into());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        // (Off Unix, a timeout of none would be no timeout.)
        #[cfg(not(unix))]
        let left = left.max(Duration::from_millis(1));
        match wait_ready(self.sock, write, left, self.cancel, || op(self.sock)) {
            Err(e) if e.kind() == ErrorKind::Interrupted => {
                Err(ErrorKind::ConnectionAborted.into())
            }
            done => done,
        }
    }
}

#[cfg(feature = "tls")]
impl Read for Waiting<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.on(false, |mut s| s.read(buf))
    }
}

#[cfg(feature = "tls")]
impl Write for Waiting<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.on(true, |mut s| s.write(buf))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Reads at most `bytes.len()` bytes of the TLS stream `s` (what an
/// earlier write left unsent goes first), waiting as `wait` says.
#[cfg(feature = "tls")]
fn tls_read(
    net: &NetState,
    s: &Mutex<crate::tls::Stream>,
    bytes: &mut [u8],
    wait: Wait<'_>,
) -> std::io::Result<usize> {
    let mut s = lock(s);
    let s = &mut *s;
    let mut io = net.waiting(&s.sock, wait);
    rustls::Stream::new(&mut s.conn, &mut io).read(bytes)
}

/// Writes `bytes` to the TLS stream `s`, and sends them, as a
/// connection's are sent as they're written (what an earlier write left
/// unsent goes first, and its failure fails the write): how many it took,
/// and how sending them went. Bytes taken count as written however
/// sending them went, as with `rustls::Stream::write`: the next write,
/// flush ([`TLS_FLUSH`]), read or shutdown sends them first and reports a
/// failure, and a write tried again after a `WouldBlock` never sends them
/// twice.
#[cfg(feature = "tls")]
fn tls_write(
    net: &NetState,
    s: &Mutex<crate::tls::Stream>,
    bytes: &[u8],
    wait: Wait<'_>,
) -> std::io::Result<(usize, std::io::Result<()>)> {
    let mut s = lock(s);
    let s = &mut *s;
    let mut io = net.waiting(&s.sock, wait);
    send(&mut s.conn, &mut io)?;
    let n = s.conn.writer().write(bytes)?;
    Ok((n, send(&mut s.conn, &mut io)))
}

/// Sends what the TLS stream `s` has for its connection, after saying
/// it's done (`close_notify`) if `close`.
#[cfg(feature = "tls")]
fn tls_send(
    net: &NetState,
    s: &Mutex<crate::tls::Stream>,
    close: bool,
    wait: Wait<'_>,
) -> std::io::Result<()> {
    let mut s = lock(s);
    let s = &mut *s;
    if close {
        s.conn.send_close_notify();
    }
    send(&mut s.conn, &mut net.waiting(&s.sock, wait))
}

/// Sends what `conn` has for its connection `io`.
#[cfg(feature = "tls")]
fn send(conn: &mut rustls::ClientConnection, io: &mut Waiting<'_>) -> std::io::Result<()> {
    while conn.wants_write() {
        if conn.write_tls(io)? == 0 {
            return Err(ErrorKind::WriteZero.into());
        }
    }
    Ok(())
}

/// The TLS stream `s` is (a socket found as one).
#[cfg(feature = "tls")]
fn tls_of(s: &Socket) -> &Mutex<crate::tls::Stream> {
    match s {
        Socket::Tls(s) => &s.stream,
        _ => unreachable!("found as TLS"),
    }
}

/// Whether the program made the connection `s` non-blocking (off Unix,
/// never known: false).
#[cfg(all(feature = "tls", unix))]
pub(crate) fn chose_nonblocking_tcp(s: &TcpStream) -> bool {
    nonblocking(std::os::fd::AsRawFd::as_raw_fd(s)).unwrap_or(false)
}

#[cfg(all(feature = "tls", not(unix)))]
pub(crate) fn chose_nonblocking_tcp(_: &TcpStream) -> bool {
    false
}

/// Whether the socket `fd` doesn't block (the program asked).
#[cfg(unix)]
fn nonblocking(fd: std::os::fd::RawFd) -> std::io::Result<bool> {
    // SAFETY: `F_GETFL` only reads the flags of `fd`, a socket the caller
    // holds open; it takes no pointer.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(flags & libc::O_NONBLOCK != 0)
}

/// How a plugin's [`ready`] wait ended.
#[cfg(unix)]
enum Woke {
    Ready,
    TimedOut,
    Cancelled,
}

/// Waits until `fd` is ready for `events` (`POLLIN`, `POLLOUT`) or ended,
/// `cancel` is set, or `deadline` passes.
#[cfg(unix)]
fn ready(
    fd: std::os::fd::RawFd,
    events: libc::c_short,
    cancel: Option<&Cancelled>,
    deadline: Instant,
) -> std::io::Result<Woke> {
    use std::os::fd::AsRawFd;
    loop {
        // (`poll` skips a negative descriptor.)
        let mut polled = [
            libc::pollfd {
                fd,
                events,
                revents: 0,
            },
            libc::pollfd {
                fd: cancel.map_or(-1, |c| c.end.as_raw_fd()),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let left = deadline.saturating_duration_since(Instant::now());
        let ms = left.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as libc::c_int;
        // SAFETY: `polled` is 2 valid `pollfd`s, alive for the call; the
        // socket is held open by the caller, the cancel's end by `cancel`.
        let n = unsafe { libc::poll(polled.as_mut_ptr(), 2, ms) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if polled[1].revents != 0 {
            return Ok(Woke::Cancelled);
        }
        if polled[0].revents != 0 {
            return Ok(Woke::Ready);
        }
        if Instant::now() >= deadline {
            return Ok(Woke::TimedOut);
        }
    }
}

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
    cancel: Option<&Cancelled>,
) -> Result<Vec<SocketAddr>, i32> {
    if !crate::connect_allowed(text, grants) {
        return Err(EACCES);
    }
    to_addrs(text, plugin, cancel)
}

/// What `text` (`host:port`) is looked up as: for a plugin, within its
/// bound and its call (a lookup can wait on a slow resolver), ETIMEDOUT
/// past it, or until `cancel` is set. The lookup itself can't be stopped:
/// a thread of its own does it, left to end on its own.
fn to_addrs(
    text: &str,
    plugin: Option<&crate::PluginWaits>,
    cancel: Option<&Cancelled>,
) -> Result<Vec<SocketAddr>, i32> {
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
    // An address: nothing to look up.
    if let Ok(addr) = text.parse::<SocketAddr>() {
        return Ok(vec![addr]);
    }
    let (send, recv) = std::sync::mpsc::channel();
    let text = text.to_owned();
    std::thread::Builder::new()
        .name("oxeon-plugin-lookup".to_owned())
        .spawn(move || {
            let _ = send.send(look(text));
        })
        .map_err(|_| EAGAIN)?;
    let deadline = Instant::now() + p.wait();
    loop {
        if cancel.is_some_and(Cancelled::is_set) {
            return Err(ECANCELED);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ETIMEDOUT);
        }
        // In slices, so a cancel ends the wait soon.
        match recv.recv_timeout(left.min(Duration::from_millis(10))) {
            Ok(found) => return found,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err(ETIMEDOUT),
        }
    }
}

/// Where a UDP socket may send to `text`: an address its grants' `connect`
/// list, or one it has heard from (an address, not a name, so nothing is
/// looked up for it).
fn send_target(
    text: &str,
    net: &NetState,
    heard: &Mutex<Heard>,
    cancel: Option<&Cancelled>,
) -> Result<SocketAddr, i32> {
    if let Ok(addr) = text.parse::<SocketAddr>() {
        let heard = heard.lock().unwrap_or_else(|e| e.into_inner());
        if heard.at.contains_key(&addr) {
            return Ok(addr);
        }
    }
    let addrs = lookup(text, &net.connect, net.plugin.as_deref(), cancel)?;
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

/// Sends `bytes` from the UDP socket `s` to `to` (`None`: the address it's
/// connected to): how many went.
fn udp_send(
    net: &NetState,
    s: &Socket,
    heard: &Mutex<Heard>,
    bytes: &[u8],
    to: Option<Result<SocketAddr, String>>,
    wait: Wait<'_>,
) -> Result<usize, i32> {
    let to = match to {
        None => None,
        Some(Ok(addr)) => {
            let heard_from = heard
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .at
                .contains_key(&addr);
            if !heard_from && !crate::connect_allowed(&addr.to_string(), &net.connect) {
                return Err(EACCES);
            }
            Some(addr)
        }
        Some(Err(text)) => Some(send_target(&text, net, heard, wait.cancel())?),
    };
    net.wait_on(s.udp(), true, wait, || match to {
        None => s.udp().send(bytes),
        Some(to) => s.udp().send_to(bytes, to),
    })
    .map_err(|e| errno(&e))
}

/// Connects to `text` (`host:port`), if the grants list it: the
/// connection, for the caller to add.
fn connect(net: &NetState, text: &str, cancel: Option<&Cancelled>) -> Result<TcpStream, i32> {
    if !crate::connect_allowed(text, &net.connect) {
        return Err(EACCES);
    }
    let addrs = to_addrs(text, net.plugin.as_deref(), cancel)?;
    let addrs = net.reachable(text, addrs)?;
    let stream = match &net.plugin {
        None => TcpStream::connect(&addrs[..]),
        // Each address in turn, as `connect` tries them, within the bound.
        Some(p) => connect_within(&addrs, p.wait(), cancel),
    };
    stream
        .and_then(|s| net.bound_stream(&s).map(|()| s))
        .map_err(|e| errno(&e))
}

/// Reads at most `size` bytes from the connection `s`.
fn read(net: &NetState, s: &Socket, size: usize, wait: Wait<'_>) -> Result<Vec<u8>, i32> {
    let mut bytes = vec![0; size];
    let read = match s {
        Socket::Stream(s) => net.wait_on(s, false, wait, || (&*s).read(&mut bytes)),
        #[cfg(feature = "tls")]
        Socket::Tls(s) => tls_read(net, &s.stream, &mut bytes, wait),
        _ => return Err(EBADF),
    };
    let n = read.map_err(|e| errno(&e))?;
    bytes.truncate(n);
    Ok(bytes)
}

/// Writes some of `bytes` to the connection `s`: how many.
fn write(net: &NetState, s: &Socket, bytes: &[u8], wait: Wait<'_>) -> Result<usize, i32> {
    let written = match s {
        Socket::Stream(s) => net.wait_on(s, true, wait, || (&*s).write(bytes)),
        #[cfg(feature = "tls")]
        Socket::Tls(s) => tls_write(net, &s.stream, bytes, wait).map(|(n, _)| n),
        _ => return Err(EBADF),
    };
    written.map_err(|e| errno(&e))
}

/// Waits for a connection on the listener `socket`.
fn accept(net: &NetState, socket: &Socket, wait: Wait<'_>) -> Result<(TcpStream, SocketAddr), i32> {
    let accepted = match (socket, &net.plugin) {
        (Socket::Listener(l, _), None) => l.accept(),
        (Socket::Listener(l, _), Some(p)) => accept_within(l, wait.bound(p), wait.cancel())
            .and_then(|(s, from)| {
                s.set_nonblocking(false)?;
                net.bound_stream(&s)?;
                Ok((s, from))
            }),
        _ => return Err(EINVAL),
    };
    accepted.map_err(|e| errno(&e))
}

/// A UDP socket at `text` (`host:port`), if the grants' `listen` lists
/// it, for the caller to add.
fn udp_bind(net: &NetState, text: &str, cancel: Option<&Cancelled>) -> Result<UdpSocket, i32> {
    let addrs = lookup(text, &net.listen, net.plugin.as_deref(), cancel)?;
    if net.reserved(&addrs) {
        return Err(EACCES);
    }
    let bounded = |s: &UdpSocket| match &net.plugin {
        None => Ok(()),
        Some(p) => s
            .set_read_timeout(Some(p.bounds.wait))
            .and_then(|()| s.set_write_timeout(Some(p.bounds.wait))),
    };
    UdpSocket::bind(&addrs[..])
        .and_then(|s| bounded(&s).map(|()| s))
        .map_err(|e| errno(&e))
}

/// Why `udp_recv` failed: the error, and, on Windows, the start of a
/// datagram longer than the buffer, which the program gets too.
type RecvFailure = (i32, Option<Vec<u8>>);

/// Waits for a datagram on `s` and reads at most `size` bytes of it, or
/// only looks at it (`peek`): them, and where it came from.
fn udp_recv(
    net: &NetState,
    s: &Socket,
    heard: &Mutex<Heard>,
    size: usize,
    peek: bool,
    wait: Wait<'_>,
) -> Result<(Vec<u8>, SocketAddr), RecvFailure> {
    let mut bytes = vec![0; size];
    let got = net.wait_on(s.udp(), false, wait, || {
        if peek {
            s.udp().peek_from(&mut bytes)
        } else {
            s.udp().recv_from(&mut bytes)
        }
    });
    let (n, addr) = match got {
        Ok(g) => g,
        // Windows fills the buffer with the start of a datagram longer
        // than it, and gives an error (WSAEMSGSIZE), as Rust's `recv_from`
        // documents: the program gets both.
        Err(e) if cfg!(windows) && e.raw_os_error() == Some(10040) => {
            return Err((errno(&e), Some(bytes)));
        }
        Err(e) => return Err((errno(&e), None)),
    };
    heard.lock().unwrap_or_else(|e| e.into_inner()).add(addr);
    bytes.truncate(n);
    Ok((bytes, addr))
}

/// The TLS stream `s`, even if a thread panicked holding it.
#[cfg(feature = "tls")]
fn lock<T>(s: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

/// `tcp_shutdown`'s `how` that, on TLS, only sends what the stream
/// holds (the library's `TlsStream::flush`), reporting a failure of an
/// earlier write's sending.
#[cfg(feature = "tls")]
const TLS_FLUSH: i32 = 3;

/// What `tcp_shutdown(h, how)` does on a TLS stream: send with
/// `close_notify` (`Some(true)`, `how` 0..=2), send only what's held
/// (`Some(false)`, [`TLS_FLUSH`]), or nothing: `EINVAL` (`None`), as a
/// plain TCP stream answers an unknown `how`.
#[cfg(feature = "tls")]
fn tls_shutdown_close(how: i32) -> Option<bool> {
    match how {
        0..=2 => Some(true),
        TLS_FLUSH => Some(false),
        _ => None,
    }
}

/// `tcp_shutdown(h, how)`: 0 reading, 1 writing, 2 both. On TLS, says
/// it's done (`close_notify`), whatever `how` in 0..=2, but [`TLS_FLUSH`].
/// Any other `how` is `EINVAL`, with nothing sent.
fn shutdown(caller: &Caller<'_, HostState>, h: i32, how: i32) -> i32 {
    #[cfg(feature = "tls")]
    if let Some(s) = socket(caller, h)
        && let Socket::Tls(s) = &*s
    {
        let Some(close) = tls_shutdown_close(how) else {
            return EINVAL;
        };
        let net = &caller.data().net;
        return tls_send(net, &s.stream, close, Wait::Here).map_or_else(|e| errno(&e), |()| 0);
    }
    let how = match how {
        0 => Shutdown::Read,
        1 => Shutdown::Write,
        2 => Shutdown::Both,
        _ => return EINVAL,
    };
    match stream(caller, h).map(|s| s.tcp().shutdown(how)) {
        None => EBADF,
        Some(Ok(())) => 0,
        Some(Err(e)) => errno(&e),
    }
}

/// A plugin's [`tls_write`] to `s`: on Unix tried at once, and only what
/// would wait goes to the machine thread, its call suspended: all of it,
/// if what an earlier write left couldn't be sent, or else the sending of
/// the bytes it took (which count as written however that goes). A socket
/// the program made non-blocking never waits.
#[cfg(feature = "tls")]
async fn tls_write_waiting(
    caller: &mut Caller<'_, HostState>,
    net: NetState,
    s: Arc<Socket>,
    bytes: Vec<u8>,
) -> Result<usize, i32> {
    #[cfg(unix)]
    {
        let would_wait =
            |e: &std::io::Error| e.kind() == ErrorKind::WouldBlock && !chose_nonblocking(&s);
        match tls_write(&net, tls_of(&s), &bytes, Wait::Now) {
            Ok((n, Err(e))) if would_wait(&e) => {
                let _ = tls_send_waiting(caller, net, s, false).await;
                return Ok(n);
            }
            Ok((n, _)) => return Ok(n),
            Err(e) if would_wait(&e) => {}
            Err(e) => return Err(errno(&e)),
        }
    }
    let socket = s.clone();
    on_machine(caller, Some(&s), move |c| {
        tls_write(&net, tls_of(&socket), &bytes, Wait::Machine(c))
            .map(|(n, _)| n)
            .map_err(|e| errno(&e))
    })
    .await
}

/// A plugin's [`tls_send`] on `s` (`close`: after `close_notify`), as
/// [`tls_write_waiting`] does it.
#[cfg(feature = "tls")]
async fn tls_send_waiting(
    caller: &mut Caller<'_, HostState>,
    net: NetState,
    s: Arc<Socket>,
    #[cfg_attr(not(unix), allow(unused_mut))] mut close: bool,
) -> Result<(), i32> {
    #[cfg(unix)]
    match tls_send(&net, tls_of(&s), close, Wait::Now) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == ErrorKind::WouldBlock && !chose_nonblocking(&s) => close = false,
        Err(e) => return Err(errno(&e)),
    }
    let socket = s.clone();
    on_machine(caller, Some(&s), move |c| {
        tls_send(&net, tls_of(&socket), close, Wait::Machine(c)).map_err(|e| errno(&e))
    })
    .await
}

/// A new handle for the TLS stream `s` (EMFILE as [`NetState::add`]).
#[cfg(feature = "tls")]
pub(crate) fn add_tls(caller: &Caller<'_, HostState>, s: crate::tls::Stream) -> Result<u32, i32> {
    #[cfg(unix)]
    let fd = std::os::fd::AsRawFd::as_raw_fd(&s.sock);
    caller.data().net.add(Socket::Tls(Box::new(TlsSocket {
        stream: Mutex::new(s),
        #[cfg(unix)]
        fd,
    })))
}

/// Closes the handle `h` the program couldn't be told of.
pub(crate) fn close(caller: &Caller<'_, HostState>, h: u32) {
    caller.data().net.close(h as i32);
}

/// A copy of the connection `handle` (not a listener, a UDP socket or
/// TLS): what TLS runs over; and the connection.
#[cfg(feature = "tls")]
pub(crate) fn tcp_copy(
    caller: &Caller<'_, HostState>,
    handle: i32,
) -> Result<(TcpStream, Arc<Socket>), i32> {
    let s = stream(caller, handle).ok_or(EBADF)?;
    // (The TLS connection made over it takes a handle.)
    if !caller.data().net.room() {
        return Err(EMFILE);
    }
    let copy = s.tcp().try_clone().map_err(|e| errno(&e))?;
    Ok((copy, s))
}

/// Connects to the first of `addrs` that answers, as `TcpStream::connect`
/// does, but waiting no longer than `wait` in all, or until `cancel` is
/// set (on Unix: a connect elsewhere waits until its timeout).
fn connect_within(
    addrs: &[SocketAddr],
    wait: Duration,
    cancel: Option<&Cancelled>,
) -> std::io::Result<TcpStream> {
    let deadline = Instant::now() + wait;
    let mut last = std::io::Error::new(ErrorKind::InvalidInput, "no address to connect to");
    for addr in addrs {
        if Instant::now() >= deadline {
            return Err(ErrorKind::TimedOut.into());
        }
        match connect_one(addr, deadline, cancel) {
            Ok(s) => return Ok(s),
            Err(e) if e.kind() == ErrorKind::Interrupted => return Err(e),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Connects to `addr` by `deadline`: without blocking, then a `poll` that
/// `cancel` also ends (`Interrupted`), so no thread is left waiting on a
/// cancelled connect.
#[cfg(unix)]
fn connect_one(
    addr: &SocketAddr,
    deadline: Instant,
    cancel: Option<&Cancelled>,
) -> std::io::Result<TcpStream> {
    use std::os::fd::AsRawFd;
    let s = socket2::Socket::new(
        socket2::Domain::for_address(*addr),
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    )?;
    s.set_nonblocking(true)?;
    match s.connect(&(*addr).into()) {
        Ok(()) => {}
        Err(e) if e.raw_os_error() == Some(libc::EINPROGRESS) => {
            match ready(s.as_raw_fd(), libc::POLLOUT, cancel, deadline)? {
                Woke::Ready => {}
                Woke::TimedOut => return Err(ErrorKind::TimedOut.into()),
                Woke::Cancelled => return Err(ErrorKind::Interrupted.into()),
            }
            if let Some(e) = s.take_error()? {
                return Err(e);
            }
            // Ready with no error but not connected: what went wrong.
            s.peer_addr()?;
        }
        Err(e) => return Err(e),
    }
    s.set_nonblocking(false)?;
    Ok(s.into())
}

#[cfg(not(unix))]
fn connect_one(
    addr: &SocketAddr,
    deadline: Instant,
    _: Option<&Cancelled>,
) -> std::io::Result<TcpStream> {
    let left = deadline.saturating_duration_since(Instant::now());
    TcpStream::connect_timeout(addr, left.max(Duration::from_millis(1)))
}

/// Waits for a connection on `l` (which doesn't block) no longer than
/// `wait`: `TimedOut` past it, `Interrupted` once `cancel` is set.
fn accept_within(
    l: &TcpListener,
    wait: Duration,
    cancel: Option<&Cancelled>,
) -> std::io::Result<(TcpStream, SocketAddr)> {
    let deadline = Instant::now() + wait;
    loop {
        match l.accept() {
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                #[cfg(unix)]
                match ready(
                    std::os::fd::AsRawFd::as_raw_fd(l),
                    libc::POLLIN,
                    cancel,
                    deadline,
                )? {
                    Woke::Ready => {}
                    Woke::TimedOut => return Err(ErrorKind::TimedOut.into()),
                    Woke::Cancelled => return Err(ErrorKind::Interrupted.into()),
                }
                #[cfg(not(unix))]
                {
                    if cancel.is_some_and(Cancelled::is_set) {
                        return Err(ErrorKind::Interrupted.into());
                    }
                    let now = Instant::now();
                    if now >= deadline {
                        return Err(ErrorKind::TimedOut.into());
                    }
                    std::thread::sleep((deadline - now).min(Duration::from_millis(5)));
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            other => return other,
        }
    }
}

/// How much one `tcp_read` of `len` bytes reads at most.
fn read_size(len: i32) -> usize {
    (len as u32 as usize).min(1 << 20)
}

/// How much one `udp_recv` of `len` bytes reads at most: no datagram is
/// larger than 64 KiB.
fn recv_size(len: i32) -> usize {
    (len as u32 as usize).min(1 << 16)
}

/// Adds the socket a call made, and writes its handle at `out`.
fn add_written(caller: &mut Caller<'_, HostState>, made: Result<Socket, i32>, out: i32) -> i32 {
    match made {
        Ok(socket) => {
            let handle = match caller.data().net.add(socket) {
                Ok(h) => h,
                Err(e) => return e,
            };
            if write_u32(caller, out, handle) {
                0
            } else {
                // (The program can't hear of it: closed.)
                caller.data().net.close(handle as i32);
                EFAULT
            }
        }
        Err(e) => e,
    }
}

/// Writes the bytes a read got at `buf`, and how many at `out`.
fn read_written(
    caller: &mut Caller<'_, HostState>,
    got: Result<Vec<u8>, i32>,
    buf: i32,
    out: i32,
) -> i32 {
    match got {
        Ok(bytes)
            if write_bytes(caller, buf, &bytes) && write_u32(caller, out, bytes.len() as u32) =>
        {
            0
        }
        Ok(_) => EFAULT,
        Err(e) => e,
    }
}

/// Writes how many bytes went at `out`.
fn count_written(caller: &mut Caller<'_, HostState>, n: Result<usize, i32>, out: i32) -> i32 {
    match n {
        Ok(n) if write_u32(caller, out, n as u32) => 0,
        Ok(_) => EFAULT,
        Err(e) => e,
    }
}

/// Adds the connection `tcp_accept` got, and writes its handle and where
/// it's from (`[out, buf, len, out_len]`, as `tcp_accept` takes them).
fn accepted_written(
    caller: &mut Caller<'_, HostState>,
    accepted: Result<(TcpStream, SocketAddr), i32>,
    [out, buf, len, out_len]: [i32; 4],
) -> i32 {
    let (stream, from) = match accepted {
        Ok(a) => a,
        Err(e) => return e,
    };
    let text = from.to_string();
    if text.len() > len as u32 as usize {
        return EINVAL;
    }
    let handle = match caller.data().net.add(Socket::Stream(stream)) {
        Ok(h) => h,
        Err(e) => return e,
    };
    if !write_u32(caller, out, handle)
        || !write_bytes(caller, buf, text.as_bytes())
        || !write_u32(caller, out_len, text.len() as u32)
    {
        caller.data().net.close(handle as i32);
        return EFAULT;
    }
    0
}

/// Connects the UDP socket `s` to `text`: it sends there by default, and
/// receives only from there.
fn udp_connect(
    net: &NetState,
    s: &Socket,
    heard: &Mutex<Heard>,
    text: &str,
    cancel: Option<&Cancelled>,
) -> Result<(), i32> {
    let to = send_target(text, net, heard, cancel)?;
    s.udp().connect(to).map_err(|e| errno(&e))
}

/// What a datagram to send is: `udp_send`'s bytes and where to (`None`
/// with `addr_len` 0: where it's connected).
type SendArgs = (Vec<u8>, Option<Result<SocketAddr, String>>);

fn send_args(
    caller: &mut Caller<'_, HostState>,
    buf: i32,
    len: i32,
    addr: i32,
    addr_len: i32,
) -> Result<SendArgs, i32> {
    let bytes = read_bytes(caller, buf, len).ok_or(EFAULT)?;
    let to = if addr_len == 0 {
        None
    } else {
        Some(Err(read_text(caller, addr, addr_len)?))
    };
    Ok((bytes, to))
}

/// `udp_send_addr`'s bytes, and the address they go to.
fn send_addr_args(
    caller: &mut Caller<'_, HostState>,
    buf: i32,
    len: i32,
    addr: i32,
) -> Result<(Vec<u8>, SocketAddr), i32> {
    let bytes = read_bytes(caller, buf, len).ok_or(EFAULT)?;
    let to = read_bytes(caller, addr, ADDR_BYTES as i32).ok_or(EFAULT)?;
    let to = addr_from_bytes(&to).ok_or(EINVAL)?;
    Ok((bytes, to))
}

/// Writes what `udp_recv` got (`[buf, out, from]`, as it takes them).
fn received_written(
    caller: &mut Caller<'_, HostState>,
    got: Result<(Vec<u8>, SocketAddr), RecvFailure>,
    [buf, out, from]: [i32; 3],
) -> i32 {
    let (bytes, addr) = match got {
        Ok(g) => g,
        Err((e, start)) => {
            if let Some(start) = start
                && !write_bytes(caller, buf, &start)
            {
                return EFAULT;
            }
            return e;
        }
    };
    if !write_bytes(caller, buf, &bytes) || !write_u32(caller, out, bytes.len() as u32) {
        return EFAULT;
    }
    if from != 0 && !write_bytes(caller, from, &addr_to_bytes(addr)) {
        return EFAULT;
    }
    0
}

/// What `op` done at once ([`Wait::Now`]) gave, unless it would have
/// waited (`would_wait`, its error then): a plugin's read or write that
/// needn't wait doesn't suspend its call, which costs a frame. On a
/// socket the program made non-blocking (`chose`), `would_wait` is the
/// answer, as `std::net` gives it at once.
#[cfg(unix)]
fn now<T, E: PartialEq>(
    done: Result<T, E>,
    would_wait: E,
    chose: impl FnOnce() -> bool,
) -> Option<Result<T, E>> {
    match done {
        Err(e) if e == would_wait && !chose() => None,
        done => Some(done),
    }
}

/// Whether the program made the connection or UDP socket `s`
/// non-blocking (for [`now`]).
#[cfg(unix)]
fn chose_nonblocking(s: &Socket) -> bool {
    use std::os::fd::AsRawFd;
    let fd = match s {
        Socket::Stream(s) => s.as_raw_fd(),
        Socket::Udp(s, _) => s.as_raw_fd(),
        #[cfg(feature = "tls")]
        Socket::Tls(s) => s.fd,
        _ => return false,
    };
    nonblocking(fd).unwrap_or(false)
}

/// Whether `text` is an address (`ip:port`), which nothing looks up.
fn is_address(text: &str) -> bool {
    text.parse::<SocketAddr>().is_ok()
}

/// An editor plugin's functions that wait on the network (lookups,
/// connecting, accepting, reading and writing), in place of
/// [`add_to_linker`]'s: one that would wait waits on the plugin's machine
/// thread (`crate::machine`), its call suspended, so the editor's frame
/// goes on; still within `PluginBounds::wait`. A call dropped meanwhile
/// (the plugin unloaded) ends the wait at once ([`Cancelled`]). On Unix a
/// read, write or accept is first tried at once, and binding to an
/// address (not a name) never waits, so neither suspends the call. TLS's
/// reads, writes and `close_notify` wait the same way ([`Waiting`]); its
/// handshake is `tls.rs`'s.
pub(crate) fn add_async_to_linker(linker: &mut Linker<HostState>) -> wasmtime::Result<()> {
    let m = crate::NET_MODULE;
    linker.func_wrap_async(
        m,
        "tcp_connect",
        |mut caller: Caller<'_, HostState>, (addr, len, out): (i32, i32, i32)| {
            Box::new(async move {
                let text = match read_text(&mut caller, addr, len) {
                    Ok(t) => t,
                    Err(e) => return e,
                };
                let net = caller.data().net.clone();
                if !crate::connect_allowed(&text, &net.connect) {
                    return EACCES;
                }
                let connected =
                    on_machine(&mut caller, None, move |c| connect(&net, &text, Some(c))).await;
                add_written(&mut caller, connected.map(Socket::Stream), out)
            })
        },
    )?;
    linker.func_wrap_async(
        m,
        "tcp_read",
        |mut caller: Caller<'_, HostState>, (h, buf, len, out): (i32, i32, i32, i32)| {
            Box::new(async move {
                let Some(s) = socket(&caller, h) else {
                    return EBADF;
                };
                let net = caller.data().net.clone();
                let size = read_size(len);
                #[cfg(unix)]
                if let Some(got) = now(read(&net, &s, size, Wait::Now), EAGAIN, || {
                    chose_nonblocking(&s)
                }) {
                    return read_written(&mut caller, got, buf, out);
                }
                let socket = s.clone();
                let got = on_machine(&mut caller, Some(&s), move |c| {
                    read(&net, &socket, size, Wait::Machine(c))
                })
                .await;
                read_written(&mut caller, got, buf, out)
            })
        },
    )?;
    linker.func_wrap_async(
        m,
        "tcp_write",
        |mut caller: Caller<'_, HostState>, (h, buf, len, out): (i32, i32, i32, i32)| {
            Box::new(async move {
                let Some(bytes) = read_bytes(&mut caller, buf, len) else {
                    return EFAULT;
                };
                let Some(s) = socket(&caller, h) else {
                    return EBADF;
                };
                let net = caller.data().net.clone();
                #[cfg(feature = "tls")]
                if let Socket::Tls(_) = &*s {
                    let written = tls_write_waiting(&mut caller, net, s, bytes).await;
                    return count_written(&mut caller, written, out);
                }
                #[cfg(unix)]
                if let Some(written) = now(write(&net, &s, &bytes, Wait::Now), EAGAIN, || {
                    chose_nonblocking(&s)
                }) {
                    return count_written(&mut caller, written, out);
                }
                let socket = s.clone();
                let written = on_machine(&mut caller, Some(&s), move |c| {
                    write(&net, &socket, &bytes, Wait::Machine(c))
                })
                .await;
                count_written(&mut caller, written, out)
            })
        },
    )?;
    #[cfg(feature = "tls")]
    linker.func_wrap_async(
        m,
        "tcp_shutdown",
        |caller: Caller<'_, HostState>, (h, how): (i32, i32)| {
            Box::new(async move {
                let s = socket(&caller, h);
                match (s, tls_shutdown_close(how)) {
                    (Some(s), Some(close)) if matches!(*s, Socket::Tls(_)) => {
                        let mut caller = caller;
                        let net = caller.data().net.clone();
                        let done = tls_send_waiting(&mut caller, net, s, close).await;
                        done.map_or_else(|e| e, |()| 0)
                    }
                    _ => shutdown(&caller, h, how),
                }
            })
        },
    )?;
    linker.func_wrap_async(
        m,
        "tcp_listen",
        |mut caller: Caller<'_, HostState>, (addr, len, out): (i32, i32, i32)| {
            Box::new(async move {
                let text = match read_text(&mut caller, addr, len) {
                    Ok(t) => t,
                    Err(e) => return e,
                };
                let net = caller.data().net.clone();
                let listening = if is_address(&text) {
                    net.listen(&text, None)
                } else {
                    on_machine(&mut caller, None, move |c| net.listen(&text, Some(c))).await
                };
                add_written(&mut caller, listening, out)
            })
        },
    )?;
    linker.func_wrap_async(
        m,
        "tcp_accept",
        |mut caller: Caller<'_, HostState>,
         (h, out, buf, len, out_len): (i32, i32, i32, i32, i32)| {
            Box::new(async move {
                let Some(s) = socket(&caller, h) else {
                    return EBADF;
                };
                let net = caller.data().net.clone();
                let at = [out, buf, len, out_len];
                #[cfg(unix)]
                if let Some(accepted) = now(accept(&net, &s, Wait::Now), ETIMEDOUT, || false) {
                    return accepted_written(&mut caller, accepted, at);
                }
                let accepted = on_machine(&mut caller, None, move |c| {
                    accept(&net, &s, Wait::Machine(c))
                })
                .await;
                accepted_written(&mut caller, accepted, at)
            })
        },
    )?;
    linker.func_wrap_async(
        m,
        "udp_bind",
        |mut caller: Caller<'_, HostState>, (addr, len, out): (i32, i32, i32)| {
            Box::new(async move {
                let text = match read_text(&mut caller, addr, len) {
                    Ok(t) => t,
                    Err(e) => return e,
                };
                let net = caller.data().net.clone();
                let bound = if is_address(&text) {
                    udp_bind(&net, &text, None)
                } else {
                    on_machine(&mut caller, None, move |c| udp_bind(&net, &text, Some(c))).await
                };
                add_written(
                    &mut caller,
                    bound.map(|s| Socket::Udp(s, Arc::default())),
                    out,
                )
            })
        },
    )?;
    linker.func_wrap_async(
        m,
        "udp_connect",
        |mut caller: Caller<'_, HostState>, (h, addr, len): (i32, i32, i32)| {
            Box::new(async move {
                let text = match read_text(&mut caller, addr, len) {
                    Ok(t) => t,
                    Err(e) => return e,
                };
                let Some((s, heard)) = udp(&caller, h) else {
                    return EBADF;
                };
                let net = caller.data().net.clone();
                let connected = if is_address(&text) {
                    udp_connect(&net, &s, &heard, &text, None)
                } else {
                    on_machine(&mut caller, None, move |c| {
                        udp_connect(&net, &s, &heard, &text, Some(c))
                    })
                    .await
                };
                connected.map_or_else(|e| e, |()| 0)
            })
        },
    )?;
    linker.func_wrap_async(
        m,
        "udp_send",
        |mut caller: Caller<'_, HostState>,
         (h, buf, len, addr, addr_len, out): (i32, i32, i32, i32, i32, i32)| {
            Box::new(async move {
                let (bytes, to) = match send_args(&mut caller, buf, len, addr, addr_len) {
                    Ok(a) => a,
                    Err(e) => return e,
                };
                let Some((s, heard)) = udp(&caller, h) else {
                    return EBADF;
                };
                let net = caller.data().net.clone();
                // (A name to look up waits.)
                #[cfg(unix)]
                if !matches!(&to, Some(Err(text)) if !is_address(text))
                    && let Some(sent) = now(
                        udp_send(&net, &s, &heard, &bytes, to.clone(), Wait::Now),
                        EAGAIN,
                        || chose_nonblocking(&s),
                    )
                {
                    return count_written(&mut caller, sent, out);
                }
                let sent = on_machine(&mut caller, None, move |c| {
                    udp_send(&net, &s, &heard, &bytes, to, Wait::Machine(c))
                })
                .await;
                count_written(&mut caller, sent, out)
            })
        },
    )?;
    linker.func_wrap_async(
        m,
        "udp_send_addr",
        |mut caller: Caller<'_, HostState>, (h, buf, len, addr, out): (i32, i32, i32, i32, i32)| {
            Box::new(async move {
                let (bytes, to) = match send_addr_args(&mut caller, buf, len, addr) {
                    Ok(a) => a,
                    Err(e) => return e,
                };
                let Some((s, heard)) = udp(&caller, h) else {
                    return EBADF;
                };
                let net = caller.data().net.clone();
                #[cfg(unix)]
                if let Some(sent) = now(
                    udp_send(&net, &s, &heard, &bytes, Some(Ok(to)), Wait::Now),
                    EAGAIN,
                    || chose_nonblocking(&s),
                ) {
                    return count_written(&mut caller, sent, out);
                }
                let sent = on_machine(&mut caller, None, move |c| {
                    udp_send(&net, &s, &heard, &bytes, Some(Ok(to)), Wait::Machine(c))
                })
                .await;
                count_written(&mut caller, sent, out)
            })
        },
    )?;
    linker.func_wrap_async(
        m,
        "udp_recv",
        |mut caller: Caller<'_, HostState>,
         (h, buf, len, peek, out, from): (i32, i32, i32, i32, i32, i32)| {
            Box::new(async move {
                let Some((s, heard)) = udp(&caller, h) else {
                    return EBADF;
                };
                let net = caller.data().net.clone();
                let (size, peek) = (recv_size(len), peek == 1);
                let at = [buf, out, from];
                #[cfg(unix)]
                if let Some(got) = now(
                    udp_recv(&net, &s, &heard, size, peek, Wait::Now),
                    (EAGAIN, None),
                    || chose_nonblocking(&s),
                ) {
                    return received_written(&mut caller, got, at);
                }
                let (cancelled, cancel) = match cancellable(None) {
                    Ok(c) => c,
                    Err(e) => return e,
                };
                let job = move || udp_recv(&net, &s, &heard, size, peek, Wait::Machine(&cancelled));
                let got = crate::native::on_machine(&mut caller, job, cancel)
                    .await
                    .unwrap_or(Err((EAGAIN, None)));
                received_written(&mut caller, got, at)
            })
        },
    )?;
    Ok(())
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
            let text = match read_text(&mut caller, addr, len) {
                Ok(t) => t,
                Err(e) => return e,
            };
            let connected = connect(&caller.data().net, &text, None);
            add_written(&mut caller, connected.map(Socket::Stream), out)
        },
    )?;
    // `tcp_read(h, buf, len, out)`: reads at most `len` bytes into `buf`,
    // and how many at `out` (0 at the end).
    linker.func_wrap(
        m,
        "tcp_read",
        |mut caller: Caller<'_, HostState>, h: i32, buf: i32, len: i32, out: i32| -> i32 {
            let Some(s) = socket(&caller, h) else {
                return EBADF;
            };
            let got = read(&caller.data().net, &s, read_size(len), Wait::Here);
            read_written(&mut caller, got, buf, out)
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
            let written = write(&caller.data().net, &s, &bytes, Wait::Here);
            count_written(&mut caller, written, out)
        },
    )?;
    // `tcp_listen(addr, len, out)`: listens at `host:port` (the text at
    // `addr`), if the grants list it, and writes the listener's handle at
    // `out`.
    linker.func_wrap(
        m,
        "tcp_listen",
        |mut caller: Caller<'_, HostState>, addr: i32, len: i32, out: i32| -> i32 {
            let text = match read_text(&mut caller, addr, len) {
                Ok(t) => t,
                Err(e) => return e,
            };
            let listening = caller.data().net.listen(&text, None);
            add_written(&mut caller, listening, out)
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
            let accepted = accept(&caller.data().net, &socket, Wait::Here);
            accepted_written(&mut caller, accepted, [out, buf, len, out_len])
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
            // (Checked before the copy is made: no descriptor of the
            // host's is used up to be refused.)
            if !caller.data().net.room() {
                return EMFILE;
            }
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
            let handle = match caller.data().net.add(copy) {
                Ok(h) => h,
                Err(e) => return e,
            };
            if !write_u32(&mut caller, out, handle) {
                caller.data().net.close(handle as i32);
                return EFAULT;
            }
            0
        },
    )?;
    // `tcp_shutdown(h, how)`: 0 reading, 1 writing, 2 both. On TLS, says
    // it's done (`close_notify`), `how` 0..=2 (3 flushes, others `EINVAL`).
    linker.func_wrap(
        m,
        "tcp_shutdown",
        |caller: Caller<'_, HostState>, h: i32, how: i32| -> i32 { shutdown(&caller, h, how) },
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
            let bound = udp_bind(&caller.data().net, &text, None);
            add_written(
                &mut caller,
                bound.map(|s| Socket::Udp(s, Arc::default())),
                out,
            )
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
            udp_connect(&caller.data().net, &s, &heard, &text, None).map_or_else(|e| e, |()| 0)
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
            let (bytes, to) = match send_args(&mut caller, buf, len, addr, addr_len) {
                Ok(a) => a,
                Err(e) => return e,
            };
            let Some((s, heard)) = udp(&caller, h) else {
                return EBADF;
            };
            let sent = udp_send(&caller.data().net, &s, &heard, &bytes, to, Wait::Here);
            count_written(&mut caller, sent, out)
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
            let (bytes, to) = match send_addr_args(&mut caller, buf, len, addr) {
                Ok(a) => a,
                Err(e) => return e,
            };
            let Some((s, heard)) = udp(&caller, h) else {
                return EBADF;
            };
            let sent = udp_send(
                &caller.data().net,
                &s,
                &heard,
                &bytes,
                Some(Ok(to)),
                Wait::Here,
            );
            count_written(&mut caller, sent, out)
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
            let Some((s, heard)) = udp(&caller, h) else {
                return EBADF;
            };
            let got = udp_recv(
                &caller.data().net,
                &s,
                &heard,
                recv_size(len),
                peek == 1,
                Wait::Here,
            );
            received_written(&mut caller, got, [buf, out, from])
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

    /// A plugin holds at most `PLUGIN_MAX_HANDLES` sockets, copies of one
    /// connection included (EMFILE past them, nothing left open), and a
    /// closed one's handle is given out again: the table doesn't grow.
    #[test]
    fn a_plugins_sockets_are_capped_and_handles_reused() {
        let net = plugin_net(&[], Duration::from_secs(1));
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let s = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let max = crate::handles::PLUGIN_MAX_HANDLES;
        let hs: Vec<u32> = (0..max)
            .map(|_| net.add(Socket::Stream(s.try_clone().unwrap())).unwrap())
            .collect();
        assert!(!net.room());
        assert_eq!(net.add(Socket::Stream(s.try_clone().unwrap())), Err(EMFILE));
        for _ in 0..10 {
            assert!(net.close(hs[7] as i32));
            assert!(net.get(hs[7] as i32).is_none());
            assert_eq!(net.add(Socket::Stream(s.try_clone().unwrap())), Ok(hs[7]));
        }
        assert_eq!(net.table().len(), max);
        for h in hs {
            assert!(net.close(h as i32));
        }
        assert!(net.room());
        // A program's cap is the usual limit on open files.
        let program = NetState::new(Vec::new(), Vec::new(), Default::default());
        assert_eq!(program.max_open(), crate::handles::MAX_HANDLES);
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
        assert_eq!(
            net.listen(&format!("127.0.0.1:{port}"), None).err(),
            Some(EACCES)
        );
        assert!(ports.taken.lock().unwrap().is_empty());
        ports.sessions.lock().unwrap().clear();
        let h = net
            .add(net.listen(&format!("127.0.0.1:{port}"), None).unwrap())
            .unwrap();
        assert_eq!(*ports.taken.lock().unwrap(), vec![port]);
        assert!(net.close(h as i32));
        assert!(ports.taken.lock().unwrap().is_empty());
        // Port 0: the port bound is taken.
        let h = net.add(net.listen("127.0.0.1:0", None).unwrap()).unwrap();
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
        program.listen("127.0.0.1:0", None).unwrap();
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
            .wait_on(&client, false, Wait::Here, || (&client).read(&mut [0u8; 4]))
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
        let err = accept_within(&listener, wait, None).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::TimedOut);
        assert!(began.elapsed() < Duration::from_secs(5));
        // A connection made is accepted, and reads within the bound.
        let at = listener.local_addr().unwrap();
        let _client = connect_within(&[at], wait, None).unwrap();
        let (s, _) = accept_within(&listener, wait, None).unwrap();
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

    /// A plugin's wait on a socket, a listener or a connect ends at once
    /// once cancelled (its call dropped), though its bound is long: the
    /// machine thread is free, and the socket keeps blocking as before.
    #[cfg(unix)]
    #[test]
    fn a_cancelled_wait_ends_at_once() {
        let net = Arc::new(plugin_net(&[], Duration::from_secs(20)));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (_server, _) = listener.accept().unwrap();
        let ended = |job: Box<dyn FnOnce(&Cancelled) -> ErrorKind + Send>| {
            let (cancelled, cancel) = cancellable(None).unwrap();
            let waiting = std::thread::spawn(move || job(&cancelled));
            std::thread::sleep(Duration::from_millis(100));
            assert!(!waiting.is_finished());
            let began = std::time::Instant::now();
            cancel();
            let kind = waiting.join().unwrap();
            assert!(
                began.elapsed() < Duration::from_secs(1),
                "{:?}",
                began.elapsed()
            );
            kind
        };
        let socket = Arc::new(Socket::Stream(client));
        let (n, s) = (net.clone(), socket.clone());
        let kind = ended(Box::new(move |c| {
            n.wait_on(s.tcp(), false, Wait::Machine(c), || {
                s.tcp().read(&mut [0u8; 4])
            })
            .unwrap_err()
            .kind()
        }));
        assert_eq!(kind, ErrorKind::Interrupted);
        // Blocking again: a read waits for its timeout.
        socket
            .tcp()
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let err = socket.tcp().read(&mut [0u8; 4]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::WouldBlock);
        listener.set_nonblocking(true).unwrap();
        let kind = ended(Box::new(move |c| {
            accept_within(&listener, Duration::from_secs(20), Some(c))
                .unwrap_err()
                .kind()
        }));
        assert_eq!(kind, ErrorKind::Interrupted);
    }

    /// The program's own read timeout, shorter than the plugin's bound,
    /// ends its read, and a socket it made non-blocking never waits.
    #[cfg(unix)]
    #[test]
    fn a_plugins_read_keeps_the_programs_own_timeout() {
        let net = plugin_net(&[], Duration::from_secs(20));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        client
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let began = std::time::Instant::now();
        let err = net
            .wait_on(&client, false, Wait::Here, || (&client).read(&mut [0u8; 4]))
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::WouldBlock);
        assert!(began.elapsed() < Duration::from_secs(2));
        server.write_all(b"hi").unwrap();
        let mut got = [0u8; 4];
        let n = net
            .wait_on(&client, false, Wait::Here, || (&client).read(&mut got))
            .unwrap();
        assert_eq!(&got[..n], b"hi");
        client.set_nonblocking(true).unwrap();
        let began = std::time::Instant::now();
        let err = net
            .wait_on(&client, false, Wait::Here, || (&client).read(&mut got))
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::WouldBlock);
        assert!(began.elapsed() < Duration::from_millis(50));
        // Still non-blocking, as the program left it.
        assert!(nonblocking(std::os::fd::AsRawFd::as_raw_fd(&client)).unwrap());
    }

    /// A test certificate (`crates/oxeon-cli/tests/tls`): `localhost.pem`,
    /// signed by `ca.pem`.
    #[cfg(all(feature = "tls", unix))]
    fn tls_file(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../oxeon-cli/tests/tls")
                .join(name),
        )
        .unwrap()
    }

    /// A program's TLS write whose bytes rustls took but whose sending then
    /// timed out (the server not reading, the socket's write timeout 200
    /// ms) counts them as written, as `rustls::Stream::write` does: the
    /// next write reports the timeout, and every byte taken arrives once
    /// (a write failed after taking its bytes would send them twice when
    /// tried again).
    #[cfg(all(feature = "tls", unix))]
    #[test]
    fn a_tls_write_whose_send_stalls_counts_its_bytes() {
        use rustls::pki_types::pem::PemObject;
        use rustls::pki_types::{CertificateDer, PrivateKeyDer};
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let certs = CertificateDer::pem_slice_iter(&tls_file("localhost.pem"))
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let key = PrivateKeyDer::from_pem_slice(&tls_file("localhost.key")).unwrap();
        let server = Arc::new(
            rustls::ServerConfig::builder_with_provider(provider.clone())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(certs, key)
                .unwrap(),
        );
        let mut roots = rustls::RootCertStore::empty();
        for c in CertificateDer::pem_slice_iter(&tls_file("ca.pem")) {
            roots.add(c.unwrap()).unwrap();
        }
        let client = Arc::new(
            rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = listener.local_addr().unwrap();
        let (go, read_now) = std::sync::mpsc::channel::<()>();
        let reader = std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            let conn = rustls::ServerConnection::new(server).unwrap();
            let mut s = rustls::StreamOwned::new(conn, tcp);
            while s.conn.is_handshaking() {
                s.conn.complete_io(&mut s.sock).unwrap();
            }
            let _ = read_now.recv();
            let (mut got, mut buf) = (0, vec![0u8; 1 << 16]);
            while let Ok(n @ 1..) = s.read(&mut buf) {
                got += n;
            }
            got
        });
        let mut tcp = TcpStream::connect(at).unwrap();
        let mut conn =
            rustls::ClientConnection::new(client, "localhost".try_into().unwrap()).unwrap();
        while conn.is_handshaking() {
            conn.complete_io(&mut tcp).unwrap();
        }
        tcp.set_write_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        let fd = std::os::fd::AsRawFd::as_raw_fd(&tcp);
        let socket = Socket::Tls(Box::new(TlsSocket {
            stream: Mutex::new(rustls::StreamOwned::new(conn, tcp)),
            fd,
        }));
        let net = NetState::new(Vec::new(), Vec::new(), Default::default());
        let chunk = vec![7u8; 1 << 16];
        let (mut taken, mut failed) = (0, None);
        let began = std::time::Instant::now();
        while failed.is_none() && began.elapsed() < Duration::from_secs(30) {
            match write(&net, &socket, &chunk, Wait::Here) {
                Ok(n) => taken += n,
                Err(e) => failed = Some(e),
            }
        }
        assert_eq!(failed, Some(EAGAIN), "{taken}");
        // A flush (`TLS_FLUSH`) reports it too, while the server doesn't
        // read; once it does, the flush sends what's held, and a flush with
        // nothing held is fine.
        let s = tls_of(&socket);
        let err = tls_send(&net, s, false, Wait::Here).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::WouldBlock);
        go.send(()).unwrap();
        lock(s).sock.set_write_timeout(None).unwrap();
        tls_send(&net, s, false, Wait::Here).unwrap();
        assert!(!lock(s).conn.wants_write());
        tls_send(&net, s, false, Wait::Here).unwrap();
        tls_send(&net, s, true, Wait::Here).unwrap();
        lock(s).sock.shutdown(Shutdown::Write).unwrap();
        assert_eq!(reader.join().unwrap(), taken);
    }

    /// `tcp_shutdown` on TLS: 0..=2 say it's done (`close_notify`), 3 only
    /// flushes, and any other `how` is `EINVAL` with nothing sent, as on
    /// plain TCP.
    #[cfg(feature = "tls")]
    #[test]
    fn a_tls_shutdown_with_an_unknown_how_sends_nothing() {
        for how in 0..=2 {
            assert_eq!(tls_shutdown_close(how), Some(true), "{how}");
        }
        assert_eq!(tls_shutdown_close(TLS_FLUSH), Some(false));
        for how in [-1, 4, i32::MAX, i32::MIN] {
            assert_eq!(tls_shutdown_close(how), None, "{how}");
        }
    }
}
