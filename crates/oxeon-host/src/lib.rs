//! The host interface of Oxeon's modules, as one table: every function a
//! module may import from the host, the module it's imported from, its
//! WebAssembly signature, and what allows it (a mod's capability, a
//! program's grant, or nothing). Code generation, the native and browser
//! runtimes, and the compiler's sandbox read it, rather than each keeping a
//! list of its own (docs/ARCHITECTURE.md, "Targets and the host
//! interface").
//!
//! It has no dependencies: `oxeon-standalone`, which runs programs without
//! the compiler, reads it too.

pub mod child;
mod sandbox;
pub use sandbox::{Refused, Sandbox, SandboxDir};

/// A WebAssembly value type a host function takes or gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Val {
    I32,
    I64,
}

/// A module functions are imported from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Module {
    /// Oxeon's own host functions, for mods and programs: logging,
    /// panics, formatting, a mod's commands and messages.
    Oxeon,
    /// WASI Preview 1, for programs.
    Wasi,
    /// Connections and TLS (`std::net`, `native_tls`): Oxeon's own, as
    /// WASI Preview 1 can't open a connection.
    Net,
    /// Threads (`std::thread`).
    Thread,
    /// Other programs (`std::process::Command`), as WASI has no processes.
    Process,
    /// The terminal's raw mode and size (`crossterm::terminal`), and
    /// standard input.
    Term,
    /// The editor's calls, for its plugins (docs/EDITOR.md, "Running in
    /// the editor"): only the editor's app gives it, and every other host
    /// refuses a module importing it when it loads. Not the operating
    /// system's: a plugin reaches only the editor, with its grants.
    Editor,
}

impl Module {
    /// The modules that reach the operating system: programs only, never
    /// mods.
    pub const OS: [Module; 5] = [
        Module::Wasi,
        Module::Net,
        Module::Thread,
        Module::Process,
        Module::Term,
    ];

    /// Its name in a module's imports.
    pub const fn name(self) -> &'static str {
        match self {
            Module::Oxeon => "oxeon",
            Module::Wasi => "wasi_snapshot_preview1",
            Module::Net => "oxeon_net",
            Module::Thread => "oxeon_thread",
            Module::Process => "oxeon_process",
            Module::Term => "oxeon_term",
            Module::Editor => "oxeon_editor",
        }
    }

    /// The module named `name` in a module's imports.
    pub fn named(name: &str) -> Option<Module> {
        [Module::Oxeon, Module::Editor]
            .into_iter()
            .chain(Module::OS)
            .find(|m| m.name() == name)
    }

    /// Whether it reaches the operating system (see [`Module::OS`]).
    pub fn is_os(self) -> bool {
        Module::OS.contains(&self)
    }
}

/// What a mod may ask the game for, beyond computing (the runtime's
/// `Capabilities`): each allows a group of host functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Capability {
    Log,
    Random,
    Commands,
    Messages,
    Resources,
    Assets,
}

impl Capability {
    /// Its name, as `oxeon run --allow` takes it.
    pub const fn name(self) -> &'static str {
        match self {
            Capability::Log => "log",
            Capability::Random => "random",
            Capability::Commands => "commands",
            Capability::Messages => "messages",
            Capability::Resources => "resources",
            Capability::Assets => "assets",
        }
    }
}

/// What a program's sandbox grants, for the functions that need more than
/// every program has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Grant {
    /// The clocks and sleeping.
    Clock,
    /// Somewhere to connect to, or to listen on.
    Net,
    /// Somewhere to listen on.
    Listen,
    /// The terminal's raw mode and size.
    Terminal,
    /// Programs to run.
    Process,
    /// Threads to start.
    Threads,
}

impl Grant {
    /// The grant's name, as a denial says it.
    pub const fn name(self) -> &'static str {
        match self {
            Grant::Clock => "clock",
            Grant::Net | Grant::Listen => "net",
            Grant::Terminal => "terminal",
            Grant::Process => "process",
            Grant::Threads => "threads",
        }
    }
}

/// What allows a host function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Need {
    /// Nothing: whatever may import from its module has it (output,
    /// arguments, files in the directories given, a thread's own id).
    Nothing,
    /// A mod's capability.
    Capability(Capability),
    /// A program's grant.
    Grant(Grant),
    /// Nothing gives it (WASI's own sockets: `std::net` is Oxeon's).
    Unavailable(Grant),
}

