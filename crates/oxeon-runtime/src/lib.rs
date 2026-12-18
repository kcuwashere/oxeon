//! Sandboxed execution of compiled Oxeon modules.
//!
//! This crate knows nothing about Bevy. It owns the sandbox policy:
//! - **Fuel**: each call gets a budget, so a runaway mod traps instead of
//!   freezing the host. Oxeon's code generation meters every module: it
//!   charges the exported `oxeon_fuel` global as it runs, in any engine.
//! - **A memory limit** per instance.
//! - **What a call asks of the host is bounded**: each command, message,
//!   resource and log it records costs fuel by the bytes it copies, and one
//!   call may record only so many, of so many bytes ([`RuntimeConfig`]).
//! - **NaN canonicalization** (native only): float results are identical
//!   across machines.
//! - **No ambient authority**: modules get only the host functions below.
//!
//! Two backends, with the same API: Wasmtime natively, and the browser's own
//! WebAssembly engine on `wasm32`, where only metered modules with a
//! bounded memory are accepted.

#[cfg(not(target_arch = "wasm32"))]
mod editor;
#[cfg(all(not(target_arch = "wasm32"), feature = "wasi"))]
mod extensions;
#[cfg(all(not(target_arch = "wasm32"), feature = "wasi"))]
mod handles;
#[cfg(all(not(target_arch = "wasm32"), feature = "wasi"))]
mod machine;
#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(all(not(target_arch = "wasm32"), feature = "wasi"))]
mod net;
#[cfg(all(not(target_arch = "wasm32"), feature = "wasi"))]
mod process;
#[cfg(all(not(target_arch = "wasm32"), feature = "wasi"))]
mod term;
#[cfg(all(not(target_arch = "wasm32"), feature = "wasi"))]
pub use term::restore_terminal;
#[cfg(all(not(target_arch = "wasm32"), feature = "wasi"))]
mod threads;
#[cfg(all(not(target_arch = "wasm32"), feature = "wasi"))]
mod tls;
#[cfg(not(target_arch = "wasm32"))]
pub use native::{LoadedModule, ModInstance, Runtime};
#[cfg(all(not(target_arch = "wasm32"), feature = "wasi"))]
pub use threads::ThreadFailure;

// (Natively only its tests: Wasmtime's WASI is the operating system there.)
#[cfg(any(target_arch = "wasm32", test))]
mod browser_os;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::{LoadedModule, ModInstance, OutputSink, Runtime};

/// The exported `i64` global a metered module counts its fuel down in. It
/// traps when the count goes below zero.
pub const FUEL_GLOBAL: &str = "oxeon_fuel";

/// The exported `i32` global that is a module's stack pointer. Its stack
/// grows down to address 0: below that (negative), it has overflowed.
pub const STACK_GLOBAL: &str = "oxeon_stack";

/// The exported `i32` global that is the list of cleanups a panic runs
/// (the innermost function's entry, 0 when there's none), and the one
/// that says a panic is running them.
pub(crate) const UNWIND_GLOBAL: &str = "oxeon_unwind";
pub(crate) const UNWINDING_GLOBAL: &str = "oxeon_unwinding";

/// The exported function that runs the registered cleanups: what a panic
/// calls, and the host after catching a trap Rust panics on (dividing by
/// zero), whose frames are still there until it resets the stack.
pub(crate) const UNWIND_EXPORT: &str = "oxeon_unwind_run";

/// What a wait no other thread could end says (a `Mutex` locked twice by
/// one thread, where Rust would hang).
pub(crate) const DEADLOCK: &str =
    "deadlock: the thread waits for itself, and no other thread could wake it";

/// What an overflowing stack says.
pub(crate) const STACK_OVERFLOW: &str =
    "stack overflow: the calls go too deep, or their values are too big";

/// The function a module with the free-list allocator exports, for the host
/// to allocate in its memory (`size` in, address out). The host then never
/// resets that module's heap.
pub const ALLOC_EXPORT: &str = "oxeon_alloc";

/// The exported function that runs the program's panic hook
/// (`std::panic::set_hook`), if it has one: given the panic's message as
/// the host shows it (`panicked at src/main.ox:3:5: boom`, its address and
/// length as `format` gives text), it returns 1 if a hook ran, so the host
/// doesn't show the message itself.
pub const PANIC_HOOK_EXPORT: &str = "oxeon_panic_hook";

/// The fuel of a program with `fuel = "unlimited"`: more than it could
/// spend running for centuries (it's never a mod's).
pub const UNLIMITED_FUEL: u64 = 1 << 62;

#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("failed to compile module: {0}")]
    Compile(String),
    #[error("failed to instantiate module: {0}")]
    Instantiate(String),
    #[error("module does not export `{0}` with the expected signature")]
    MissingExport(String),
    /// The call stopped: a panic, dividing by zero, ... (see
    /// [`HostCall::Panic`] for a panic's message).
    #[error("{0}")]
    Trap(String),
    #[error("ran out of fuel (it ran too long)")]
    OutOfFuel,
    /// The call ran longer than [`RuntimeConfig::call_time_limit`].
    #[error("the call took longer than its time limit ({0:?})")]
    TimedOut(std::time::Duration),
    /// Its memory couldn't grow to fit an allocation of this many bytes:
    /// the runtime's memory limit, or WebAssembly's 4 GiB.
    #[error("memory allocation of {0} bytes failed")]
    OutOfMemory(u32),
    /// The program called `std::process::exit` with this code.
    #[error("the program exited with status {0}")]
    Exit(i32),
    /// The program called `std::process::abort`: a host that runs it as
    /// a process aborts too, as a Rust program does.
    #[error("the program aborted")]
    Aborted,
    #[error("memory access failed: {0}")]
    Memory(String),
    #[error("{0}")]
    Denied(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeConfig {
    /// The fuel each call gets: roughly, how many instructions it may run.
    pub fuel_per_instance: u64,
    /// Native only: browsers don't canonicalize NaNs.
    pub canonicalize_nans: bool,
    /// The most linear memory one instance may use, in bytes. Growing past
    /// it traps the mod (it doesn't touch the game).
    pub max_memory_bytes: usize,
    /// Where mods' random numbers (`rand::random`) start; `None` seeds each
    /// instance differently. A fixed seed gives every instance the same
    /// numbers, for tests and replays.
    pub random_seed: Option<u64>,
    /// What mods may do. A module that uses something denied is refused
    /// when it's loaded, with an error saying what.
    pub capabilities: Capabilities,
    /// The longest a call may run, however it spends its fuel (waiting on
    /// the host, slow memory, ...), checked about every 10 ms: a call that
    /// runs longer stops with [`RuntimeError::TimedOut`]. Native only (a
    /// browser can't interrupt WebAssembly). `None`, the default, leaves it
    /// to fuel; with a limit, compiled code checks the time as it runs,
    /// which costs a little speed.
    pub call_time_limit: Option<std::time::Duration>,
    /// The most commands, messages, resources and logs one call may record
    /// for the host. Asking for more fails the call, and nothing it asked
    /// for is applied.
    pub max_recorded_calls: usize,
    /// The most bytes one call's recorded commands, messages, resources and
    /// logs may copy out of its memory, together. Asking for more fails the
    /// call.
    pub max_recorded_bytes: usize,
    /// Records where each panic happened ([`HostCall::Backtrace`]), as
    /// Rust's runtime does with `RUST_BACKTRACE=1`. Native only.
    pub backtraces: bool,
    /// Gives modules the editor's calls (`oxeon_editor`), answered while
    /// [`ModInstance::with_editor`] runs. Only the editor's app sets it:
    /// with it off (the default), a module importing `oxeon_editor` is
    /// refused when it's loaded. Native only.
    pub editor_calls: bool,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            fuel_per_instance: 10_000_000,
            canonicalize_nans: true,
            max_memory_bytes: 64 << 20,
            random_seed: None,
            capabilities: Capabilities::default(),
            call_time_limit: None,
            max_recorded_calls: 100_000,
            max_recorded_bytes: 16 << 20,
            backtraces: false,
            editor_calls: false,
        }
    }
}

/// What a mod may ask the host for, beyond computing: each is a group of
/// host functions. All are allowed by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// `info!`, `println!` and the other logging macros.
    pub log: bool,
    /// `rand::random` and friends.
    pub random: bool,
    /// `Commands`: spawning, inserting and despawning.
    pub commands: bool,
    /// `MessageWriter::write`.
    pub messages: bool,
    /// `app.init_resource` and `app.insert_resource` (a mod's own resources).
    pub resources: bool,
    /// `AssetServer::load`: loading the game's assets (images, sounds, ...)
    /// from its assets folder.
    pub assets: bool,
}

impl Default for Capabilities {
    fn default() -> Self {
        Capabilities::ALL
    }
}

impl Capabilities {
    pub const ALL: Capabilities = Capabilities {
        log: true,
        random: true,
        commands: true,
        messages: true,
        resources: true,
        assets: true,
    };
    pub const NONE: Capabilities = Capabilities {
        log: false,
        random: false,
        commands: false,
        messages: false,
        resources: false,
        assets: false,
    };
    /// Their names, as `oxeon run --allow` takes them.
    pub const NAMES: [&'static str; 6] = [
        "log",
        "random",
        "commands",
        "messages",
        "resources",
        "assets",
    ];

    /// The capability `name` (from [`Capabilities::NAMES`]), to change.
    pub fn get_mut(&mut self, name: &str) -> Option<&mut bool> {
        Some(match name {
            "log" => &mut self.log,
            "random" => &mut self.random,
            "commands" => &mut self.commands,
            "messages" => &mut self.messages,
            "resources" => &mut self.resources,
            "assets" => &mut self.assets,
            _ => return None,
        })
    }

    /// The capability a host function needs (`oxeon_host`'s table): its
    /// name, whether it's allowed, and what in Oxeon uses it.
    fn of_import(&self, name: &str) -> Option<(&'static str, bool, &'static str)> {
        let import = oxeon_host::find(oxeon_host::Module::Oxeon, name)?;
        let oxeon_host::Need::Capability(c) = import.need else {
            return None;
        };
        let allowed = match c {
            oxeon_host::Capability::Log => self.log,
            oxeon_host::Capability::Random => self.random,
            oxeon_host::Capability::Commands => self.commands,
            oxeon_host::Capability::Messages => self.messages,
            oxeon_host::Capability::Resources => self.resources,
            oxeon_host::Capability::Assets => self.assets,
        };
        Some((c.name(), allowed, import.uses))
    }

    /// Refuses a module whose imports (from the `oxeon` module) need a
    /// capability that isn't allowed.
    pub(crate) fn check<'a>(
        &self,
        imports: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), RuntimeError> {
        let mut denied: Vec<String> = Vec::new();
        for name in imports {
            if let Some((cap, false, what)) = self.of_import(name) {
                let line = format!("`{cap}`, which it needs for {what}");
                if !denied.contains(&line) {
                    denied.push(line);
                }
            }
        }
        if denied.is_empty() {
            Ok(())
        } else {
            Err(RuntimeError::Denied(format!(
                "the module isn't allowed what it uses: {}",
                denied.join("; ")
            )))
        }
    }
}

/// The module WASI Preview 1's functions are imported from.
pub const WASI_MODULE: &str = oxeon_host::Module::Wasi.name();

/// The module a program's network functions (`std::net`) are imported
/// from: Oxeon's own, as WASI Preview 1 can't open a connection. Checked
/// with WASI's, as `oxeon_net/<function>`.
pub const NET_MODULE: &str = oxeon_host::Module::Net.name();

/// The module the programs a program runs (`std::process::Command`) are
/// reached from: Oxeon's own, as WASI has no processes. Checked with
/// WASI's, as `oxeon_process/<function>`.
pub const PROCESS_MODULE: &str = oxeon_host::Module::Process.name();

/// The module the terminal's raw mode and size (`crossterm::terminal`) are
/// imported from: Oxeon's own, as WASI has neither.
pub const TERM_MODULE: &str = oxeon_host::Module::Term.name();

/// The module a program's threads' functions (`std::thread`) are imported
/// from: Oxeon's own. Checked with WASI's, as `oxeon_thread/<function>`.
pub const THREAD_MODULE: &str = oxeon_host::Module::Thread.name();

