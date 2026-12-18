# Runtime capabilities

> What a mod may do today, what the host controls, and the per-mod capability system that's planned.

## What a mod can do today

| Capability | How the mod gets it | Controlled by the game |
|---|---|---|
| Read and change the game's components and resources | `Query`, `Res`, `ResMut` | Only types exposed with `expose_to_mods` |
| Send and read the game's messages | `MessageWriter`, `MessageReader` | Only types exposed with `expose_message_to_mods` |
| Spawn, insert, despawn | `Commands` | Applied by the host after the system returns |
| Its own components, resources and messages | `#[derive(..)]` in the mod | Visible only to that mod (messages: to mods that declare them the same way) |
| Time | `Res<Time>` | The game's `Time` |
| Call the game's methods on its resources | `keys.pressed(KeyCode::ArrowLeft)` on a `Res<ButtonInput<KeyCode>>` | Only methods exposed with `expose_method_to_mods`, from a system that takes the resource; they run on a copy of it |
| Bevy's 2D built-ins | `Sprite`, `Camera2d`, `Text2d`, `TextColor`, `Transform`, `Color`, `ButtonInput<KeyCode>` and `<MouseButton>` | Only with `expose_bevy_to_mods` (or each component exposed with `expose_to_mods`) |
| Handles to the game's assets | `Handle<A>` fields, `Res<AssetServer>` and its `load` | Only asset types the exposed types hold handles to; only from the game's asset folders (no `..`, no absolute path, no other asset source), whatever the game's `AssetPlugin` allows |
| Random numbers | `rand::random` | Seeded by the host (`RuntimeConfig::random_seed`) |
| Logging | `info!` and friends | Formatted by the host, as `ModLog` messages and Bevy logs |

Everything a mod can reach is listed here. It has no file system, network or other host APIs.

## Runtime configuration

`OxeonPlugin { runtime: RuntimeConfig { .. }, .. }`. `RuntimeConfig` is in the `oxeon-runtime` crate (`cargo add oxeon-runtime@0.0.15`):

```rust
use oxeon_runtime::RuntimeConfig;

App::new().add_plugins(OxeonPlugin {
    runtime: RuntimeConfig {
        fuel_per_instance: 5_000_000,
        max_memory_bytes: 16 << 20,
        random_seed: Some(42),
        ..default()
    },
    ..default()
});
```

## Capabilities and the CLI

`RuntimeConfig::capabilities` lists what mods may ask the host for: `log` (logging macros), `random` (`rand::random`), `commands` (`Commands`), `messages` (`MessageWriter`), `resources` (`app.init_resource` and `insert_resource`) and `assets` (`AssetServer::load`). All are allowed by default. A mod that uses one that's denied is refused when it loads, with an error naming it:

```text
error: the module isn't allowed what it uses: `random`, which it needs for `rand::random` and friends
```

`oxeon run` takes the sandbox's settings as options, or from a `[sandbox]` table in an `Oxeon.toml` next to the file (or in a folder above it, if it belongs to the same user as the file, or the file `--config` names); options override the file:

```sh
oxeon run dice.ox roll --fuel 1000000 --max-memory 16MiB --seed 42 --deny random --stats
```

```text
[sandbox]
fuel = 5000000
max_memory = "16MiB"
seed = 42
allow = ["log", "random"]   # only these; or: deny = ["random"]
```

`--stats` prints the settings and the fuel the call used.

`fuel = "unlimited"` (or `--fuel unlimited`) is for programs that run until they're done: a server, a service, a long computation. Such a program's memory comes from a free-list allocator, which reuses what's freed in any order and is kept from call to call, in place of the per-call arena (where only the last block freed is reused). `fuel = 0` is refused. Mods don't read `[sandbox]`: their limits are the game's.