/// A function a module may import from the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Import {
    pub module: Module,
    pub name: &'static str,
    pub params: &'static [Val],
    pub results: &'static [Val],
    pub need: Need,
    /// What in Oxeon uses it, for a refusal (`` `std::time` and sleeping ``);
    /// empty when it needs nothing.
    pub uses: &'static str,
    /// Whether the browser's runtime gives it to programs (its WASI shim:
    /// in-memory directories, the console, the clocks). Every `oxeon`
    /// function is the runtime's own.
    pub web: bool,
}

impl Import {
    /// Its key in the compiler's list of a program's imports: the WASI
    /// function's name (`fd_write`), or `module/function` for Oxeon's own
    /// OS modules (`oxeon_net/tcp_connect`).
    pub fn key(&self) -> String {
        match self.module {
            Module::Wasi | Module::Oxeon => self.name.to_owned(),
            // (`oxeon_editor/call`: as an OS module's, though it isn't one.)
            m => format!("{}/{}", m.name(), self.name),
        }
    }
}

use Val::{I32, I64};

const fn f(
    module: Module,
    name: &'static str,
    params: &'static [Val],
    results: &'static [Val],
    need: Need,
    uses: &'static str,
    web: bool,
) -> Import {
    Import {
        module,
        name,
        params,
        results,
        need,
        uses,
        web,
    }
}

const NOTHING: Need = Need::Nothing;
const CLOCK: Need = Need::Grant(Grant::Clock);
const NET: Need = Need::Grant(Grant::Net);
const LISTEN: Need = Need::Grant(Grant::Listen);
const TERMINAL: Need = Need::Grant(Grant::Terminal);
const PROCESS: Need = Need::Grant(Grant::Process);
const THREADS: Need = Need::Grant(Grant::Threads);
const SOCKETS: Need = Need::Unavailable(Grant::Net);

const TIME: &str = "`std::time` and sleeping";
const STD_NET: &str = "`std::net`";
const LISTENER: &str = "`std::net::TcpListener` (a `listen` grant)";
const COMMAND: &str = "`std::process::Command` (a `process` grant)";
const CROSSTERM: &str = "`crossterm::terminal` (raw mode and the terminal's size)";
const WASI_SOCKETS: &str = "WASI's sockets (not available)";
const LOG: &str = "`info!`, `println!` and the other logging macros";
const COMMANDS: &str = "`Commands`";
const RESOURCES: &str = "`app.init_resource` and `app.insert_resource`";
const ASSETS: &str = "`AssetServer::load`";

use Module::{Editor as E, Net as N, Oxeon as O, Process as P, Term as T, Thread as Th, Wasi as W};