/// What a program may reach of the operating system, through WASI: given
/// per run (`[sandbox]` and `oxeon run`'s options), never to mods.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OsGrants {
    /// The program's arguments (`std::env::args`), its name first.
    pub args: Vec<String>,
    /// The environment variables it can read (`std::env::var`).
    pub env: Vec<(String, String)>,
    /// Its input (`std::io::stdin`); without it, the input is empty.
    pub stdin: bool,
    /// The clocks (`std::time::Instant`, `SystemTime`).
    pub clock: bool,
    /// Directories mapped in (`std::fs`), each where the program sees it.
    pub dirs: Vec<DirGrant>,
    /// Where it may connect (`std::net::TcpStream::connect`): `host:port`,
    /// or `host:*` for any port.
    pub connect: Vec<String>,
    /// Where it may listen (`std::net::TcpListener::bind`) or bind a UDP
    /// socket (`UdpSocket::bind`), the same way. A UDP socket may send
    /// where `connect` lists, and to whoever it has received from.
    pub listen: Vec<String>,
    /// How many threads besides `main` it may run at once
    /// (`std::thread::spawn`); 0, none.
    pub threads: usize,
    /// The terminal (`crossterm::terminal`): raw mode, with `stdin`, and
    /// its size.
    pub terminal: bool,
    /// The programs it may run (`std::process::Command`).
    pub process: Vec<ProcessGrant>,
    /// The host extensions it may use (`ext:<name>`), by name: the
    /// runtime has them ([`Runtime::add_extension`]), and the program
    /// reaches each through its functions (`ext::<name>`).
    pub extensions: Vec<String>,
    /// For an editor plugin's instance, what keeps its calls from holding
    /// the editor ([`PluginBounds`]); `None` for a program, whose calls
    /// wait as Rust's do.
    pub plugin: Option<PluginBounds>,
}

/// What bounds an editor plugin's reach of the machine (docs/EDITOR.md,
/// "Grants"): the editor runs it on its frame, and neither fuel nor the
/// call's time limit stops a host call that waits. A wait also ends with
/// the call's time limit, if that comes first (`PluginWaits`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginBounds {
    /// How long one call may wait: connecting, accepting a connection,
    /// reading or writing one (a timeout set longer is cut to this),
    /// reading a child's output, writing its input, or waiting for it.
    /// Past it, the call fails with `TimedOut` (`WouldBlock` for a
    /// socket's read or write, as Rust's timeouts give), and a child
    /// waited for is killed. Work that takes longer polls (`try_wait`).
    pub wait: std::time::Duration,
    /// How long one call may stay suspended across frames, its waits
    /// together (a call polled each frame, `ModInstance::into_call`):
    /// past it, the mods' plugin drops the call (its wait cancelled, a
    /// child killed) and it fails with `TimedOut`, so a plugin looping
    /// waits never keeps its other systems, and the systems of other mods
    /// writing what it writes, from running.
    pub call_wait: std::time::Duration,
    /// Where a child runs when the plugin names no `current_dir`: its own
    /// folder, not the editor's. Its children's input is also never the
    /// editor's (null unless piped), and git never asks for a password
    /// (`GIT_TERMINAL_PROMPT=0`), which would wait on a terminal.
    pub dir: std::path::PathBuf,
    /// Ports it may never listen on, whatever its `listen` grants: the
    /// editor's own (its BRP and companion ports).
    pub reserved_ports: Vec<u16>,
    /// The ports the editor's sessions hold, shared with the editor: the
    /// plugin's TCP listeners take theirs from it, refused one a session
    /// holds (attached or attaching), and the editor attaches to none they
    /// hold. `None`: only `reserved_ports` are refused.
    pub ports: Option<SharedPorts>,
}

/// The editor's side of the ports an editor plugin's TCP listeners take
/// ([`PluginBounds::ports`]), by number alone (any address, either
/// family): the editor's sessions and the plugin's listeners never share
/// one, so no plugin serves a session's port to read its token.
pub trait PluginPorts: Send + Sync {
    /// Takes `port` for a listener of a plugin's: false, refused, if one
    /// of the editor's sessions holds it.
    fn take(&self, port: u16) -> bool;
    /// Gives back a port [`PluginPorts::take`] gave, when its listener
    /// closes.
    fn give_back(&self, port: u16);
}

/// A shared [`PluginPorts`], compared by identity.
#[derive(Clone)]
pub struct SharedPorts(pub std::sync::Arc<dyn PluginPorts>);

impl std::fmt::Debug for SharedPorts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SharedPorts")
    }
}

impl PartialEq for SharedPorts {
    fn eq(&self, other: &SharedPorts) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for SharedPorts {}

/// An editor plugin's instance's [`PluginBounds`], with when the call it
/// runs must end (its time limit, from the call's start): one for its
/// connections, children and sleeps alike. A wait never outlasts the call
/// ([`PluginWaits::within`]), which fails as running too long does when
/// the host function returns past its end (the instance's call hook):
/// waiting longer would only hold the editor's frame.
#[cfg(all(not(target_arch = "wasm32"), feature = "wasi"))]
#[derive(Debug)]
pub(crate) struct PluginWaits {
    pub(crate) bounds: PluginBounds,
    /// When the running call must end; `None` without a time limit.
    call_ends: std::sync::Mutex<Option<std::time::Instant>>,
    /// Where its waits on the machine wait, off the editor's frame.
    pub(crate) machine: crate::machine::Machine,
    /// The running call is polled across frames (`ModInstance::into_call`),
    /// so its waits suspend it; and how many blocking calls run nested in
    /// it (`call_back`). A wait in a call run to its end on the frame
    /// (`ModInstance::call`) or nested still counts against its time limit.
    off_frame: std::sync::atomic::AtomicBool,
    nested: std::sync::atomic::AtomicUsize,
    /// Where its WASI file operations run (`crate::machine::FileOps`).
    pub(crate) files: crate::machine::FileOps,
    /// A file operation waits, the call suspended: since when, and what
    /// was left of the call's time limit ([`PluginWaits::stall`]).
    stalled: std::sync::Mutex<Option<(std::time::Instant, Option<std::time::Duration>)>>,
    /// A wait on the machine thread runs (`native::on_machine`), bounded
    /// by its own job.
    on_machine: std::sync::atomic::AtomicBool,
}

#[cfg(all(not(target_arch = "wasm32"), feature = "wasi"))]
impl PluginWaits {
    pub(crate) fn new(bounds: PluginBounds) -> PluginWaits {
        PluginWaits {
            bounds,
            call_ends: std::sync::Mutex::new(None),
            machine: crate::machine::Machine::default(),
            off_frame: std::sync::atomic::AtomicBool::new(false),
            nested: std::sync::atomic::AtomicUsize::new(0),
            files: crate::machine::FileOps::default(),
            stalled: std::sync::Mutex::new(None),
            on_machine: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// A wait on the machine thread starts (`true`) or ends.
    pub(crate) fn set_on_machine(&self, waits: bool) {
        self.on_machine
            .store(waits, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether a wait on the machine thread runs.
    pub(crate) fn on_machine(&self) -> bool {
        self.on_machine.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// A file operation goes on waiting, its call suspended: the wait
    /// isn't counted against the call's time limit
    /// ([`PluginWaits::suspends`]) until it returns
    /// ([`PluginWaits::unstall`]).
    pub(crate) fn stall(&self) {
        let left = self.suspends();
        *self.stalled.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((std::time::Instant::now(), left));
    }

    /// Since when a file operation waits with its call suspended.
    pub(crate) fn stalled_since(&self) -> Option<std::time::Instant> {
        self.stalled
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map(|(since, _)| since)
    }

    /// The stalled file operation returned (or was given up): the call
    /// resumes ([`PluginWaits::resumes`]) with what was left of its time
    /// limit, given back for its epoch deadline.
    pub(crate) fn unstall(&self) -> Option<Option<std::time::Duration>> {
        let (_, left) = self
            .stalled
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()?;
        self.resumes(left);
        Some(left)
    }

    /// When the running call must end, if it has a time limit and isn't
    /// suspended.
    pub(crate) fn ends(&self) -> Option<std::time::Instant> {
        *self.call_ends.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The call suspends to wait on the machine thread: what's left of its
    /// time limit, which the wait doesn't count against.
    ///
    /// Until it resumes, a wait is bound by [`PluginBounds::wait`] alone:
    /// it holds no frame.
    pub(crate) fn suspends(&self) -> Option<std::time::Duration> {
        let ends = self
            .call_ends
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        ends.map(|e| e.saturating_duration_since(std::time::Instant::now()))
    }

    /// The call starting is polled across frames (`true`) or run to its
    /// end on the frame.
    pub(crate) fn set_off_frame(&self, off: bool) {
        self.off_frame
            .store(off, std::sync::atomic::Ordering::Relaxed);
    }

    /// A blocking call starts (`true`) or ends inside the running one.
    pub(crate) fn nest(&self, starts: bool) {
        use std::sync::atomic::Ordering::Relaxed;
        if starts {
            self.nested.fetch_add(1, Relaxed);
        } else {
            self.nested.fetch_sub(1, Relaxed);
        }
    }

    /// Whether a wait now suspends the call, off the frame: the call is
    /// polled across frames, and no blocking call runs nested in it.
    pub(crate) fn may_suspend(&self) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        self.off_frame.load(Relaxed) && self.nested.load(Relaxed) == 0
    }

    /// The call resumes with `left` of its time limit (from
    /// [`PluginWaits::suspends`]).
    pub(crate) fn resumes(&self, left: Option<std::time::Duration>) {
        *self.call_ends.lock().unwrap_or_else(|e| e.into_inner()) =
            left.map(|l| std::time::Instant::now() + l);
    }

    /// A call starts, which may run for `limit`.
    pub(crate) fn call_starts(&self, limit: Option<std::time::Duration>) {
        *self.call_ends.lock().unwrap_or_else(|e| e.into_inner()) =
            limit.map(|l| std::time::Instant::now() + l);
    }

    /// How long a wait that starts now and wants `wanted` may last: no
    /// longer than what's left of the call, and never zero (which a
    /// socket's timeout can't be) unless `wanted` is.
    pub(crate) fn within(&self, wanted: std::time::Duration) -> std::time::Duration {
        let ends = *self.call_ends.lock().unwrap_or_else(|e| e.into_inner());
        let left = ends.map_or(wanted, |e| {
            e.saturating_duration_since(std::time::Instant::now())
        });
        wanted.min(left.max(std::time::Duration::from_millis(1)))
    }

    /// Whether the running call is past its time limit.
    pub(crate) fn ended(&self) -> bool {
        self.call_ends
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|e| std::time::Instant::now() >= e)
    }

    /// How long a wait on the machine that starts now may last: the bound
    /// ([`PluginBounds::wait`]), or less, what's left of the call.
    pub(crate) fn wait(&self) -> std::time::Duration {
        self.within(self.bounds.wait)
    }
}

/// Whether `host` (of a `host:port` grant) names this machine itself: a
/// loopback or unspecified address, or `localhost`.
pub fn is_loopback_host(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host.to_ascii_lowercase().ends_with(".localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified())
}

/// Whether `ip` is an address of the internet at large: not this machine
/// (loopback, unspecified), not a private or local network's (`10/8`,
/// `172.16/12`, `192.168/16`, `100.64/10`, link-local, IPv6's unique local
/// and link-local), nor multicast or broadcast. An IPv4 address written as
/// IPv6 (`::ffff:a.b.c.d`, `64:ff9b::a.b.c.d`) is judged as IPv4.
pub fn is_public_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            !(v4.is_loopback()
                || v4.is_unspecified()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
                || a == 0
                || (a == 100 && (64..128).contains(&b)))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_ip(IpAddr::V4(v4));
            }
            let s = v6.segments();
            if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                let [_, _, _, _, _, _, hi, lo] = s;
                let v4 = std::net::Ipv4Addr::from(((hi as u32) << 16) | lo as u32);
                return is_public_ip(IpAddr::V4(v4));
            }
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                || s[..6] == [0, 0, 0, 0, 0, 0])
        }
    }
}

