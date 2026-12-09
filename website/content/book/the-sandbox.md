# The sandbox

> What a program may do, the limits it runs within, what happens when it fails, and how to set all of it in Oxeon.toml.

Every Oxeon program runs in a sandbox. That's true of a mod in a game and of a program run with `oxeon run` or built with `oxeon build`. The sandbox is why a game can load mods it has never seen, and why you can run an Oxeon program from someone you don't know.

## What a program can reach

An Oxeon program is compiled to WebAssembly and runs in its own instance, with its own memory. It can't read or write anything outside that memory. Unless it's granted them, it can't open files, use the network or read the clock. It reaches the world only through the host (the game, or the `oxeon` command), which offers a short list of **capabilities**:

| Capability | Lets the program | Used by |
|---|---|---|
| `log` | Print and log | `println!`, `info!` and the other logging macros |
| `random` | Get random numbers | `rand::random`, `rand::random_range`, `rand::random_bool` |
| `commands` | Spawn, change and despawn entities | `Commands`, in mods |
| `messages` | Send messages | `MessageWriter`, in mods |
| `resources` | Add resources | `app.init_resource` and `insert_resource`, in mods |
| `assets` | Load the game's assets | `AssetServer::load`, in mods: only from the game's asset folder |

All of them are allowed by default. A program that uses one that's denied doesn't start at all: it's refused when it loads, with an error naming what it needs.

```text
$ oxeon run --deny random
error: the module isn't allowed what it uses: `random`, which it needs for `rand::random` and friends
```

A mod never reaches the operating system: the compiler refuses a mod that names `std::fs`, `std::env`, `std::net`, threads, processes, standard input and output, the clocks or the terminal, and the runtime gives mods none of it. A program can be granted parts of it: its command-line arguments (`args`), its input (`stdin`), the clock (`clock`), environment variables by name, directories to read or write with `std::fs`, hosts to connect to with `std::net`, programs to run with `std::process::Command`, and the terminal (`terminal`: raw mode, for keys as they're pressed). Each is off unless granted, in `Oxeon.toml` or with `oxeon run`'s options:

```sh
oxeon run tool.ox --allow log,stdin,args --fs-read data -- data/in.txt
```

A path outside the granted directories is `PermissionDenied`, as the operating system would say, and so is a connection to a host the sandbox doesn't list. [Runtime capabilities](/docs/latest/capabilities/#the-operating-system-for-programs) lists them all.

## Limits

Two limits stop a program from taking over the machine it runs on.

**Fuel.** Each instruction the program runs uses fuel. When the fuel is gone, the program is stopped. An infinite loop ends instead of hanging, and a mod can't freeze its game. A mod gets fresh fuel for every system call, and a program gets it for one run of `main`. The default is 10,000,000, which is plenty for most programs.

**Memory.** A program may use up to 64 MiB by default, or what its `max_memory` says (up to 4 GiB). Asking for more fails.

```text
$ oxeon run --fuel 100000 --stats
fuel: 100000; memory: up to 65536 KiB; seed: new each run; allowed: log, random, commands, messages, resources, assets
fuel used: 100000 of 100000
error: ran out of fuel (it ran too long)
```

`--stats` prints the sandbox's settings and how much fuel the run used, which helps when choosing a limit.

A program that's meant to run until it's done, like a server or a long computation, asks for no limit: `--fuel unlimited`, or `fuel = "unlimited"` in its `Oxeon.toml` (below). It then also gets memory that's reused when it's freed, in whatever order, so it can run for as long as it needs to. (`fuel = 0` is refused: it would stop the program before it starts. A game's mods always have a limit.)

A program that runs for a long time, like an animation, runs one frame at a time instead: `--frames` and `--fps` call a function again and again, as a game calls a system, and each call gets the whole fuel budget and a fresh heap. A function that takes one more integer than the arguments given gets the frame number:

```oxeon
pub fn frame(n: u32) {
    let marks = ['|', '/', '-', '\\'];
    print!("\r{} loading", marks[(n % 4) as usize]);
}
```

```sh
oxeon run spinner.ox frame --fps 10      # until Ctrl-C
oxeon run spinner.ox frame --frames 40   # 40 frames, as fast as they run
```

A package writes these down in its `Oxeon.toml`, for `oxeon run` and for the executable `oxeon build` makes:

```toml
[run]
function = "frame"
fps = 10
```

What a program prints shows as it prints it, frames or not.

## When a program fails

A program fails when it panics (`panic!`, `unwrap()` on `None`, an index past the end of a `Vec`, dividing by zero), runs out of fuel or memory, or asks the host for something it may not have. In every case it stops right there, with a message that says why and, for a panic, where, in Rust's words:

```text
error: panicked at src/main.ox:3:19: index out of bounds: the len is 0 but the index is 2
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

With `RUST_BACKTRACE=1` set, as with a Rust program, the panic also shows how the program got there: each function, the innermost first, and where in it the program was. Here `main` called `last_score`, whose `scores[2]` panicked:

```text
error: panicked at src/main.ox:3:19: index out of bounds: the len is 0 but the index is 2
stack backtrace:
   0: last_score
             at src/main.ox:3:19
   1: main
             at src/main.ox:8:20
```

- With `oxeon run`, the error is printed and the command exits with status 101 for a panic and 1 for any other failure.
- A standalone executable from `oxeon build` prints the error and exits with status 101, as a Rust program that panics does.
- In a game, the system call that failed changes nothing, and the game decides what happens next. By default, a panic panics the game too, with the mod's message, as a panic in the game's own Rust code would; any other failure stops the mod, and the game gets a report saying why.

## Random numbers and determinism

Without randomness from outside, an Oxeon program does the same thing every time it runs, on every platform. Even float math gives the same bits everywhere. `rand::random` is the one exception. Its numbers come from the host, from a **seed**: a new one each run unless you give one. With a seed, the "random" numbers repeat, which helps with tests and replays.

```sh
oxeon run --seed 42
```

## Setting the sandbox in Oxeon.toml

Options on the command line are good for one run. A program that always needs more fuel, or should never use random numbers, says so in a `[sandbox]` table in its `Oxeon.toml`:

```toml
[sandbox]
fuel = 50_000_000
max_memory = "16MiB"
seed = 42
allow = ["log", "random"]    # only these; or: deny = ["random"]
env = ["HOME"]               # environment variables it may read
fs = { read = ["data"], write = ["out"] }
net = { connect = ["example.com:80"] }  # where it may connect
```

`oxeon run` and the executable from `oxeon build` both use it. Options on the command line override it for one run. In a workspace, a `[sandbox]` in the workspace's `Oxeon.toml` applies to every member that doesn't have its own.

A game sets its mods' sandbox in Rust, with `RuntimeConfig` (see [Runtime capabilities](/docs/latest/capabilities/)).

## Summary

- A program reaches only what the host offers: logging, random numbers and, in a game, commands, messages, resources and loading the game's assets. Each can be denied. A program, not a mod, can be granted its arguments, input, the clock, environment variables and directories.
- Fuel and a memory cap bound what a run can use.
- A failing program stops by itself. A failing mod's call changes nothing; by default, a panic panics the game and any other failure stops the mod.
- `[sandbox]` in `Oxeon.toml` sets all of this for a package.