/// Every function a module may import from the host.
pub const IMPORTS: &[Import] = &[
    // Oxeon's own, for mods and programs.
    f(
        O,
        "spawn",
        &[],
        &[I64],
        Need::Capability(Capability::Commands),
        COMMANDS,
        true,
    ),
    // entity, component index (with [`JOINS_BUNDLE`] set when it goes in
    // with the insert before it), address, size
    f(
        O,
        "insert",
        &[I64, I32, I32, I32],
        &[],
        Need::Capability(Capability::Commands),
        COMMANDS,
        true,
    ),
    f(
        O,
        "despawn",
        &[I64],
        &[],
        Need::Capability(Capability::Commands),
        COMMANDS,
        true,
    ),
    // entity, the observer's index in the module's list of observed
    // functions, the address and size of what it captures (a closure's;
    // none for a function)
    f(
        O,
        "observe",
        &[I64, I32, I32, I32],
        &[],
        Need::Capability(Capability::Commands),
        COMMANDS,
        true,
    ),
    // type index, address, size
    f(
        O,
        "write",
        &[I32, I32, I32],
        &[],
        Need::Capability(Capability::Messages),
        "`MessageWriter`",
        true,
    ),
    // event type index, address, size
    f(
        O,
        "trigger",
        &[I32, I32, I32],
        &[],
        Need::Capability(Capability::Commands),
        COMMANDS,
        true,
    ),
    f(
        O,
        "insert_resource",
        &[I32, I32, I32],
        &[],
        Need::Capability(Capability::Resources),
        RESOURCES,
        true,
    ),
    // type index
    f(
        O,
        "init_resource",
        &[I32],
        &[],
        Need::Capability(Capability::Resources),
        RESOURCES,
        true,
    ),
    // asset type index, the path's address and length; the handle's id
    // ([`asset_id`])
    f(
        O,
        "load_asset",
        &[I32, I32, I32],
        &[I64],
        Need::Capability(Capability::Assets),
        ASSETS,
        true,
    ),
    // A method the game exposes on a resource (the host table): the
    // method's index in the module's list, the address of a struct of its
    // arguments, and where a result too large for an `i64` goes; the
    // result (a number, `bool` or `char`'s bits).
    f(
        O,
        "call_method",
        &[I32, I32, I32],
        &[I64],
        NOTHING,
        "",
        true,
    ),
    // 64 random bits
    f(
        O,
        "random",
        &[],
        &[I64],
        Need::Capability(Capability::Random),
        "`rand::random` and friends",
        true,
    ),
    // kind, value bits
    f(O, "log_arg", &[I32, I64], &[], NOTHING, "", true),
    // site index
    f(
        O,
        "log",
        &[I32],
        &[],
        Need::Capability(Capability::Log),
        LOG,
        true,
    ),
    f(O, "panic", &[I32], &[], NOTHING, "", true),
    // the allocation's size
    f(O, "out_of_memory", &[I32], &[], NOTHING, "", true),
    // the exit code
    f(O, "exit", &[I32], &[], NOTHING, "", true),
    f(O, "abort", &[], &[], NOTHING, "", true),
    // table slot, environment; whether it returned (not panicked)
    f(O, "catch", &[I32, I32], &[I32], NOTHING, "", true),
    // site index; the text's address and length
    f(O, "format", &[I32], &[I64], NOTHING, "", true),
    // the caught panic's message: its address, length and kind
    f(O, "panic_message", &[], &[I64], NOTHING, "", true),
    f(O, "log_save", &[], &[], NOTHING, "", true),
    f(O, "log_restore", &[], &[], NOTHING, "", true),
    // A threads module's: more fuel from the program's budget (it traps
    // when there's none), and a stack overflow.
    f(O, "refuel", &[], &[], NOTHING, "", true),
    f(O, "stack_overflow", &[], &[], NOTHING, "", true),
    // address, expected value, timeout in nanoseconds; 0 woken, 1 not
    // equal, 2 timed out
    f(O, "wait", &[I32, I32, I64], &[I32], NOTHING, "", true),
    // address, how many to wake; how many woke
    f(O, "notify", &[I32, I32], &[I32], NOTHING, "", true),
    // WASI Preview 1, as its specification gives the functions. What every
    // program has: output, standard input, arguments, the variables it was
    // given.
    f(
        W,
        "fd_write",
        &[I32, I32, I32, I32],
        &[I32],
        NOTHING,
        "",
        true,
    ),
    f(
        W,
        "fd_read",
        &[I32, I32, I32, I32],
        &[I32],
        NOTHING,
        "",
        true,
    ),
    f(W, "fd_close", &[I32], &[I32], NOTHING, "", true),
    f(W, "fd_fdstat_get", &[I32, I32], &[I32], NOTHING, "", true),
    f(
        W,
        "fd_seek",
        &[I32, I64, I32, I32],
        &[I32],
        NOTHING,
        "",
        false,
    ),
    f(W, "fd_tell", &[I32, I32], &[I32], NOTHING, "", false),
    f(W, "fd_sync", &[I32], &[I32], NOTHING, "", false),
    f(W, "proc_exit", &[I32], &[], NOTHING, "", false),
    f(W, "args_get", &[I32, I32], &[I32], NOTHING, "", true),
    f(W, "args_sizes_get", &[I32, I32], &[I32], NOTHING, "", true),
    f(W, "environ_get", &[I32, I32], &[I32], NOTHING, "", true),
    f(
        W,
        "environ_sizes_get",
        &[I32, I32],
        &[I32],
        NOTHING,
        "",
        true,
    ),
    f(W, "sched_yield", &[], &[I32], NOTHING, "", true),
    f(
        W,
        "clock_time_get",
        &[I32, I64, I32],
        &[I32],
        CLOCK,
        TIME,
        true,
    ),
    f(W, "clock_res_get", &[I32, I32], &[I32], CLOCK, TIME, false),
    f(
        W,
        "poll_oneoff",
        &[I32, I32, I32, I32],
        &[I32],
        CLOCK,
        TIME,
        true,
    ),
    // `std::fs`: files are reached only through the directories mapped in,
    // so without any there's nothing to open, and the program gets
    // `PermissionDenied` when it tries, as a Rust program would where it
    // may not look. Refusing them up front would refuse every program that
    // could read a file, whether it does or not.
    f(W, "fd_prestat_get", &[I32, I32], &[I32], NOTHING, "", true),
    f(
        W,
        "fd_prestat_dir_name",
        &[I32, I32, I32],
        &[I32],
        NOTHING,
        "",
        true,
    ),
    f(
        W,
        "fd_filestat_get",
        &[I32, I32],
        &[I32],
        NOTHING,
        "",
        false,
    ),
    f(
        W,
        "fd_filestat_set_size",
        &[I32, I64],
        &[I32],
        NOTHING,
        "",
        false,
    ),
    f(
        W,
        "fd_filestat_set_times",
        &[I32, I64, I64, I32],
        &[I32],
        NOTHING,
        "",
        false,
    ),
    f(
        W,
        "fd_readdir",
        &[I32, I32, I32, I64, I32],
        &[I32],
        NOTHING,
        "",
        true,
    ),
    f(W, "fd_renumber", &[I32, I32], &[I32], NOTHING, "", false),
    f(
        W,
        "path_open",
        &[I32, I32, I32, I32, I32, I64, I64, I32, I32],
        &[I32],
        NOTHING,
        "",
        true,
    ),
    f(
        W,
        "path_create_directory",
        &[I32, I32, I32],
        &[I32],
        NOTHING,
        "",
        true,
    ),
    f(
        W,
        "path_remove_directory",
        &[I32, I32, I32],
        &[I32],
        NOTHING,
        "",
        true,
    ),
    f(
        W,
        "path_unlink_file",
        &[I32, I32, I32],
        &[I32],
        NOTHING,
        "",
        true,
    ),
    f(
        W,
        "path_rename",
        &[I32, I32, I32, I32, I32, I32],
        &[I32],
        NOTHING,
        "",
        true,
    ),
    f(
        W,
        "path_filestat_get",
        &[I32, I32, I32, I32, I32],
        &[I32],
        NOTHING,
        "",
        true,
    ),
    f(
        W,
        "path_filestat_set_times",
        &[I32, I32, I32, I32, I64, I64, I32],
        &[I32],
        NOTHING,
        "",
        false,
    ),
    f(
        W,
        "path_link",
        &[I32, I32, I32, I32, I32, I32, I32],
        &[I32],
        NOTHING,
        "",
        false,
    ),
    f(
        W,
        "path_readlink",
        &[I32, I32, I32, I32, I32, I32],
        &[I32],
        NOTHING,
        "",
        false,
    ),
    f(
        W,
        "path_symlink",
        &[I32, I32, I32, I32, I32],
        &[I32],
        NOTHING,
        "",
        false,
    ),
    // WASI's sockets: `std::net` is Oxeon's own.
    f(
        W,
        "sock_accept",
        &[I32, I32, I32],
        &[I32],
        SOCKETS,
        WASI_SOCKETS,
        false,
    ),
    f(
        W,
        "sock_recv",
        &[I32, I32, I32, I32, I32, I32],
        &[I32],
        SOCKETS,
        WASI_SOCKETS,
        false,
    ),
    f(
        W,
        "sock_send",
        &[I32, I32, I32, I32, I32],
        &[I32],
        SOCKETS,
        WASI_SOCKETS,
        false,
    ),
    f(
        W,
        "sock_shutdown",
        &[I32, I32],
        &[I32],
        SOCKETS,
        WASI_SOCKETS,
        false,
    ),
    // A program's connections (`oxeon-runtime`'s `net.rs`).
    f(
        N,
        "tcp_connect",
        &[I32, I32, I32],
        &[I32],
        NET,
        STD_NET,
        false,
    ),
    f(
        N,
        "tcp_read",
        &[I32, I32, I32, I32],
        &[I32],
        NET,
        STD_NET,
        false,
    ),
    f(
        N,
        "tcp_write",
        &[I32, I32, I32, I32],
        &[I32],
        NET,
        STD_NET,
        false,
    ),
    f(N, "tcp_shutdown", &[I32, I32], &[I32], NET, STD_NET, false),
    f(N, "tcp_close", &[I32], &[I32], NET, STD_NET, false),
    f(
        N,
        "tcp_set_timeout",
        &[I32, I32, I64],
        &[I32],
        NET,
        STD_NET,
        false,
    ),
    f(
        N,
        "tcp_addr",
        &[I32, I32, I32, I32, I32],
        &[I32],
        NET,
        STD_NET,
        false,
    ),
    f(N, "tcp_clone", &[I32, I32], &[I32], NET, STD_NET, false),
    f(
        N,
        "tcp_listen",
        &[I32, I32, I32],
        &[I32],
        LISTEN,
        LISTENER,
        false,
    ),
    f(
        N,
        "tcp_accept",
        &[I32, I32, I32, I32, I32],
        &[I32],
        LISTEN,
        LISTENER,
        false,
    ),
    f(
        N,
        "udp_bind",
        &[I32, I32, I32],
        &[I32],
        LISTEN,
        "`std::net::UdpSocket::bind` (a `listen` grant)",
        false,
    ),
    f(
        N,
        "udp_connect",
        &[I32, I32, I32],
        &[I32],
        NET,
        STD_NET,
        false,
    ),
    f(N, "udp_get", &[I32, I32, I32], &[I32], NET, STD_NET, false),
    f(
        N,
        "udp_send",
        &[I32, I32, I32, I32, I32, I32],
        &[I32],
        NET,
        STD_NET,
        false,
    ),
    f(
        N,
        "udp_recv",
        &[I32, I32, I32, I32, I32, I32],
        &[I32],
        NET,
        STD_NET,
        false,
    ),
    f(N, "udp_set", &[I32, I32, I64], &[I32], NET, STD_NET, false),
    f(
        N,
        "udp_send_addr",
        &[I32, I32, I32, I32, I32],
        &[I32],
        NET,
        STD_NET,
        false,
    ),
    // TLS through the host (`oxeon-runtime`'s `tls.rs`).
    f(N, "tls_connect", &[I32; 10], &[I32], NET, STD_NET, false),
    // Threads (`oxeon-runtime`'s `threads.rs`): table slot, environment,
    // stack size, the thread's handle; an error number.
    f(
        Th,
        "spawn",
        &[I32, I32, I32, I32],
        &[I32],
        THREADS,
        "`std::thread::spawn` (a `threads` grant)",
        false,
    ),
    // A thread's own name and id.
    f(Th, "current", &[], &[I32], NOTHING, "", false),
    f(Th, "next_id", &[], &[I64], NOTHING, "", false),
    // Other programs (`oxeon-runtime`'s `process.rs`).
    f(P, "spawn", &[I32; 10], &[I32], PROCESS, COMMAND, false),
    f(P, "wait", &[I32, I32], &[I32], PROCESS, COMMAND, false),
    f(P, "try_wait", &[I32, I32], &[I32], PROCESS, COMMAND, false),
    f(P, "kill", &[I32], &[I32], PROCESS, COMMAND, false),
    f(P, "id", &[I32, I32], &[I32], PROCESS, COMMAND, false),
    f(
        P,
        "read",
        &[I32, I32, I32, I32],
        &[I32],
        PROCESS,
        COMMAND,
        false,
    ),
    f(
        P,
        "write",
        &[I32, I32, I32, I32],
        &[I32],
        PROCESS,
        COMMAND,
        false,
    ),
    f(P, "close", &[I32], &[I32], PROCESS, COMMAND, false),
    f(
        P,
        "wait_output",
        &[I32, I32, I32, I32],
        &[I32],
        PROCESS,
        COMMAND,
        false,
    ),
    f(P, "take", &[I32, I32], &[I32], PROCESS, COMMAND, false),
    // The program's own process id.
    f(P, "self_id", &[], &[I32], NOTHING, "", false),
    // The terminal (`oxeon-runtime`'s `term.rs`).
    f(T, "raw", &[I32], &[I32], TERMINAL, CROSSTERM, false),
    f(T, "size", &[I32], &[I32], TERMINAL, CROSSTERM, false),
    f(T, "is_raw", &[], &[I32], TERMINAL, CROSSTERM, false),
    // Standard input, empty without the `stdin` grant (as WASI's is), and
    // in the browser.
    f(T, "read", &[I32, I32, I32], &[I32], NOTHING, "", true),
    // The editor's calls, for its plugins: nothing beyond the module, as
    // a call's grants depend on the call (the editor checks them, as the
    // plugin's). The request's address and length (JSON, at most
    // [`MAX_EDITOR_REQUEST`] bytes); the response's length, which
    // `response` then copies.
    f(E, "call", &[I32, I32], &[I32], NOTHING, "", false),
    // Where the response goes and its length (the one `call` gave); how
    // many bytes it copied.
    f(E, "response", &[I32, I32], &[I32], NOTHING, "", false),
];