/// For a plugin's `connect` to `addr` (allowed by `grants`): whether it may
/// reach `to`, one of the addresses `addr` was looked up as. An address
/// that isn't public ([`is_public_ip`]) only when the grant names it: `addr`
/// is that address written out (`192.168.1.5:80`), or, for this machine,
/// `localhost`. A name granted (`example.com:*`) that a lookup turns into
/// this machine or the local network (DNS rebinding) reaches no program
/// there, the editor's and the game's among them.
pub fn plugin_may_reach(addr: &str, grants: &[String], to: std::net::SocketAddr) -> bool {
    if !connect_allowed(addr, grants) {
        return false;
    }
    if is_public_ip(to.ip()) {
        return true;
    }
    let Some((host, _)) = split_host_port(addr) else {
        return false;
    };
    let plain = |ip: std::net::IpAddr| match ip {
        std::net::IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, std::net::IpAddr::V4),
        v4 => v4,
    };
    match host.parse::<std::net::IpAddr>() {
        Ok(named) => plain(named) == plain(to.ip()),
        Err(_) => {
            is_loopback_host(host) && (plain(to.ip()).is_loopback() || to.ip().is_unspecified())
        }
    }
}

/// A program a program may run: the name it runs it by
/// (`Command::new("git")`), and where it is. Without a path, the name is
/// looked up on the host's `PATH` before the program runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessGrant {
    pub name: String,
    pub path: Option<std::path::PathBuf>,
}

/// Whether `addr`, as a program asked to connect to it (`host:port`), is
/// one `grants` lists (`host:port` or `host:*`). The host is compared
/// without case, before any name is looked up: a name is granted as
/// itself, and an address only as itself.
pub fn connect_allowed(addr: &str, grants: &[String]) -> bool {
    let Some((host, port)) = split_host_port(addr) else {
        return false;
    };
    if port.parse::<u16>().is_err() {
        return false;
    }
    grants.iter().any(|g| {
        split_host_port(g)
            .is_some_and(|(h, p)| h.eq_ignore_ascii_case(host) && (p == "*" || p == port))
    })
}

/// `host` and `port` of `host:port` (`[::1]:80` for IPv6).
fn split_host_port(addr: &str) -> Option<(&str, &str)> {
    let (host, port) = addr.rsplit_once(':')?;
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    (!host.is_empty() && !port.is_empty()).then_some((host, port))
}

/// A directory a program can use, read-only or read-write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirGrant {
    /// Where it is on the machine.
    pub host: std::path::PathBuf,
    /// The path the program uses for it.
    pub guest: String,
    pub write: bool,
}

/// What a function imported from the operating system needs (`oxeon_host`'s
/// table; `fd_write`, or `oxeon_net/tcp_connect` for Oxeon's own modules):
/// the grant's name, whether it's granted, and what in Oxeon uses it.
/// `None` for what every program has (output, arguments, the variables it
/// was given, and files in the directories it was given).
fn wasi_need(name: &str, grants: &OsGrants) -> Option<(&'static str, bool, &'static str)> {
    use oxeon_host::{Grant, Need};
    let Some(import) = oxeon_host::find_os(name) else {
        return Some((
            "an unknown part of the operating system",
            false,
            "what it imports",
        ));
    };
    let granted = |g: Grant| match g {
        Grant::Clock => grants.clock,
        Grant::Net => !grants.connect.is_empty() || !grants.listen.is_empty(),
        Grant::Listen => !grants.listen.is_empty(),
        Grant::Terminal => grants.terminal,
        Grant::Process => !grants.process.is_empty(),
        Grant::Threads => grants.threads > 0,
    };
    match import.need {
        Need::Nothing | Need::Capability(_) => None,
        Need::Grant(g) => Some((g.name(), granted(g), import.uses)),
        Need::Unavailable(g) => Some((g.name(), false, import.uses)),
    }
}

/// Checks a module's WASI imports: refused for a mod (`grants` is `None`),
/// checked against a program's grants.
pub(crate) fn check_wasi<'a>(
    imports: impl IntoIterator<Item = &'a str>,
    grants: Option<&OsGrants>,
) -> Result<(), RuntimeError> {
    let mut denied: Vec<String> = Vec::new();
    for name in imports {
        let Some(grants) = grants else {
            let import = match name.split_once('/') {
                Some((module, f)) => format!("{module}.{f}"),
                None => format!("{WASI_MODULE}.{name}"),
            };
            return Err(RuntimeError::Denied(format!(
                "the mod uses the operating system (`{import}`), which mods can't: \
                 they reach the game only through its systems"
            )));
        };
        // A host extension's function (`oxeon_ext_test/add`): granted by
        // its name (`ext:test`).
        if let Some(ext) = name
            .split_once('/')
            .and_then(|(m, _)| oxeon_host::extension_of(m))
        {
            if !grants.extensions.iter().any(|e| e == ext) {
                let line = format!("`ext:{ext}`, which it needs for the host extension `{ext}`");
                if !denied.contains(&line) {
                    denied.push(line);
                }
            }
            continue;
        }
        if let Some((cap, false, what)) = wasi_need(name, grants) {
            let line = format!("`{cap}`, which it needs for {what}");
            if !denied.contains(&line) {
                denied.push(line);
            }
        }
    }
    if denied.is_empty() {
        Ok(())
    } else {
        // (`process` lists programs: `--allow` can't grant it.)
        let option = if denied.iter().all(|d| d.starts_with("`process`")) {
            "`oxeon run --process NAME`"
        } else {
            "`oxeon run --allow`"
        };
        Err(RuntimeError::Denied(format!(
            "the program isn't allowed what it uses: {} (grant it in `[sandbox]` or with \
             {option})",
            denied.join("; ")
        )))
    }
}

/// The random bits a mod gets from `oxeon.random`: SplitMix64.
#[derive(Debug, Clone)]
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: Option<u64>) -> Rng {
        Rng(seed.unwrap_or_else(fresh_seed))
    }

    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// A seed that differs between instances and runs.
fn fresh_seed() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    #[cfg(not(target_arch = "wasm32"))]
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    #[cfg(target_arch = "wasm32")]
    let time = js_sys::Date::now().to_bits() ^ (js_sys::Math::random() * 9007199254740992.0) as u64;
    let mut rng = Rng(time ^ n.wrapping_mul(0xD1B5_4A32_D192_ED03));
    rng.next()
}

/// Entity ids handed out by `oxeon.spawn` have this bit set until the host
/// spawns the real entities.
pub const PROVISIONAL: u64 = 1 << 63;

/// Something a mod asked the host to do during a call. Recorded, not done:
/// the host applies them after the call returns, like Bevy's `Commands`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostCall {
    /// A new entity, known by this provisional id ([`PROVISIONAL`] set).
    Spawn(u64),
    /// Adds the component with index `component` (in the module's list),
    /// whose bytes were copied from the mod's memory. `joins` when it goes
    /// in with the insert before it, as one bundle
    /// ([`oxeon_host::JOINS_BUNDLE`]).
    Insert {
        entity: u64,
        component: u32,
        bytes: Vec<u8>,
        joins: bool,
    },
    Despawn(u64),
    /// `commands.entity(e).observe(f)`: runs the module's observer with
    /// index `observer` (in its list of observed functions) for the events
    /// targeting `entity`. A closure's captures were copied from the
    /// mod's memory (empty for a function).
    Observe {
        entity: u64,
        observer: u32,
        captures: Vec<u8>,
        /// Where `captures` holds pointers into itself, for a host that
        /// copies what they point to with the closure value and puts it
        /// back in the module's memory elsewhere: none from the module.
        relocs: Vec<u32>,
        /// Where `captures` holds `Arc`s the host keeps apart (left 0),
        /// and the blocks they point to: none from the module.
        arcs: Vec<(u32, u32)>,
    },
    /// `AssetServer::load`: loads the asset at `path` (the bytes the mod
    /// gave, not yet checked to be text) as the asset type with index `ty`
    /// (in the module's list). The mod's handle holds `id`
    /// (`oxeon_host::asset_id` of the path).
    LoadAsset {
        ty: u32,
        id: u64,
        path: Vec<u8>,
    },
    /// Sends a message of the type with index `ty` (in the module's list).
    Write {
        ty: u32,
        bytes: Vec<u8>,
    },
    /// `commands.trigger(event)`: triggers an event of the type with index
    /// `ty` (in the module's list).
    Trigger {
        ty: u32,
        bytes: Vec<u8>,
    },
    /// Adds the mod's resource of the type with index `ty`, all zeros,
    /// unless it exists.
    InitResource {
        ty: u32,
    },
    /// Adds or replaces the mod's resource of the type with index `ty`.
    InsertResource {
        ty: u32,
        bytes: Vec<u8>,
    },
    /// Logs the message at index `site` (in the module's list), filled in
    /// with `args`: each a kind and a value's bits.
    Log {
        site: u32,
        args: Vec<(u32, u64)>,
    },
    /// The program panicked with the message at index `site`, filled in
    /// with `args`; the call then traps. It needs no capability.
    Panic {
        site: u32,
        args: Vec<(u32, u64)>,
    },
    /// The panic before it went to the program's panic hook
    /// (`std::panic::set_hook`), which showed it as it chose: hosts don't
    /// show its message.
    PanicHooked,
    /// Where the panic before it happened, when the host was asked for
    /// backtraces ([`RuntimeConfig::backtraces`]), as Rust's runtime shows
    /// it: `stack backtrace:`, then each frame.
    Backtrace(String),
    /// An allocation of `bytes` didn't fit in the memory the mod may have;
    /// the call then traps. It needs no capability.
    OutOfMemory {
        bytes: u32,
    },
    /// `std::process::exit(code)`: the call then traps, and ends with
    /// [`RuntimeError::Exit`]. It needs no capability (a game refuses it
    /// from a mod).
    Exit {
        code: i32,
    },
    /// `std::process::abort()`: the call then traps, and ends with
    /// [`RuntimeError::Aborted`]. It needs no capability (a game refuses
    /// it from a mod).
    Abort,
}

/// The game's methods a mod calls (M10's host table), for
/// `oxeon.call_method`: given the method's index in the module's list of
/// methods, the mod's memory, the address of its arguments and where a
/// larger result goes, the result's bits, or why the call fails. See
/// `ModInstance::set_methods`.
pub type MethodCalls =
    Box<dyn FnMut(u32, &mut dyn oxeon_host::Memory, u32, u32) -> Result<u64, String> + Send + Sync>;

/// What answers a plugin's editor calls (`oxeon_editor.call`) while
/// [`ModInstance::with_editor`] runs: the request (at most
/// [`oxeon_host::MAX_EDITOR_REQUEST`] bytes); the response, JSON, either
/// `{ "ok": value }` or `{ "error": { "code", "message" } }`. It owns
/// what it needs (it's moved into the instance for the call), and is
/// given back after it.
pub trait EditorCall: std::any::Any + Send + Sync {
    fn call(&mut self, request: &[u8]) -> Vec<u8>;
}

/// Where what answers a plugin's editor calls is lent for each poll of a
/// call that suspends between frames (`ModInstance::call_async`): the
/// call's future owns the instance, so it can't be given as
/// [`ModInstance::with_editor`] gives it. Put in before a poll, taken out
/// after it.
pub type EditorDoor = std::sync::Arc<std::sync::Mutex<Option<Box<dyn EditorCall>>>>;

impl<F: FnMut(&[u8]) -> Vec<u8> + Send + Sync + 'static> EditorCall for F {
    fn call(&mut self, request: &[u8]) -> Vec<u8> {
        self(request)
    }
}

