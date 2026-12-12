# Security policy

Oxeon runs code from mods inside a sandbox, so a way out of it is a security
issue. So is anything that lets a mod affect the game beyond what its
bindings allow: reading or writing memory it shouldn't, running without fuel
limits (per call and per frame), using more memory than the game's limits
allow (per instance, times the instances a mod may have), or crashing the
host. (By default, `ModFailurePolicy::Strict` carries a
mod's panic into the game on purpose, as a panic in the game's own code would
be; with `ModFailurePolicy::Always(FailureAction::DisableMod)`, a mod that can
still stop the game is a security issue.)

A mod can't reach Bevy's own entities (those holding resources, observers,
registered systems, windows, monitors, pointers and gamepads): a query,
`insert`, `despawn`, `observe` or a held `Entity` that does is a security
issue. So is an observer chain a mod sets off that overflows the stack instead
of stopping 64 deep with a mod failure.

A mod compiled ahead of time (a `.wasm` asset) is as untrusted as its
source would be: metadata in it that makes the game crash, hang or allocate
without bound is a security issue too.

Programs (`oxeon run`, and executables `oxeon build` makes) reach the
operating system only as far as they're granted: the arguments, standard
input, clocks, the environment variables named, the directories granted for
reading or writing, connections to and listeners at the hosts and ports
listed, up to the number of threads granted, the terminal (raw mode and its
size, with `terminal`; the host leaves raw mode when the program ends,
however it ends), and the programs listed in
`process` (which run outside the sandbox, as their user: what they do is
theirs, and they get a clean environment with a fixed `PATH`, a `current_dir`
within the program's directories, and no tool the program could write). TLS (`native_tls`) runs over a connection the program opened: a
certificate accepted that the program didn't ask to accept (from no trusted
root, expired, or for another name) is a security issue. A program that
reaches anything else (another file or directory, an environment variable it
wasn't given, another host or port, a program that isn't listed, or a listed
name that runs another program, through a `PATH` or a variable like
`LD_PRELOAD` it sets) is a security issue. So is a package or a
dependency that gets a file from outside its folder into a program when it's
compiled or built (`include_str!`, `[package] include`), or a `[sandbox]` that
grants more than folders in its package. A mod can't reach the operating
system at all.

Host extensions (`[extensions]`) are native code outside the sandbox, and
building one runs its build script on your machine. `oxeon` builds one only
after `oxeon extensions approve`, which pins the approval (kept in
`$OXEON_HOME`, never in the project) to the git commit or to a hash of the
folder's files: building an extension that isn't approved, or one that changed
since, is a security issue. The editor's companion (the game side of attaching)
serves only requests with its token, and the editor refuses a token that isn't
1 to 256 printable ASCII characters before connecting.

## Reporting a vulnerability

Please report it privately through
[GitHub's security advisories](https://github.com/kcuwashere/oxeon/security/advisories/new),
not in a public issue. Include what you did, what happened, and a mod or
program that shows it if you have one.

You'll get an answer within a week. Once it's fixed, the advisory is
published with credit to you, unless you'd rather not be named.

## Supported versions

Oxeon is in early development (0.0.x): fixes go into the latest release
only. The crates are on crates.io, the VS Code extension on the Marketplace
and Open VSX.