/// The longest request a plugin may send the editor (`oxeon_editor.call`).
pub const MAX_EDITOR_REQUEST: usize = 1 << 20;

/// The longest response the editor gives a plugin: a longer one is
/// replaced by a `too_large` error.
pub const MAX_EDITOR_RESPONSE: usize = 4 << 20;

/// The function `name` of `module`.
pub fn find(module: Module, name: &str) -> Option<&'static Import> {
    IMPORTS
        .iter()
        .find(|i| i.module == module && i.name == name)
}

/// The function a compiler's import key names (see [`Import::key`]):
/// `fd_write` for WASI's, `oxeon_net/tcp_connect` for Oxeon's own OS
/// modules.
pub fn find_os(key: &str) -> Option<&'static Import> {
    match key.split_once('/') {
        Some((module, name)) => Module::named(module)
            .filter(|m| m.is_os())
            .and_then(|m| find(m, name)),
        None => find(Module::Wasi, key),
    }
}

/// [`find_os`], and the editor's functions (`oxeon_editor/call`): every
/// function a module imports through a body-less declaration.
pub fn find_key(key: &str) -> Option<&'static Import> {
    match key.split_once('/') {
        Some(("oxeon_editor", name)) => find(Module::Editor, name),
        _ => find_os(key),
    }
}