/// An editor call's error response, `{ "error": { "code", "message" } }`.
pub fn editor_error(code: &str, message: &str) -> Vec<u8> {
    let mut quoted = String::from('"');
    for c in message.chars() {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            c if (c as u32) < 0x20 => quoted.push_str(&format!("\\u{:04x}", c as u32)),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    format!(r#"{{"error":{{"code":"{code}","message":{quoted}}}}}"#).into_bytes()
}

/// Refuses a module importing the editor's calls (`oxeon_editor`) from a
/// host that doesn't give them, and one importing a function the module
/// hasn't.
pub(crate) fn check_editor<'a>(
    imports: impl IntoIterator<Item = (&'a str, &'a str)>,
    given: bool,
) -> Result<(), RuntimeError> {
    let editor = oxeon_host::Module::Editor;
    for (module, name) in imports {
        if module != editor.name() {
            continue;
        }
        if !given {
            return Err(RuntimeError::Denied(format!(
                "the module imports `{}::{name}`, the editor's calls, which only the editor gives its plugins",
                editor.name()
            )));
        }
        if oxeon_host::find(editor, name).is_none() {
            return Err(RuntimeError::Denied(format!(
                "the module imports `{}::{name}`, which the editor doesn't have",
                editor.name()
            )));
        }
    }
    Ok(())
}

/// Receives each message a mod logs as it logs it (its site and args), in
/// place of [`HostCall::Log`] entries: see `ModInstance::set_log_sink`.
pub type LogSink = Box<dyn FnMut(u32, &[(u32, u64)]) + Send + Sync>;

impl HostCall {
    /// The panic among `calls`, if the call panicked: its site and args.
    pub fn panic_in(calls: &[HostCall]) -> Option<(u32, &[(u32, u64)])> {
        calls.iter().find_map(|c| match c {
            HostCall::Panic { site, args } => Some((*site, args.as_slice())),
            _ => None,
        })
    }

    /// Whether the panic among `calls` went to the program's panic hook,
    /// which showed it (or chose not to): hosts don't show it then.
    pub fn panic_hooked(calls: &[HostCall]) -> bool {
        calls.iter().any(|c| matches!(c, HostCall::PanicHooked))
    }

    /// The backtrace of the last panic among `calls`, if the host was asked
    /// for backtraces.
    pub fn backtrace_in(calls: &[HostCall]) -> Option<&str> {
        calls.iter().rev().find_map(|c| match c {
            HostCall::Backtrace(text) => Some(text.as_str()),
            _ => None,
        })
    }

    /// The exit code among `calls`, if the program called
    /// `std::process::exit`.
    pub fn exit_in(calls: &[HostCall]) -> Option<i32> {
        calls.iter().find_map(|c| match c {
            HostCall::Exit { code } => Some(*code),
            _ => None,
        })
    }

    /// Whether the program called `std::process::abort` among `calls`.
    pub fn aborted_in(calls: &[HostCall]) -> bool {
        calls.iter().any(|c| matches!(c, HostCall::Abort))
    }

    /// The failed allocation among `calls`, if the call ran out of memory:
    /// its size.
    pub fn out_of_memory_in(calls: &[HostCall]) -> Option<u32> {
        calls.iter().find_map(|c| match c {
            HostCall::OutOfMemory { bytes } => Some(*bytes),
            _ => None,
        })
    }
}

/// Whether a call that trapped inside `oxeon.catch` (`catch_unwind`) is
/// caught: a panic (or a trap Rust panics on: dividing by zero, an
/// overflow) is; running out of fuel or memory, a stack overflow, `exit`,
/// `abort`, a panic in a drop while a panic unwinds (`unwinding`: Rust
/// aborts then) ... aren't, as Rust doesn't unwind from them either.
pub(crate) fn catchable(
    panic_trap: bool,
    out_of_fuel: bool,
    unwinding: bool,
    calls: &[HostCall],
) -> bool {
    panic_trap
        && !out_of_fuel
        && !unwinding
        && HostCall::out_of_memory_in(calls).is_none()
        && HostCall::exit_in(calls).is_none()
        && !HostCall::aborted_in(calls)
}

/// A caught panic's message (the `HostCall::Panic` at or after `start`)
/// becomes a log at the panic level, as Rust prints a caught panic. Returns
/// the message's site and arguments, for its payload (`panic_message`).
pub(crate) fn log_caught_panic(
    calls: &mut Vec<HostCall>,
    start: usize,
    sink: &mut Option<LogSink>,
) -> Option<(u32, Vec<(u32, u64)>)> {
    let i = calls[start..]
        .iter()
        .position(|c| matches!(c, HostCall::Panic { .. }))
        .map(|i| i + start)?;
    let HostCall::Panic { site, args } = calls.remove(i) else {
        unreachable!("found a panic")
    };
    let caught = (site, args.clone());
    // (A caught panic's backtrace isn't shown.)
    if matches!(calls.get(i), Some(HostCall::Backtrace(_))) {
        calls.remove(i);
    }
    // (Its hook showed it, if it went to one.)
    if matches!(calls.get(i), Some(HostCall::PanicHooked)) {
        calls.remove(i);
        return Some(caught);
    }
    match sink {
        Some(sink) => sink(site, &args),
        None => calls.insert(i, HostCall::Log { site, args }),
    }
    Some(caught)
}

/// What `catch` caught, for the payload `panic_message` makes.
pub(crate) enum Caught {
    /// A panic: its message's site and arguments.
    Panic(u32, Vec<(u32, u64)>),
    /// A trap Rust panics on (dividing by zero): what Rust says.
    Trap(String),
}

impl Caught {
    /// The panic among `calls` from `start` (logged), or else the trap.
    pub(crate) fn take(
        calls: &mut Vec<HostCall>,
        start: usize,
        sink: &mut Option<LogSink>,
        trap: &str,
    ) -> Caught {
        match log_caught_panic(calls, start, sink) {
            Some((site, args)) => Caught::Panic(site, args),
            None => Caught::Trap(trap_message(trap)),
        }
    }
}

/// A caught panic's message, rendered for its payload, and whether it was
/// formatted (Rust's payload is then a `String`, else a `&'static str`).
pub(crate) fn caught_message(
    sites: &[Vec<oxeon_syntax::format::Piece>],
    caught: Option<Caught>,
) -> (String, bool) {
    match caught {
        Some(Caught::Panic(site, args)) => (
            sites
                .get(site as usize)
                .map(|pieces| oxeon_syntax::format::render(pieces, &args))
                .unwrap_or_default(),
            !args.is_empty(),
        ),
        Some(Caught::Trap(text)) => (text, false),
        None => (String::new(), false),
    }
}

/// What `panic_message` returns for text stored at `ptr`: its address, its
/// length shifted 32, and the top bit if it was `formatted`.
pub(crate) fn panic_message_bits(ptr: u32, len: usize, formatted: bool) -> u64 {
    ptr as u64 | ((len as u64) & 0x7FFF_FFFF) << 32 | u64::from(formatted) << 63
}

/// What a trap means, as Rust says it, from the engine's description of it
/// (Wasmtime's, or a browser's).
pub(crate) fn trap_message(raw: &str) -> String {
    let raw_lower = raw.to_lowercase();
    let has = |s: &str| raw_lower.contains(s);
    if has("unreachable") {
        "the program panicked".to_owned()
    } else if has("remainder by zero") {
        "attempt to calculate the remainder with a divisor of zero".to_owned()
    } else if has("divide by zero") || has("division by zero") {
        "attempt to divide by zero".to_owned()
    } else if has("integer overflow") || has("unrepresentable") {
        "attempt to divide with overflow".to_owned()
    } else if has("call stack") || has("stack size") || has("stack overflow") {
        STACK_OVERFLOW.to_owned()
    } else if has("out of bounds memory") || has("memory access out of bounds") {
        "out-of-bounds memory access".to_owned()
    } else {
        raw.lines().next().unwrap_or(raw).to_owned()
    }
}

/// The most arguments one log message can have; more are dropped.
pub const MAX_LOG_ARGS: usize = 4096;

/// The fuel each command, message, resource or log a call records costs,
/// besides [`HOST_BYTES_PER_FUEL`]: the host's work to apply it, which the
/// mod's own instructions don't count.
pub const HOST_CALL_FUEL: i64 = 1_000;
/// Each this many bytes a recorded call copies out of the mod's memory
/// costs one fuel.
pub const HOST_BYTES_PER_FUEL: i64 = 4;

/// The fuel a recorded call that copies `bytes` costs.
pub(crate) fn host_call_fuel(bytes: usize) -> i64 {
    HOST_CALL_FUEL.saturating_add(i64::try_from(bytes).unwrap_or(i64::MAX) / HOST_BYTES_PER_FUEL)
}

/// What one call has recorded for the host so far, against
/// [`RuntimeConfig::max_recorded_calls`] and `max_recorded_bytes`.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Recorded {
    calls: usize,
    bytes: usize,
    max_calls: usize,
    max_bytes: usize,
}

impl Recorded {
    pub(crate) fn new(config: &RuntimeConfig) -> Self {
        Recorded {
            max_calls: config.max_recorded_calls,
            max_bytes: config.max_recorded_bytes,
            ..Recorded::default()
        }
    }

    /// Counts one more recorded call that copies `bytes`, checked before
    /// anything is copied. `Err` says what the call went over.
    pub(crate) fn add(&mut self, bytes: usize) -> Result<(), String> {
        let calls = self.calls + 1;
        let total = self.bytes.saturating_add(bytes);
        if calls > self.max_calls {
            return Err(format!(
                "the call asked the game for more than {} commands, messages, resources and logs",
                self.max_calls
            ));
        }
        if total > self.max_bytes {
            return Err(format!(
                "the call asked the game to copy more than {} bytes of commands, messages, resources and logs",
                self.max_bytes
            ));
        }
        self.calls = calls;
        self.bytes = total;
        Ok(())
    }

    /// A new call starts with nothing recorded.
    pub(crate) fn reset(&mut self) {
        self.calls = 0;
        self.bytes = 0;
    }
}

/// A WebAssembly value passed to or returned from a mod.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    I32,
    I64,
    F32,
    F64,
}

impl Value {
    pub fn kind(&self) -> ValueKind {
        match self {
            Value::I32(_) => ValueKind::I32,
            Value::I64(_) => ValueKind::I64,
            Value::F32(_) => ValueKind::F32,
            Value::F64(_) => ValueKind::F64,
        }
    }
}

/// Adds a log argument the mod sent. Text (`ArgKind::Str`) arrives as its
/// address and length, and `text` holds its bytes, read from the mod's
/// memory: it becomes its length and the bytes themselves.
pub(crate) fn push_log_arg(
    args: &mut Vec<(u32, u64)>,
    kind: u32,
    bits: u64,
    text: Option<Vec<u8>>,
) {
    use oxeon_syntax::format::{ArgKind, text_args};
    let new = if kind == ArgKind::Str.code() {
        text_args(&text.unwrap_or_default())
    } else {
        vec![(kind, bits)]
    };
    for arg in new {
        if args.len() < MAX_LOG_ARGS {
            args.push(arg);
        }
    }
}

/// Where the text a `Str` log argument points at is, if `kind` is one:
/// its address and length (at most the most a message shows).
pub(crate) fn text_at(kind: u32, bits: u64) -> Option<(u32, u32)> {
    use oxeon_syntax::format::{ArgKind, MAX_TEXT_BYTES};
    (kind == ArgKind::Str.code()).then(|| {
        (
            bits as u32,
            ((bits >> 32) as u32).min(MAX_TEXT_BYTES as u32),
        )
    })
}

/// The messages `format!` fills in, from the module's `oxeon.format`
/// custom section (written by the compiler).
pub(crate) fn format_sites(wasm: &[u8]) -> Vec<Vec<oxeon_syntax::format::Piece>> {
    use wasmparser::{Parser, Payload};
    for payload in Parser::new(0).parse_all(wasm).flatten() {
        if let Payload::CustomSection(section) = payload
            && section.name() == "oxeon.format"
        {
            let mut bytes = section.data();
            let mut sites = Vec::new();
            while !bytes.is_empty() {
                match oxeon_syntax::format::decode_pieces(&mut bytes) {
                    Some(pieces) => sites.push(pieces),
                    None => break,
                }
            }
            return sites;
        }
    }
    Vec::new()
}