`--frames N` and `--fps RATE` call the function again and again (until Ctrl-C, with only `--fps`). Each call gets the whole fuel budget and a fresh heap, as each system call of a mod does; a function that takes one more integer than the arguments given gets the frame number. `--stats` then prints the most fuel one frame used. A package can write them down in `[run]` (`function`, `fps`, `frames`), for `oxeon run` and its executable ([Frame loops](/docs/latest/packages/#frame-loops)).

## The operating system, for programs

A program (never a mod) can reach the operating system through WASI, as far as its sandbox says. A mod is refused it when it's compiled: naming `std::fs`, `std::env`, `std::net`, `std::thread`, `std::process`, standard input and output (`std::io::stdin`, `stdout`, `stderr`) or the clocks (`std::time::Instant`, `SystemTime`) in a mod is an error where it's first named ("`std::fs` isn't available to mods: they reach the game only through its systems"), and the runtime never gives a mod an OS function anyway. A mod gets the time from Bevy's `Time`, and `println!` writes to the game's log. Each part is off for a program unless granted:

| Capability | What it gives |
|---|---|
| `args` | the program's arguments, `std::env::args()` (`oxeon run prog.ox -- a b`, or a built executable's command line); without it, only its name |
| `env = ["HOME", ..]` | those environment variables, `std::env::var` (`--env HOME`) |
| `stdin` | its input, `std::io::stdin()`; without it, the input is empty |
| `clock` | `std::time::Instant` and `SystemTime`, and `std::thread::sleep` |
| `terminal` | the terminal it runs in, through the `crossterm` crate Oxeon has built in: raw mode (`crossterm::terminal::enable_raw_mode`: keys arrive as they're pressed, unechoed), which needs `stdin` and an input that is a terminal, and its size (`size`). Oxeon leaves raw mode when the program ends, however it ends |
| `fs = { read = ["data"], write = ["out"] }` | those directories (relative to the `Oxeon.toml`, and in its folder: an absolute path, `..`, or a link to outside it is an error), read-only or read-write, through `std::fs` (`--fs-read DIR`, `--fs-write DIR`, from the current folder, anywhere: whoever runs it grants those) |
| `net = { connect = ["example.com:80", "localhost:*"], listen = ["127.0.0.1:8080"] }` | connections to those hosts and ports (`*` for any port), through `std::net::TcpStream` (`--net-connect HOST:PORT`), and listening at those addresses, through `std::net::TcpListener` and `UdpSocket::bind` (`--net-listen HOST:PORT`) |
| `threads = 4` | up to that many threads besides `main` at once, through `std::thread::spawn` (`--threads N`) |
| `process = ["git", "./tools/build.sh"]` | running those programs, through `std::process::Command` (`--process NAME`): a name is found on the `PATH`, a path from the `Oxeon.toml`'s folder (from the current folder for `--process`) |
| `ext:sqlite` (in `allow`) | the host extension `sqlite`, which the package names in `[extensions]` ([Host extensions](/docs/latest/packages/#host-extensions)): native code the program calls through `ext::sqlite`. A program that uses an extension its sandbox doesn't grant is refused before it runs, and granting one `[extensions]` doesn't name is an error |

Output (`print!`, `std::io::stdout()`, `stderr()`) is always there.

Whether a stream is a terminal (`std::io::IsTerminal`: `stdin().is_terminal()`, `stdout()`, `stderr()`) needs no grant, as in Rust: input without `stdin` isn't one. Moving the cursor, clearing the screen and colors are text a program prints (ANSI escape codes), so they need nothing either.

```text
[sandbox]
allow = ["log", "stdin", "clock", "args"]
env = ["HOME"]
fs = { read = ["data"], write = ["out"] }
```

```sh
oxeon run tool.ox --allow log,stdin,clock,args --env HOME -- input.txt
```

A program that uses the clock without being granted it is refused before it runs, with what it needs:

```text
error: the program isn't allowed what it uses: `clock`, which it needs for `std::time` and sleeping (grant it in `[sandbox]` or with `oxeon run --allow`)
```

A built executable (`oxeon build`) keeps its grants: it gets its own command line as its arguments, and reads the variables it's granted where it runs, and `oxeon inspect` lists what it was granted. A mod can't use any of this: the game refuses a module that imports the operating system, whatever its capabilities.

In `std::fs` a program names files as it was granted them (`fs::read_to_string("data/in.txt")`). A path outside its directories, `..` included, or a write into a read-only one, is an `io::Error` with `PermissionDenied`, as the operating system would give. A program without any directory still runs, since many programs could read a file without needing to (a `wc` that reads its input when it's given no file names); each file it tries is `PermissionDenied`, with a message saying how to grant one. A built executable finds its directories from the folder it runs in. `std::path` (`Path`, `PathBuf`, `join`, `parent`, `extension`, ...) and `fs::read_dir` work as in Rust, with `/` between a path's parts, and errors say what a Rust program built for Linux says (`No such file or directory (os error 2)`).

`std::net::TcpStream::connect(addr)` connects where `net`'s `connect` lists: `addr` is `"host:port"`, `("host", port)` or a `SocketAddr`, and the host checks it against the grants by name before it looks anything up. A name is granted as itself and an address only as itself, so granting `localhost:*` doesn't grant `127.0.0.1`. Anything else is an `io::Error` with `PermissionDenied`. A granted name reaches whatever it resolves to, this machine and private networks included: whoever controls `example.com`'s DNS can point a program granted `example.com:443` at `127.0.0.1:443` or a router on its network. Grant a name only as far as you trust whoever runs it, and with a port, not `*`. (An editor plugin's names reach only public addresses; see the editor's grants.) The stream reads and writes as Rust's does (`Read`, `Write`, `BufRead`), with `set_read_timeout`, `set_write_timeout`, `shutdown`, `peer_addr`, `local_addr` and `try_clone` (another handle to the same connection, so one thread can read while another writes), and closes when it's dropped. A program holds at most 1024 sockets at once (an editor plugin 256), `try_clone`'s copies, listeners, UDP sockets and TLS connections included; one more is an `io::Error`, `Too many open files (os error 24)`, as when the system runs out of them, and a dropped one frees its place. A program that uses `std::net` without any `net` grant is refused before it runs. `SocketAddr`, `IpAddr`, `Ipv4Addr` and `Ipv6Addr` parse and print as in Rust. `std::net::TcpListener::bind(addr)` listens where `net`'s `listen` lists, checked the same way (`127.0.0.1:0` lets the system pick a port, which `local_addr` gives); `accept` and `incoming` give each connection as a `TcpStream`. A program that only connects can't listen: it's refused before it runs.

TLS goes over a connection: the `native_tls` crate, which Oxeon has built in (no dependency to add), as Rust's `native-tls` gives it. `native_tls::TlsConnector::new()?.connect("example.com", tcp)` does the handshake with the server named and gives a `TlsStream`, which reads and writes as the connection does (`Read`, `Write`, `get_ref` for the `TcpStream`, `shutdown`). The host does TLS (rustls, with post-quantum key exchange) over the connection the program opened, so it needs no grant beyond `connect`. The server's certificate must be for the name given and come from one of Mozilla's roots, or a certificate added with `TlsConnector::builder().add_root_certificate(native_tls::Certificate::from_pem(&pem)?)`; `disable_built_in_roots`, `danger_accept_invalid_certs` and `danger_accept_invalid_hostnames` work as in `native-tls` (an editor plugin's certificates are always checked: the two `danger_` options fail its `connect`). A handshake that fails is `Err(HandshakeError::Failure(e))`, whose message says why (`invalid peer certificate: UnknownIssuer`). `connect` takes a `TcpStream`, not any `Read + Write`.

`std::net::UdpSocket` uses the same two lists. Binding a socket is listening, since anyone can send to it, so `UdpSocket::bind(addr)` needs `addr` in `listen` (a program that only sends binds `127.0.0.1:0`, so it grants `listen = ["127.0.0.1:0"]` or `["127.0.0.1:*"]`). Sending is reaching out, so `send_to(buf, addr)` and `connect(addr)` need `addr` in `connect`, except to an address the socket has received a datagram from: a server answers whoever wrote to it with `listen` alone, as an accepted connection answers whoever opened it. `recv_from`, `peek_from`, `send`, `recv`, `peek`, `local_addr`, `peer_addr`, `try_clone`, the timeouts, `set_nonblocking`, `set_broadcast` and `set_ttl` work as in Rust: a datagram longer than the buffer is cut to it, and on Windows that's also an error.

`threads = N` lets a program run up to `N` threads besides `main` at once (`std::thread::spawn`, `Builder::spawn`, `thread::scope`). One more is an `io::Error` from `Builder::spawn` (`WouldBlock`), and `spawn` panics with it, as when the operating system refuses one; a thread that has ended frees its place. A program that starts threads without the grant is refused before it runs; one that only uses `Mutex` or atomics needs none. The threads share the program's memory limit and its fuel: they take fuel from one budget, a 256th of it at a time, and running out in any thread ends the program, as a stack overflow or `std::process::exit` in one does. So does a deadlock: when every thread waits for another (a lock, a `join`) and none can go on, the program ends with `deadlock: every thread is waiting for another`, where Rust's would hang. Each thread is an instance of the program's module on a thread of the host's, so it stays in the sandbox; a mod can't start threads, and the browser refuses a program that does.

`process = ["git"]` lets a program run those programs with `std::process::Command`, and nothing else. It names each as the program does (`Command::new("git")`): a name is found on the `PATH` of the machine it runs on (its absolute folders), once, before the program starts, never on a `PATH` the program sets for the child, so a program can't put a `git` of its own first; a path (`./tools/build.sh`) is found from the `Oxeon.toml`'s folder, and must be in it, as `fs`'s directories must. Anything else is an `io::Error` with `PermissionDenied`, saying the sandbox doesn't let it run that. There's no shell: the arguments go to the program as they are, so `arg("*.txt")` is the text `*.txt`. `output`, `status`, `spawn`, `wait`, `try_wait`, `kill`, `id`, `wait_with_output`, `arg`, `args`, `env`, `envs`, `env_remove`, `env_clear`, `current_dir`, `get_args`, `get_envs` and `Stdio::piped()`, `inherit()` and `null()` (with `child.stdin`, `stdout` and `stderr`, which write and read as Rust's do, and `Stdio::from` one of them, which connects one child to another) work as in Rust, and `ExitStatus` and `Output` print as Rust prints them on Linux. Unlike a Rust program's child, which gets its parent's environment, a child gets a clean one: a fixed `PATH` of the system's folders (`/usr/bin:/bin` on Linux and macOS, not `/usr/local/bin` or `/opt/homebrew/bin`, whose entries often link into folders of the user's; the Windows folder's `System32` and its kin on Windows, where `SystemRoot` is passed too), which `env_clear` doesn't take away and `env_remove` can't, the variables the program was granted (`env`), and the program's changes. The host's other variables, which may hold secrets, don't reach it, and neither do the folders of the host's `PATH`. A variable's name can't be empty or hold `=` or NUL (an `io::Error` with `InvalidInput`). A program can't set `PATH` or variables that have a child, or a program it runs, load or run code the variable names (`LD_*`, `DYLD_*`, `BASH_ENV`, `ENV`, `GIT_*`, `NODE_OPTIONS`, `PYTHONPATH`, `PERL5OPT`, `RUSTC_WRAPPER`, `HOME`, `EDITOR`, `PAGER` and others); `env_clear` clears the rest. `current_dir` takes one of the program's directories (`fs`), as the program names it with `std::fs`: not an absolute path, not `..`, and not a link that leads out of its directories. A child shares the program's input only if the program has `stdin`. `output` and `wait_with_output` read the child's output and error at once, so a child that fills one can't hang them, and stop the child once it has written more than the program's memory limit (an `io::Error` with `OutOfMemory`). A program may have 256 children at once, counting those it dropped that still run, and 1024 handles to children and their pipes (an editor plugin 256 of them together); one more is an `io::Error` with `WouldBlock`, as when the system refuses a process. A program that runs others without the grant is refused before it runs, and so is one granted a program it could change: a program granted by path, or found on the `PATH`, in a folder `fs` lets it write (or reached through one, links followed), or any `process` grant with a writable folder that holds the children's `PATH` folders. Grant the tool or the folder, or keep the tool outside the folders the program may write. The check follows symbolic links but can't see hard links: a tool that also has a hard link in a writable folder can be changed through that name.

These rules keep a program from swapping the tool it was granted for code of its own, but they aren't a boundary: what runs is outside the sandbox. A tool that runs commands of its own reads files in the folder it works in, and a program that may write that folder can put its code there. `make` runs a `Makefile`, `cargo` a `build.rs`, `git` the hooks and `core.fsmonitor` or `core.pager` of a `.git/config`, `npm` a `package.json`'s scripts. So `process` together with a writable folder the tool works in gives the program whatever its user can do. Grant such tools only to programs you'd trust with that, or only with folders they can read but not write. `std::process::id()`, `abort()` and `ExitCode` need no grant: they say nothing about the machine but the program's own process id.

**What a program runs is outside the sandbox:** it can do whatever you can, with whatever arguments the program gives it. Grant only programs you'd run that way yourself: a shell (`sh`, `cmd`), an interpreter (`python`) or a tool that runs commands of its own (`git -c core.pager=..`, `make`) gives the program everything. `oxeon inspect` lists the programs an executable may run. A mod can't run programs, and the browser refuses a program that does.

## Planned

- **Per-mod capabilities:** granting each mod access to specific resources, messages, assets and host APIs, instead of one set for all mods.
- **Separate permission sets** for game mods, editor tools and general-purpose programs, including controlled file and network access.

These are on the [roadmap](https://github.com/kcuwashere/oxeon/blob/main/docs/ROADMAP.md).