/// A program's memory, as an extension's function reaches it: every range
/// is checked, and nothing of it is kept past the call.
pub trait Memory {
    /// The `len` bytes at `addr`, if they're all in the memory.
    fn read(&mut self, addr: u32, len: u32) -> Option<Vec<u8>>;
    /// Writes `bytes` at `addr`, if they fit: whether it did.
    fn write(&mut self, addr: u32, bytes: &[u8]) -> bool;
}

/// What an extension keeps for one program while it runs (its open
/// handles, say): made when the program starts, dropped when it ends.
pub type State = Box<dyn std::any::Any + Send>;

/// A function an extension gives programs, imported from
/// [`extension_module`] under its name.
#[derive(Clone, Copy)]
pub struct ExtFunction {
    pub name: &'static str,
    pub params: &'static [Val],
    /// None, or one value.
    pub results: &'static [Val],
    /// The function: the extension's state for this program, its memory,
    /// and the arguments (an `i32` as its bits, zero-extended). Gives the
    /// result (`0` when there's none); an `Err` stops the program with
    /// its message, for what's a bug, not an error the program handles
    /// (those are results, as `std`'s host functions' error numbers are).
    pub call: fn(&mut State, &mut dyn Memory, &[u64]) -> Result<u64, String>,
}

/// A host extension (docs/PROGRAMS.md, section 7): native code a program
/// reaches through functions of its own, when its sandbox grants it
/// (`ext:<name>`), and the Oxeon source programs use them through
/// (`ext::<name>`). It's trusted code: its functions are what keep the
/// program inside its sandbox, as the runtime's own are.
pub trait Extension: Send + Sync {
    /// Its name: lowercase letters, digits and `_` (`sqlite`).
    fn name(&self) -> &'static str;
    /// Its version, which a runner records.
    fn version(&self) -> &'static str;
    /// The module programs use it through, as `ext::<name>`: body-less
    /// functions marked `#[ext = "<name>"]` (its [`Extension::functions`],
    /// by name), and the API over them.
    fn source(&self) -> &'static str;
    fn functions(&self) -> &'static [ExtFunction];
    /// Its state for a program that starts, whose sandbox is `sandbox`:
    /// an extension that opens files takes their places from
    /// [`Sandbox::resolve`], and keeps within its limits.
    fn state(&self, sandbox: &Sandbox) -> State;
}