/// What the host shows of a module's panics, from its custom sections (the
/// compiler's): each log site's text before a panic's message, and where
/// its functions' code comes from, for backtraces.
#[derive(Debug, Default)]
pub(crate) struct Panics {
    /// Each log site's text before a panic's message as it's shown
    /// (`panicked at src/main.ox:3:5: `), from `oxeon.panics`, for a panic
    /// hook: empty without one.
    pub prefixes: Vec<String>,
    /// The places `lines` points at (`src/main.ox:3:5`).
    places: Vec<String>,
    /// From `oxeon.lines`: by function index, where its code from each
    /// offset on comes from (an index in `places`, `None` for the
    /// library's code), in order.
    lines: std::collections::HashMap<u32, Vec<(u32, Option<u32>)>>,
}

impl Panics {
    pub(crate) fn read(wasm: &[u8]) -> Panics {
        use wasmparser::{Parser, Payload};
        let mut panics = Panics::default();
        for payload in Parser::new(0).parse_all(wasm).flatten() {
            let Payload::CustomSection(section) = payload else {
                continue;
            };
            match section.name() {
                "oxeon.panics" => {
                    let mut bytes = section.data();
                    while bytes.len() >= 4 {
                        let len =
                            u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
                        let Some(text) = bytes.get(4..4 + len) else {
                            break;
                        };
                        panics
                            .prefixes
                            .push(String::from_utf8_lossy(text).into_owned());
                        bytes = &bytes[4 + len..];
                    }
                }
                "oxeon.lines" => {
                    // (A section that doesn't read is left out.)
                    let _ = panics.read_lines(section.data());
                }
                _ => {}
            }
        }
        panics
    }

    /// Reads `oxeon.lines` (see the compiler's `add_line_tables`).
    fn read_lines(&mut self, data: &[u8]) -> Option<()> {
        let mut r = wasmparser::BinaryReader::new(data, 0);
        let places = r.read_var_u32().ok()?;
        for _ in 0..places {
            let len = r.read_var_u32().ok()? as usize;
            let bytes = r.read_bytes(len).ok()?;
            self.places
                .push(String::from_utf8_lossy(bytes).into_owned());
        }
        let functions = r.read_var_u32().ok()?;
        for _ in 0..functions {
            let index = r.read_var_u32().ok()?;
            let count = r.read_var_u32().ok()?;
            let mut table = Vec::new();
            let mut offset = 0u32;
            for _ in 0..count {
                offset = offset.checked_add(r.read_var_u32().ok()?)?;
                let place = r.read_var_u32().ok()?;
                table.push((offset, place.checked_sub(1)));
            }
            self.lines.insert(index, table);
        }
        Some(())
    }

    /// Where the code at `offset` in function `index` comes from, if it's
    /// the program's own.
    // (Browsers don't record backtraces.)
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn place(&self, index: u32, offset: u32) -> Option<&str> {
        let table = self.lines.get(&index)?;
        let at = table.partition_point(|&(start, _)| start <= offset);
        let (_, place) = table.get(at.checked_sub(1)?)?;
        Some(self.places.get((*place)? as usize)?)
    }

    /// A backtrace as Rust's runtime shows it (`RUST_BACKTRACE=1`): each
    /// frame (a function's index and name, and the offset in it), innermost
    /// first, with where in the program it is.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn backtrace(&self, frames: &[(u32, Option<String>, Option<u32>)]) -> String {
        let mut out = String::from("stack backtrace:");
        let shown = frames.iter().filter(|(_, name, _)| {
            !matches!(name.as_deref(), Some("oxeon_call" | "oxeon_unwind_run"))
        });
        for (n, (index, name, offset)) in shown.enumerate() {
            out.push_str(&format!(
                "\n{n:>4}: {}",
                name.as_deref().unwrap_or("<unknown>")
            ));
            if let Some(place) = offset.and_then(|offset| self.place(*index, offset)) {
                out.push_str(&format!("\n             at {place}"));
            }
        }
        out
    }
}

/// A panic's message as the host shows it, for a panic hook: its site's
/// prefix (`panicked at src/main.ox:3:5: `), then `message`.
pub(crate) fn panic_text(panics: &Panics, site: u32, message: String) -> String {
    match panics.prefixes.get(site as usize) {
        Some(prefix) if !prefix.is_empty() => format!("{prefix}{message}"),
        _ => format!("panicked: {message}"),
    }
}

/// Where `format!`'s text of `len` bytes goes: the heap's next 8-aligned
/// address, from its current top `heap`.
pub(crate) fn format_address(heap: u32) -> u32 {
    heap.div_ceil(8) * 8
}

#[cfg(test)]
mod tests {
    //! Run natively and, with `--target wasm32-unknown-unknown`, in a
    //! JavaScript engine (`wasm-bindgen-test`).
    use super::*;

    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    /// Text modules for the tests, with the fuel global every Oxeon
    /// module has.
    fn module(rt: &Runtime, body: &str) -> LoadedModule {
        let text = format!(
            "(module {body} (global $fuel (export \"oxeon_fuel\") (mut i64) (i64.const 0)))"
        );
        rt.load(&wat::parse_str(text).unwrap()).unwrap()
    }

    /// Charges one unit of fuel, as Oxeon's code generation does.
    const CHARGE: &str = "(global.set $fuel (i64.sub (global.get $fuel) (i64.const 1)))
        (if (i64.lt_s (global.get $fuel) (i64.const 0)) (then unreachable))";

    /// `format!` puts its text in a block from the module's allocator,
    /// which is the module's own code and may call the host in turn.
    #[test]
    fn the_allocator_may_call_the_host() {
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let module = module(
            &rt,
            r#"(import "oxeon" "format" (func $format (param i32) (result i64)))
               (import "oxeon" "spawn" (func $spawn (result i64)))
               (memory (export "memory") 1 1)
               (func (export "oxeon_alloc") (param i32) (result i32)
                 (drop (call $spawn))
                 i32.const 1024)
               (func (export "run") (result i64) (call $format (i32.const 0)))"#,
        );
        let mut instance = rt.instantiate(&module).unwrap();
        assert_eq!(instance.call("run", &[]).unwrap(), vec![Value::I64(1024)]);
        assert_eq!(instance.take_host_calls().len(), 1);
    }

    #[test]
    fn runs_an_export() {
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let module = module(&rt, r#"(func (export "answer") (result i32) i32.const 42)"#);
        let mut instance = rt.instantiate(&module).unwrap();
        assert_eq!(instance.call_i32("answer").unwrap(), 42);
    }

    /// A call that runs past its time limit stops, however much fuel it has
    /// left; the next call gets the whole limit again.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_call_stops_at_its_time_limit() {
        let limit = std::time::Duration::from_millis(50);
        let rt = Runtime::new(RuntimeConfig {
            fuel_per_instance: u64::MAX / 64,
            call_time_limit: Some(limit),
            ..Default::default()
        })
        .unwrap();
        let module = module(
            &rt,
            &format!(
                r#"(func (export "spin") (result i32) (loop $l {CHARGE} (br $l)) i32.const 0)
                   (func (export "answer") (result i32) i32.const 42)"#
            ),
        );
        let mut instance = rt.instantiate(&module).unwrap();
        for _ in 0..2 {
            instance.refuel().unwrap();
            let start = std::time::Instant::now();
            assert!(matches!(
                instance.call_i32("spin"),
                Err(RuntimeError::TimedOut(l)) if l == limit
            ));
            let took = start.elapsed();
            // The upper bound only shows it stopped: a busy CI machine (Windows)
            // can take over a second to deliver the epoch tick.
            assert!(
                took >= limit && took < std::time::Duration::from_secs(10),
                "{took:?}"
            );
        }
        assert_eq!(instance.call_i32("answer").unwrap(), 42);
    }

    /// `refuel_with` gives a call less than its budget, never more.
    #[test]
    fn a_call_can_get_less_fuel() {
        let rt = Runtime::new(RuntimeConfig {
            fuel_per_instance: 10_000,
            ..Default::default()
        })
        .unwrap();
        let module = module(&rt, r#"(func (export "answer") (result i32) i32.const 42)"#);
        let mut instance = rt.instantiate(&module).unwrap();
        instance.refuel_with(300).unwrap();
        assert_eq!(instance.remaining_fuel(), 300);
        instance.refuel_with(u64::MAX).unwrap();
        assert_eq!(instance.remaining_fuel(), 10_000);
        assert_eq!(instance.fuel_budget(), 10_000);
    }

    #[test]
    fn infinite_loop_runs_out_of_fuel() {
        let rt = Runtime::new(RuntimeConfig {
            fuel_per_instance: 10_000,
            ..Default::default()
        })
        .unwrap();
        let module = module(
            &rt,
            &format!(
                r#"(func (export "spin") (result i32) (loop $l {CHARGE} (br $l)) i32.const 0)"#
            ),
        );
        let mut instance = rt.instantiate(&module).unwrap();
        assert!(matches!(
            instance.call_i32("spin"),
            Err(RuntimeError::OutOfFuel)
        ));
        assert_eq!(instance.remaining_fuel(), 0);
        // The next call gets a full budget again.
        instance.refuel().unwrap();
        assert_eq!(instance.remaining_fuel(), 10_000);
    }

    #[test]
    fn missing_export_is_reported() {
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let module = module(&rt, r#"(func (export "answer") (result i32) i32.const 42)"#);
        let mut instance = rt.instantiate(&module).unwrap();
        assert!(matches!(
            instance.call_i32("nope"),
            Err(RuntimeError::MissingExport(_))
        ));
    }

    #[test]
    fn typed_calls() {
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let module = module(
            &rt,
            r#"(func (export "mix") (param i64 f64) (result f64)
                local.get 1 local.get 0 f64.convert_i64_s f64.add)
               (func (export "wide") (param i64) (result i64) local.get 0 i64.const 1 i64.add)"#,
        );
        let mut instance = rt.instantiate(&module).unwrap();
        assert_eq!(
            instance.params("mix"),
            Some(vec![ValueKind::I64, ValueKind::F64])
        );
        let out = instance
            .call("mix", &[Value::I64(2), Value::F64(0.5)])
            .unwrap();
        assert_eq!(out, [Value::F64(2.5)]);
        // 64-bit integers keep all their bits (in JavaScript, as BigInts).
        assert_eq!(
            instance.call("wide", &[Value::I64(i64::MAX - 1)]).unwrap(),
            [Value::I64(i64::MAX)]
        );
        // Wrong argument types are refused rather than passed through.
        assert!(
            instance
                .call("mix", &[Value::I32(2), Value::F64(0.5)])
                .is_err()
        );
    }

    #[test]
    fn memory_grows_and_round_trips() {
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let module = module(&rt, r#"(memory (export "memory") 1 1024)"#);
        let mut instance = rt.instantiate(&module).unwrap();
        // Past the first 64 KiB page: grows the memory.
        instance.write_memory(70_000, &[1, 2, 3]).unwrap();
        assert_eq!(instance.read_memory(70_000, 3).unwrap(), [1, 2, 3]);
    }

    #[test]
    fn memory_is_limited() {
        let runtime = Runtime::new(RuntimeConfig {
            max_memory_bytes: 4 << 16,
            ..Default::default()
        })
        .unwrap();
        // Grows memory by one page per call, trapping when it can't (as
        // Oxeon's allocator does); the limit is four pages.
        let module = module(
            &runtime,
            r#"(memory (export "memory") 1 4)
               (func (export "grow") (result i32)
                 (if (i32.eq (memory.grow (i32.const 1)) (i32.const -1)) (then unreachable))
                 i32.const 0)"#,
        );
        let mut instance = runtime.instantiate(&module).unwrap();
        for _ in 0..3 {
            assert!(instance.call("grow", &[]).is_ok());
        }
        assert!(
            instance.call("grow", &[]).is_err(),
            "growing past the limit traps"
        );
    }

    #[test]
    fn a_log_sink_gets_messages_as_they_are_logged() {
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let module = module(
            &rt,
            r#"(import "oxeon" "log_arg" (func $arg (param i32 i64)))
               (import "oxeon" "log" (func $log (param i32)))
               (import "oxeon" "panic" (func $panic (param i32)))
               (memory (export "memory") 1 1)
               (func (export "run")
                 (call $arg (i32.const 0) (i64.const 5))
                 (call $log (i32.const 3))
                 (call $log (i32.const 4))
                 (call $panic (i32.const 9)))"#,
        );
        let mut instance = rt.instantiate(&module).unwrap();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let s = seen.clone();
        instance.set_log_sink(Some(Box::new(move |site, args| {
            s.lock().unwrap().push((site, args.len()));
        })));
        instance.call("run", &[]).unwrap();
        assert_eq!(*seen.lock().unwrap(), [(3, 1), (4, 0)]);
        // Panics are still recorded, for the host to report.
        assert_eq!(
            instance.take_host_calls(),
            [HostCall::Panic {
                site: 9,
                args: vec![]
            }]
        );
    }

    #[test]
    fn host_calls_are_recorded() {
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let module = module(
            &rt,
            r#"(import "oxeon" "spawn" (func $spawn (result i64)))
               (import "oxeon" "insert" (func $insert (param i64 i32 i32 i32)))
               (memory (export "memory") 1 1)
               (data (i32.const 16) "\01\02\03")
               (func (export "run") (local $e i64)
                 (local.set $e (call $spawn))
                 (call $insert (local.get $e) (i32.const 7) (i32.const 16) (i32.const 3)))"#,
        );
        let mut instance = rt.instantiate(&module).unwrap();
        instance.call("run", &[]).unwrap();
        assert_eq!(
            instance.take_host_calls(),
            [
                HostCall::Spawn(PROVISIONAL),
                HostCall::Insert {
                    entity: PROVISIONAL,
                    component: 7,
                    bytes: vec![1, 2, 3],
                    joins: false,
                },
            ]
        );
    }

    /// `AssetServer::load` records the path and gives the path's id at
    /// once; without the `assets` capability the module is refused.
    #[test]
    fn asset_loads_are_recorded_and_need_their_capability() {
        let wat = r#"(import "oxeon" "load_asset" (func $load (param i32 i32 i32) (result i64)))
               (memory (export "memory") 1 1)
               (data (i32.const 16) "a.png")
               (func (export "run") (result i64)
                 (call $load (i32.const 2) (i32.const 16) (i32.const 5)))"#;
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let mut instance = rt.instantiate(&module(&rt, wat)).unwrap();
        let id = instance.call("run", &[]).unwrap();
        assert_eq!(id, [Value::I64(oxeon_host::asset_id("a.png") as i64)]);
        assert_eq!(
            instance.take_host_calls(),
            [HostCall::LoadAsset {
                ty: 2,
                id: oxeon_host::asset_id("a.png"),
                path: b"a.png".to_vec(),
            }]
        );
        let mut capabilities = Capabilities::ALL;
        *capabilities.get_mut("assets").unwrap() = false;
        let rt = Runtime::new(RuntimeConfig {
            capabilities,
            ..Default::default()
        })
        .unwrap();
        let wasm = wat::parse_str(format!(
            "(module {wat} (global (export \"oxeon_fuel\") (mut i64) (i64.const 0)))"
        ))
        .unwrap();
        match rt.load(&wasm) {
            Err(RuntimeError::Denied(m)) => {
                assert!(
                    m.contains("`assets`") && m.contains("`AssetServer::load`"),
                    "{m}"
                );
            }
            Err(e) => panic!("{e}"),
            Ok(_) => panic!("loaded"),
        }
    }

    /// `oxeon.call_method` reaches the methods the host gives the
    /// instance, with the mod's memory (checked: an address outside it
    /// reads nothing), and returns the result; without methods, or when the
    /// method fails, the call fails with the reason.
    #[test]
    fn methods_reach_the_host_with_the_mods_memory() {
        let wat = r#"(import "oxeon" "call_method" (func $call (param i32 i32 i32) (result i64)))
               (memory (export "memory") 1 1)
               (data (i32.const 16) "\07\00\00\00")
               (func (export "run") (param i32 i32) (result i64)
                 (call $call (local.get 0) (local.get 1) (i32.const 0)))"#;
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let mut instance = rt.instantiate(&module(&rt, wat)).unwrap();
        let err = instance
            .call("run", &[Value::I32(0), Value::I32(16)])
            .unwrap_err();
        assert!(err.to_string().contains("only from a system"), "{err}");
        instance.set_methods(Some(Box::new(|method, memory, args, _ret| {
            if method != 1 {
                return Err(format!("no method {method}"));
            }
            let bytes = memory.read(args, 4).ok_or("outside")?;
            Ok(u32::from_le_bytes(bytes.try_into().unwrap()) as u64 * 3)
        })));
        let out = instance
            .call("run", &[Value::I32(1), Value::I32(16)])
            .unwrap();
        assert_eq!(out, [Value::I64(21)]);
        let err = instance
            .call("run", &[Value::I32(1), Value::I32(65534)])
            .unwrap_err();
        assert!(err.to_string().contains("outside"), "{err}");
        let err = instance
            .call("run", &[Value::I32(2), Value::I32(16)])
            .unwrap_err();
        assert!(err.to_string().contains("no method 2"), "{err}");
        // The methods stay for the next call.
        let out = instance
            .call("run", &[Value::I32(1), Value::I32(16)])
            .unwrap();
        assert_eq!(out, [Value::I64(21)]);

        // Each call costs fuel, and so does what the method reads.
        let rt = Runtime::new(RuntimeConfig {
            fuel_per_instance: 1_000_000,
            ..Default::default()
        })
        .unwrap();
        let mut instance = rt.instantiate(&module(&rt, wat)).unwrap();
        instance.set_methods(Some(Box::new(|method, memory, _args, _ret| {
            memory.read(0, method).ok_or("outside")?;
            Ok(0)
        })));
        instance
            .call("run", &[Value::I32(4), Value::I32(0)])
            .unwrap();
        let small = 1_000_000 - instance.remaining_fuel();
        assert!(small >= HOST_CALL_FUEL as u64, "{small}");
        instance.refuel().unwrap();
        instance
            .call("run", &[Value::I32(65536), Value::I32(0)])
            .unwrap();
        let large = 1_000_000 - instance.remaining_fuel();
        assert!(
            large >= small + 65532 / HOST_BYTES_PER_FUEL as u64,
            "{small} {large}"
        );
    }

    /// A module whose `run` runs `call`, a call to the host import that
    /// `import` declares, `count` times, charging fuel for each turn of its
    /// loop as Oxeon's code generation does.
    fn calling(rt: &Runtime, import: &str, call: &str, count: u32) -> LoadedModule {
        module(
            rt,
            &format!(
                r#"{import}
                   (memory (export "memory") 1 1)
                   (func (export "run") (local $i i32)
                     (loop $l {CHARGE}
                       {call}
                       (local.set $i (i32.add (local.get $i) (i32.const 1)))
                       (br_if $l (i32.lt_u (local.get $i) (i32.const {count})))))"#
            ),
        )
    }

    const SPAWN: &str = r#"(import "oxeon" "spawn" (func $spawn (result i64)))"#;
    const SPAWN_ONE: &str = "(drop (call $spawn))";

    /// What a call asks of the host costs fuel: a spawn the host's work to
    /// apply it, which the mod's own instructions don't count.
    #[test]
    fn host_calls_cost_fuel() {
        let rt = Runtime::new(RuntimeConfig {
            fuel_per_instance: 1_000_000,
            ..Default::default()
        })
        .unwrap();
        let few = calling(&rt, SPAWN, SPAWN_ONE, 100);
        let mut instance = rt.instantiate(&few).unwrap();
        instance.call("run", &[]).unwrap();
        assert!(instance.remaining_fuel() <= 1_000_000 - 100 * HOST_CALL_FUEL as u64);
        assert_eq!(instance.take_host_calls().len(), 100);
        // A thousand spawns cost all of it: the call stops there.
        let many = calling(&rt, SPAWN, SPAWN_ONE, 10_000);
        let mut instance = rt.instantiate(&many).unwrap();
        assert!(matches!(
            instance.call("run", &[]),
            Err(RuntimeError::OutOfFuel)
        ));
        assert!(instance.take_host_calls().len() <= 1_000);
    }

    /// One call may record only so many commands, messages, resources and
    /// logs, of so many bytes, however much fuel it has: past either, the
    /// call fails before anything more is copied.
    #[test]
    fn what_a_call_records_is_limited() {
        let rt = Runtime::new(RuntimeConfig {
            fuel_per_instance: u64::MAX / 64,
            max_recorded_calls: 1_000,
            max_recorded_bytes: 4 << 16,
            ..Default::default()
        })
        .unwrap();
        let spawns = calling(&rt, SPAWN, SPAWN_ONE, 2_000);
        let mut instance = rt.instantiate(&spawns).unwrap();
        let err = instance.call("run", &[]).unwrap_err().to_string();
        assert!(err.contains("more than 1000 commands"), "{err}");
        assert_eq!(instance.take_host_calls().len(), 1_000);
        // Each message copies the whole memory (64 KiB): the fifth is too
        // many bytes.
        let writes = calling(
            &rt,
            r#"(import "oxeon" "write" (func $write (param i32 i32 i32)))"#,
            "(call $write (i32.const 0) (i32.const 0) (i32.const 65536))",
            10,
        );
        let mut instance = rt.instantiate(&writes).unwrap();
        let err = instance.call("run", &[]).unwrap_err().to_string();
        assert!(err.contains("copy more than 262144 bytes"), "{err}");
        assert_eq!(instance.take_host_calls().len(), 4);
        // The next call starts with nothing recorded.
        let few = calling(&rt, SPAWN, SPAWN_ONE, 10);
        let mut instance = rt.instantiate(&few).unwrap();
        instance.call("run", &[]).unwrap();
        instance.take_host_calls();
        instance.refuel().unwrap();
        instance.call("run", &[]).unwrap();
        assert_eq!(instance.take_host_calls().len(), 10);
    }

    /// A module that imports a host function whose capability is denied
    /// is refused when it's loaded, naming the capability.
    #[test]
    fn denied_capabilities_refuse_modules() {
        let wat = r#"(import "oxeon" "random" (func (result i64)))
                     (import "oxeon" "log" (func (param i32)))
                     (memory (export "memory") 1 1)
                     (global (export "oxeon_fuel") (mut i64) (i64.const 0))
                     (func (export "run"))"#;
        let mut capabilities = Capabilities::ALL;
        capabilities.random = false;
        *capabilities.get_mut("log").unwrap() = false;
        let rt = Runtime::new(RuntimeConfig {
            capabilities,
            ..Default::default()
        })
        .unwrap();
        let wasm = wat::parse_str(format!("(module {wat})")).unwrap();
        match rt.load(&wasm) {
            Err(RuntimeError::Denied(m)) => {
                assert!(m.contains("`random`") && m.contains("`log`"), "{m}");
            }
            Err(e) => panic!("{e}"),
            Ok(_) => panic!("loaded"),
        }
        // Allowed by default.
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        assert!(rt.load(&wasm).is_ok());
    }

    /// The browser has no fuel of its own: a module that doesn't count its
    /// fuel could run forever, so it's refused.
    #[cfg(target_arch = "wasm32")]
    #[test]
    fn unmetered_modules_are_refused_in_the_browser() {
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let wasm = wat::parse_str(r#"(module (func (export "f")))"#).unwrap();
        assert!(matches!(rt.load(&wasm), Err(RuntimeError::Compile(_))));
        let unbounded = wat::parse_str(
            r#"(module (global (export "oxeon_fuel") (mut i64) (i64.const 0)) (memory 1))"#,
        )
        .unwrap();
        assert!(matches!(rt.load(&unbounded), Err(RuntimeError::Compile(_))));
    }

    /// A mod can't import WASI, whatever it's allowed: the game's runtime
    /// never links the operating system.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn mods_never_reach_the_operating_system() {
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let wasm = wat::parse_str(
            "(module (import \"wasi_snapshot_preview1\" \"fd_write\" \
             (func (param i32 i32 i32 i32) (result i32))) \
             (global (export \"oxeon_fuel\") (mut i64) (i64.const 0)))",
        )
        .unwrap();
        match rt.load(&wasm) {
            Err(RuntimeError::Denied(m)) => {
                assert!(m.contains("mods can't"), "{m}");
            }
            Err(e) => panic!("{e}"),
            Ok(_) => panic!("loaded"),
        }
    }

    /// A program's WASI imports are checked against its grants.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn programs_need_their_grants() {
        let grants = OsGrants::default();
        assert!(check_wasi(["fd_write", "args_get"], Some(&grants)).is_ok());
        let err = check_wasi(["clock_time_get", "path_open"], Some(&grants)).unwrap_err();
        let RuntimeError::Denied(m) = err else {
            panic!("{err}")
        };
        assert!(m.contains("`clock`") && !m.contains("`fs`"), "{m}");
        // Files need no grant to load: without directories there's nothing
        // to open.
        assert!(check_wasi(["path_open", "fd_prestat_get"], Some(&grants)).is_ok());
        // A mod gets none of it.
        assert!(check_wasi(["path_open"], None).is_err());
        let clock = OsGrants {
            clock: true,
            ..OsGrants::default()
        };
        assert!(check_wasi(["clock_time_get"], Some(&clock)).is_ok());
    }

    /// The native runtime gives a program every function `oxeon_host`'s
    /// table lists, with the table's signature (WASI's sockets aside, which
    /// nothing gives): a module importing each of them links, given every
    /// grant.
    #[cfg(all(feature = "wasi", not(target_arch = "wasm32")))]
    #[test]
    fn programs_get_every_host_function_in_the_table() {
        let rt = Runtime::new(RuntimeConfig::default()).unwrap();
        let grants = OsGrants {
            stdin: true,
            clock: true,
            connect: vec!["localhost:1".into()],
            listen: vec!["localhost:2".into()],
            threads: 1,
            terminal: true,
            process: vec![ProcessGrant {
                name: "true".into(),
                path: None,
            }],
            ..OsGrants::default()
        };
        let val = |v: &oxeon_host::Val| match v {
            oxeon_host::Val::I32 => "i32",
            oxeon_host::Val::I64 => "i64",
        };
        let mut imports = String::new();
        let mut count = 0;
        for i in oxeon_host::IMPORTS {
            // (The editor's calls are its plugins', never a program's.)
            if matches!(i.need, oxeon_host::Need::Unavailable(_))
                || i.module == oxeon_host::Module::Editor
            {
                continue;
            }
            let params: Vec<&str> = i.params.iter().map(val).collect();
            let results: Vec<&str> = i.results.iter().map(val).collect();
            imports.push_str(&format!(
                "(import \"{}\" \"{}\" (func (param {}) (result {})))\n",
                i.module.name(),
                i.name,
                params.join(" "),
                results.join(" ")
            ));
            count += 1;
        }
        let wat = format!(
            "(module {imports} (import \"env\" \"memory\" (memory 1 100 shared)) \
             (global $fuel (export \"oxeon_fuel\") (mut i64) (i64.const 0)) \
             (func (export \"oxeon_init\")))"
        );
        let module = rt.load_program(wat.as_bytes(), &grants).unwrap();
        if let Err(e) = rt.instantiate_program(&module, &grants) {
            panic!("{e}");
        }
        assert!(count > 90, "{count}");
    }

    /// A program whose threads share its memory gets no more than the
    /// memory limit, even when the module says its memory starts larger.
    #[cfg(all(feature = "wasi", not(target_arch = "wasm32")))]
    #[test]
    fn shared_memory_starts_within_the_limit() {
        let rt = Runtime::new(RuntimeConfig {
            max_memory_bytes: 4 * 65536,
            ..RuntimeConfig::default()
        })
        .unwrap();
        let grants = OsGrants::default();
        let shared = |pages: u32| {
            let wat = format!(
                "(module (import \"env\" \"memory\" (memory {pages} 1000 shared)) \
                 (global $fuel (export \"oxeon_fuel\") (mut i64) (i64.const 0)) \
                 (func (export \"oxeon_init\")))"
            );
            let module = rt.load_program(wat.as_bytes(), &grants).unwrap();
            rt.instantiate_program(&module, &grants)
        };
        assert!(shared(2).is_ok());
        let Err(err) = shared(100) else {
            panic!("a memory of 100 pages was made");
        };
        assert!(err.to_string().contains("more than the limit"), "{err}");
    }

    /// The editor's calls (`oxeon_editor`): answered while `with_editor`
    /// runs, `unavailable` outside it; a request or response past its limit
    /// is a `too_large` error, not a trap; `response` copies the response
    /// once, at the length `call` gave.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn editor_calls_are_answered_within_their_limits() {
        let wat = r#"(import "oxeon_editor" "call" (func $call (param i32 i32) (result i32)))
               (import "oxeon_editor" "response" (func $response (param i32 i32) (result i32)))
               (memory (export "memory") 2 2)
               (data (i32.const 16) "{\"call\":\"log.list\"}")
               (func (export "ask") (param $len i32) (result i32)
                 (call $call (i32.const 16) (local.get $len)))
               (func (export "take") (param $len i32) (result i32)
                 (call $response (i32.const 1024) (local.get $len)))"#;
        let rt = Runtime::new(RuntimeConfig {
            editor_calls: true,
            ..Default::default()
        })
        .unwrap();
        let mut instance = rt.instantiate(&module(&rt, wat)).unwrap();
        let read = |instance: &mut ModInstance, n: i32| {
            let got = instance.call("take", &[Value::I32(n)]).unwrap();
            assert_eq!(got, [Value::I32(n)]);
            String::from_utf8(instance.read_memory(1024, n as usize).unwrap()).unwrap()
        };
        // Outside `with_editor`.
        let [Value::I32(n)] = instance.call("ask", &[Value::I32(19)]).unwrap()[..] else {
            panic!()
        };
        assert!(read(&mut instance, n).contains("\"unavailable\""));
        // Answered, with the request as sent, and given back after.
        let ((n, text), seen) = instance.with_editor(Seen::answering(br#"{"ok":[]}"#), |i| {
            let [Value::I32(n)] = i.call("ask", &[Value::I32(19)]).unwrap()[..] else {
                panic!()
            };
            (n, read(i, n))
        });
        assert_eq!((n, text.as_str()), (9, r#"{"ok":[]}"#));
        assert_eq!(seen.requests, [br#"{"call":"log.list"}"#.to_vec()]);
        // Taken once: a second `response` traps, as one of another length.
        instance.with_editor(Seen::answering(br#"{"ok":[]}"#), |i| {
            i.call("ask", &[Value::I32(19)]).unwrap();
            read(i, 9);
            assert!(i.call("take", &[Value::I32(9)]).is_err());
            i.call("ask", &[Value::I32(19)]).unwrap();
            assert!(i.call("take", &[Value::I32(3)]).is_err());
        });
        // A response not read is dropped when `with_editor` ends.
        instance.with_editor(Seen::answering(br#"{"ok":1}"#), |i| {
            i.call("ask", &[Value::I32(19)]).unwrap()
        });
        assert!(instance.call("take", &[Value::I32(8)]).is_err());
        // Too large either way: an error, and the editor isn't asked.
        let big = oxeon_host::MAX_EDITOR_REQUEST as i32 + 1;
        let (text, seen) = instance.with_editor(Seen::answering(b""), |i| {
            let [Value::I32(n)] = i.call("ask", &[Value::I32(big)]).unwrap()[..] else {
                panic!()
            };
            read(i, n)
        });
        assert!(seen.requests.is_empty());
        assert!(text.contains("\"too_large\""), "{text}");
        let huge = vec![b' '; oxeon_host::MAX_EDITOR_RESPONSE + 1];
        let (text, _) = instance.with_editor(Seen::answering(&huge), |i| {
            let [Value::I32(n)] = i.call("ask", &[Value::I32(19)]).unwrap()[..] else {
                panic!()
            };
            read(i, n)
        });
        assert!(text.contains("\"too_large\""), "{text}");
    }

    /// An editor for the tests: it answers every call with `answer` and
    /// keeps the requests.
    #[cfg(not(target_arch = "wasm32"))]
    struct Seen {
        answer: Vec<u8>,
        requests: Vec<Vec<u8>>,
    }

    #[cfg(not(target_arch = "wasm32"))]
    impl Seen {
        fn answering(answer: &[u8]) -> Seen {
            Seen {
                answer: answer.to_vec(),
                requests: Vec::new(),
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    impl EditorCall for Seen {
        fn call(&mut self, request: &[u8]) -> Vec<u8> {
            self.requests.push(request.to_vec());
            self.answer.clone()
        }
    }

    /// What answers the editor's calls comes back whatever the call does:
    /// after a trap that follows a call, and from a `with_editor` inside
    /// another (which answers until it ends, then the outer one again).
    /// Outside, a call finds none.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn editor_calls_survive_a_trap_and_nest() {
        let wat = r#"(import "oxeon_editor" "call" (func $call (param i32 i32) (result i32)))
               (memory (export "memory") 1 1)
               (data (i32.const 16) "{}")
               (func (export "ask") (result i32)
                 (call $call (i32.const 16) (i32.const 2)))
               (func (export "ask_then_trap")
                 (drop (call $call (i32.const 16) (i32.const 2)))
                 unreachable)"#;
        let rt = Runtime::new(RuntimeConfig {
            editor_calls: true,
            ..Default::default()
        })
        .unwrap();
        let mut instance = rt.instantiate(&module(&rt, wat)).unwrap();
        // A trap mid-call: the call was answered, and the editor is back.
        let (result, seen) = instance.with_editor(Seen::answering(b"{\"ok\":1}"), |i| {
            i.call("ask_then_trap", &[])
        });
        assert!(result.is_err());
        assert_eq!(seen.requests, [b"{}".to_vec()]);
        // Nested: the inner editor answers inside, the outer before and
        // after it.
        let (inner, outer) = instance.with_editor(Seen::answering(b"{\"ok\":1}"), |i| {
            i.call("ask", &[]).unwrap();
            let ((), inner) = i.with_editor(Seen::answering(b"{\"ok\":22}"), |i| {
                i.call("ask", &[]).unwrap();
            });
            i.call("ask", &[]).unwrap();
            inner
        });
        assert_eq!(outer.requests.len(), 2);
        assert_eq!(inner.requests.len(), 1);
        // Outside every `with_editor` again: `unavailable` (the error's
        // length, not an answer's).
        let [Value::I32(n)] = instance.call("ask", &[]).unwrap()[..] else {
            panic!()
        };
        assert!(n > 20, "{n}");
    }

    /// An editor plugin's sleep in a call run to its end on the frame (an
    /// observer's, a nested one: it can't suspend) ends with what's left
    /// of the call's time limit, not its bound of 10 s, and the call fails
    /// as one running too long does.
    #[cfg(all(feature = "wasi", not(target_arch = "wasm32")))]
    #[test]
    fn a_plugins_sleep_on_the_frame_ends_with_its_call() {
        let limit = std::time::Duration::from_millis(250);
        let rt = Runtime::new(RuntimeConfig {
            call_time_limit: Some(limit),
            ..Default::default()
        })
        .unwrap();
        // One subscription at 0: the monotonic clock (1), 10 s from now.
        let wat = r#"(module
            (import "wasi_snapshot_preview1" "poll_oneoff"
              (func $poll (param i32 i32 i32 i32) (result i32)))
            (memory (export "memory") 1 1)
            (global (export "oxeon_fuel") (mut i64) (i64.const 1000000))
            (func (export "sleep")
              (i32.store (i32.const 16) (i32.const 1))
              (i64.store (i32.const 24) (i64.const 10000000000))
              (drop (call $poll (i32.const 0) (i32.const 64) (i32.const 1) (i32.const 128)))))"#;
        let grants = OsGrants {
            clock: true,
            plugin: Some(PluginBounds {
                wait: std::time::Duration::from_secs(10),
                call_wait: std::time::Duration::from_secs(30),
                dir: std::env::temp_dir(),
                reserved_ports: Vec::new(),
                ports: None,
            }),
            ..Default::default()
        };
        let module = rt
            .load_program(&wat::parse_str(wat).unwrap(), &grants)
            .unwrap();
        let mut instance = rt.instantiate_program(&module, &grants).unwrap();
        assert!(instance.is_async());
        let start = std::time::Instant::now();
        let result = instance.call("sleep", &[]);
        let took = start.elapsed();
        assert!(took < std::time::Duration::from_secs(3), "{took:?}");
        assert!(
            matches!(result, Err(RuntimeError::TimedOut(l)) if l == limit),
            "{result:?}"
        );
    }

    /// A plugin's module opening `pipe` (at 0) or `file` (at 4) in its
    /// first folder, for reading: `open` gives WASI's errno (0: opened, and
    /// closed again).
    #[cfg(all(feature = "wasi", unix))]
    const OPENER: &str = r#"(module
        (import "wasi_snapshot_preview1" "path_open"
          (func $open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
        (import "wasi_snapshot_preview1" "fd_close" (func $close (param i32) (result i32)))
        (memory (export "memory") 1 1)
        (global (export "oxeon_fuel") (mut i64) (i64.const 1000000))
        (data (i32.const 0) "pipefile")
        (func (export "open") (param $at i32) (result i32)
          (local $e i32)
          (local.set $e (call $open (i32.const 3) (i32.const 0) (local.get $at) (i32.const 4)
            (i32.const 0) (i64.const 2) (i64.const 0) (i32.const 0) (i32.const 64)))
          (if (i32.eqz (local.get $e))
            (then (drop (call $close (i32.load (i32.const 64))))))
          (local.get $e)))"#;

    /// A plugin's instance of [`OPENER`] (call time limit 250 ms, its waits
    /// bound by `wait`), granted a folder holding `file` and `pipe`, a FIFO
    /// no one writes to.
    #[cfg(all(feature = "wasi", unix))]
    fn opener(name: &str, wait: std::time::Duration) -> (ModInstance, std::path::PathBuf) {
        opener_of(name, wait, OPENER)
    }

    /// [`opener`] of the module `wat`.
    #[cfg(all(feature = "wasi", unix))]
    fn opener_of(
        name: &str,
        wait: std::time::Duration,
        wat: &str,
    ) -> (ModInstance, std::path::PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("oxeon-runtime-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("file"), "hello").unwrap();
        let pipe = std::ffi::CString::new(dir.join("pipe").to_str().unwrap()).unwrap();
        // SAFETY: a valid C string.
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        let rt = Runtime::new(RuntimeConfig {
            call_time_limit: Some(std::time::Duration::from_millis(250)),
            ..Default::default()
        })
        .unwrap();
        let grants = OsGrants {
            dirs: vec![DirGrant {
                host: dir.clone(),
                guest: "data".to_owned(),
                write: false,
            }],
            plugin: Some(PluginBounds {
                wait,
                call_wait: std::time::Duration::from_secs(30),
                dir: dir.clone(),
                reserved_ports: Vec::new(),
                ports: None,
            }),
            ..Default::default()
        };
        let module = rt
            .load_program(&wat::parse_str(wat).unwrap(), &grants)
            .unwrap();
        let instance = rt.instantiate_program(&module, &grants).unwrap();
        assert!(instance.is_async());
        (instance, dir)
    }

    /// The call polled once a frame (10 ms apart), as the mods' plugin
    /// does: its result, the instance, and how long each poll took.
    #[cfg(all(feature = "wasi", unix))]
    fn polled(
        instance: ModInstance,
        at: i32,
        mut between: impl FnMut(usize),
    ) -> (
        ModInstance,
        Result<Vec<Value>, RuntimeError>,
        Vec<std::time::Duration>,
    ) {
        let mut call = std::pin::pin!(instance.into_call("open".to_owned(), vec![Value::I32(at)]));
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        let mut polls = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let start = std::time::Instant::now();
            let poll = call.as_mut().poll(&mut cx);
            polls.push(start.elapsed());
            if let std::task::Poll::Ready((instance, result)) = poll {
                return (instance, result, polls);
            }
            assert!(std::time::Instant::now() < deadline, "never ended");
            between(polls.len());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Opens the FIFO for writing, which frees every open of it waiting for
    /// a writer.
    #[cfg(all(feature = "wasi", unix))]
    fn write_to(dir: &std::path::Path) {
        let mut pipe = std::fs::OpenOptions::new()
            .write(true)
            .open(dir.join("pipe"))
            .unwrap();
        // (Its readers may have gone already.)
        let _ = std::io::Write::write_all(&mut pipe, b"hi");
    }

    /// An editor plugin's file operation that ends at once (a file's open)
    /// costs no frame: the call polled once ends in that poll. (A poll or
    /// two more are allowed: on a loaded machine the operation's thread
    /// may start past the 2 ms quick path.)
    #[cfg(all(feature = "wasi", unix))]
    #[test]
    fn a_plugins_quick_file_op_ends_in_its_frame() {
        let (instance, _dir) = opener("quick", std::time::Duration::from_secs(5));
        let (_, result, polls) = polled(instance, 4, |_| ());
        assert!(polls.len() <= 3, "{polls:?}");
        assert!(
            matches!(result.as_deref(), Ok([Value::I32(0)])),
            "{result:?}"
        );
    }

    /// An editor plugin's open of a FIFO with no writer (which blocks, as
    /// in rustc's build) suspends its call, each poll quick; once written
    /// to, frames later, it opens, the wait not counted against the call's
    /// 250 ms limit.
    #[cfg(all(feature = "wasi", unix))]
    #[test]
    fn a_plugins_blocked_open_suspends_and_ends_when_written_to() {
        let (instance, dir) = opener("written", std::time::Duration::from_secs(5));
        let mut writer = None;
        let (_, result, polls) = polled(instance, 0, |n| {
            if n == 40 {
                let dir = dir.clone();
                writer = Some(std::thread::spawn(move || write_to(&dir)));
            }
        });
        writer.unwrap().join().unwrap();
        assert!(
            matches!(result.as_deref(), Ok([Value::I32(0)])),
            "{result:?}"
        );
        assert!(polls.len() > 40, "{polls:?}");
        // (The first poll starts the plugin's file runtime and its call,
        // over 100 ms on a cold CI machine: only the polls while the open
        // waits are measured.)
        let slowest = polls[1..].iter().max().unwrap();
        assert!(
            *slowest < std::time::Duration::from_millis(100),
            "{polls:?}"
        );
    }

    /// Past its bound, a plugin's blocked open fails its call with
    /// `TimedOut`, and its thread stays until the machine answers; with 4
    /// stuck, its next file operation is refused at once (it never
    /// starts), and once they return, operations run again. rustc's build
    /// waits for a writer; the bound has no rustc counterpart.
    #[cfg(all(feature = "wasi", unix))]
    #[test]
    fn a_plugins_blocked_opens_time_out_and_at_most_four_stay_stuck() {
        let wait = std::time::Duration::from_millis(150);
        let (mut instance, dir) = opener("stuck", wait);
        for n in 0..crate::machine::STUCK_FILE_OPS {
            let start = std::time::Instant::now();
            let (back, result, polls) = polled(instance, 0, |_| ());
            instance = back;
            assert!(
                matches!(result, Err(RuntimeError::TimedOut(_))),
                "{n}: {result:?}"
            );
            assert!(start.elapsed() >= wait, "{n}");
            assert!(polls.len() > 2, "{n}: {polls:?}");
        }
        // The fifth is refused at once: its open never starts.
        let (back, result, polls) = polled(instance, 0, |_| ());
        instance = back;
        assert_eq!(polls.len(), 1, "{polls:?}");
        assert!(
            matches!(&result, Err(RuntimeError::Trap(m)) if m.contains("stuck")),
            "{result:?}"
        );
        // A writer frees the four; then a file opens again.
        write_to(&dir);
        let start = std::time::Instant::now();
        loop {
            let (back, result, _) = polled(instance, 4, |_| ());
            instance = back;
            if matches!(result.as_deref(), Ok([Value::I32(0)])) {
                break;
            }
            assert!(
                start.elapsed() < std::time::Duration::from_secs(5),
                "{result:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// A plugin whose call traps (`unreachable`, as Rust panics) and whose
    /// unwind (the drops it runs) blocks on a FIFO's open: the unwind's
    /// wait is bound as the call's own is, and the call fails with its
    /// trap once the bound passes.
    #[cfg(all(feature = "wasi", unix))]
    #[test]
    fn a_plugins_blocked_open_while_unwinding_is_bound() {
        let wat = OPENER.replace(
            r#"(func (export "open")"#,
            r#"(func (export "open") (param i32) (result i32) unreachable)
        (func (export "oxeon_unwind_run") (drop (call $open_at (i32.const 0))))
        (func $open_at"#,
        );
        let wait = std::time::Duration::from_millis(150);
        let (instance, dir) = opener_of("unwind", wait, &wat);
        let start = std::time::Instant::now();
        let (_, result, _) = polled(instance, 0, |_| ());
        let took = start.elapsed();
        write_to(&dir);
        assert!(took >= wait, "{took:?}");
        assert!(took < std::time::Duration::from_secs(5), "{took:?}");
        assert!(
            matches!(&result, Err(RuntimeError::Trap(m)) if m.contains("panicked")),
            "{result:?}"
        );
    }

    /// Where no runtime for a plugin's file operations can start, its call
    /// is refused (as with too many stuck), not run on Wasmtime's own
    /// runtime uncounted; once one can, files open again.
    #[cfg(all(feature = "wasi", unix))]
    #[test]
    fn a_plugins_call_is_refused_without_a_file_runtime() {
        let (instance, _dir) = opener("no-pool", std::time::Duration::from_secs(5));
        crate::machine::NO_POOL.set(true);
        let (instance, result, _) = polled(instance, 4, |_| ());
        crate::machine::NO_POOL.set(false);
        assert!(
            matches!(&result, Err(RuntimeError::Trap(m)) if m.contains("no thread")),
            "{result:?}"
        );
        let (_, result, _) = polled(instance, 4, |_| ());
        assert!(
            matches!(result.as_deref(), Ok([Value::I32(0)])),
            "{result:?}"
        );
    }

    /// A plugin's blocked open in a call run to its end on the frame (an
    /// observer's) ends with what's left of the call's 250 ms, not its
    /// bound, and the call fails as one running too long does.
    #[cfg(all(feature = "wasi", unix))]
    #[test]
    fn a_plugins_blocked_open_on_the_frame_ends_with_its_call() {
        let (mut instance, dir) = opener("frame", std::time::Duration::from_secs(10));
        let start = std::time::Instant::now();
        let result = instance.call("open", &[Value::I32(0)]);
        let took = start.elapsed();
        assert!(took < std::time::Duration::from_secs(2), "{took:?}");
        assert!(
            matches!(result, Err(RuntimeError::TimedOut(_))),
            "{result:?}"
        );
        write_to(&dir);
    }

    /// A module importing the editor's calls is refused where they aren't
    /// given: by default (a game, `oxeon run`), and for a program even
    /// where they are.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn editor_calls_are_refused_where_not_given() {
        let wat = r#"(module (import "oxeon_editor" "call" (func (param i32 i32) (result i32)))
               (memory (export "memory") 1 1)
               (global (export "oxeon_fuel") (mut i64) (i64.const 0)))"#;
        let wasm = wat::parse_str(wat).unwrap();
        let refused = |r: Result<LoadedModule, RuntimeError>| match r {
            Err(RuntimeError::Denied(m)) => assert!(m.contains("oxeon_editor"), "{m}"),
            Err(e) => panic!("{e}"),
            Ok(_) => panic!("loaded"),
        };
        refused(Runtime::new(RuntimeConfig::default()).unwrap().load(&wasm));
        let editor = Runtime::new(RuntimeConfig {
            editor_calls: true,
            ..Default::default()
        })
        .unwrap();
        assert!(editor.load(&wasm).is_ok());
        // A plugin with the machine's grants has them too; a program
        // elsewhere doesn't.
        #[cfg(feature = "wasi")]
        {
            assert!(editor.load_program(&wasm, &OsGrants::default()).is_ok());
            refused(
                Runtime::new(RuntimeConfig::default())
                    .unwrap()
                    .load_program(&wasm, &OsGrants::default()),
            );
        }
        // A function the module hasn't.
        let other = wat.replace("\"call\"", "\"spawn\"");
        refused(editor.load(&wat::parse_str(other).unwrap()));
    }
}