/// The module extension `name`'s functions are imported from:
/// `oxeon_ext_<name>`.
pub fn extension_module(name: &str) -> String {
    format!("{EXTENSION_PREFIX}{name}")
}

/// What [`extension_module`] starts with.
/// The id a mod's `Handle` holds for the asset at `path` (as
/// `AssetServer::load` was given it): the same in every runtime and every
/// session, so a mod's handle from `load("a.png")` is equal to the game's
/// handle for that path. Ids from paths have the top bit clear and are
/// never 0, which is `Handle::default()`; the host numbers handles without
/// a path with the top bit set.
pub fn asset_id(path: impl AsRef<[u8]>) -> u64 {
    // FNV-1a, 64 bits.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in path.as_ref() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (hash & !(1 << 63)).max(1)
}

pub const EXTENSION_PREFIX: &str = "oxeon_ext_";

/// Set in `oxeon.insert`'s component index when the component goes in
/// with the insert before it, at the same entity, as one bundle (the
/// rest of a tuple: `commands.spawn((a, b))`), so its lifecycle
/// observers run once for them all, as in Bevy.
pub const JOINS_BUNDLE: u32 = 1 << 31;

/// The extension a module name is an extension's module for
/// (`oxeon_ext_sqlite` is `sqlite`'s).
pub fn extension_of(module: &str) -> Option<&str> {
    module
        .strip_prefix(EXTENSION_PREFIX)
        .filter(|n| is_extension_name(n))
}

/// Whether `name` is a name an extension can have.
pub fn is_extension_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_function_once() {
        for (i, a) in IMPORTS.iter().enumerate() {
            assert!(
                !IMPORTS[..i]
                    .iter()
                    .any(|b| b.module == a.module && b.name == a.name),
                "{}.{} is listed twice",
                a.module.name(),
                a.name
            );
            // A function that needs something says what uses it.
            assert_eq!(
                a.need == Need::Nothing,
                a.uses.is_empty(),
                "{}.{}",
                a.module.name(),
                a.name
            );
            // Mods' capabilities are for `oxeon`'s functions, programs'
            // grants for the OS modules'.
            match a.need {
                Need::Capability(_) => assert_eq!(a.module, Module::Oxeon),
                Need::Grant(_) | Need::Unavailable(_) => assert!(a.module.is_os()),
                Need::Nothing => {}
            }
        }
    }

    #[test]
    fn keys_find_their_functions() {
        for i in IMPORTS.iter().filter(|i| i.module.is_os()) {
            assert_eq!(find_os(&i.key()), Some(i));
        }
        assert_eq!(find_os("oxeon_net/tcp_connect").unwrap().params.len(), 3);
        assert_eq!(find_os("fd_write").unwrap().module, Module::Wasi);
        // `oxeon`'s functions aren't the operating system's.
        assert_eq!(find_os("oxeon/log"), None);
        assert_eq!(find_os("nope"), None);
        assert_eq!(Module::named("oxeon_term"), Some(Module::Term));
        // The editor's module isn't the operating system's.
        assert_eq!(Module::named("oxeon_editor"), Some(Module::Editor));
        assert!(!Module::Editor.is_os());
        assert_eq!(find_os("oxeon_editor/call"), None);
        assert_eq!(find_key("oxeon_editor/call").unwrap().params.len(), 2);
        assert_eq!(find_key("fd_write"), find_os("fd_write"));
    }

    #[test]
    fn extension_modules() {
        assert_eq!(extension_module("sqlite"), "oxeon_ext_sqlite");
        assert_eq!(asset_id("player.png"), asset_id("player.png"));
        assert_ne!(asset_id("player.png"), asset_id("enemy.png"));
        assert_eq!(asset_id("a") >> 63, 0);
        assert_ne!(asset_id(""), 0);
        assert_eq!(extension_of("oxeon_ext_sqlite"), Some("sqlite"));
        assert_eq!(extension_of("oxeon_ext_"), None);
        assert_eq!(extension_of("oxeon_ext_Bad"), None);
        assert_eq!(extension_of("oxeon_net"), None);
        // No extension's module is one of the table's.
        assert!(Module::named("oxeon_ext_net").is_none());
    }
}
