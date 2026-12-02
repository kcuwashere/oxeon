# Direction: plan

What Oxeon is for, and how it answers three criticisms of its scope. The roadmap tracks it as M10, with parts in M6 and M9. [DESIGN.md](DESIGN.md) says what Oxeon is, [ARCHITECTURE.md](ARCHITECTURE.md) how its code is put together, and [PROGRAMS.md](PROGRAMS.md) how programs become fully capable. This plan ties them to one purpose.

## The criticisms

1. **The scope is both too large and too small.** A new language is a large project. Extending one Rust engine is a narrow use for it.
2. **It isn't modular.** Bevy support should be one crate among several (Bevy, macroquad, any Rust program), with an extension interface for Rust code in general.
3. **It's neither as accessible as Lua nor as powerful as Rust.** Modders already know Lua. Rust developers can expose Rust itself.

Each of them is partly right, and each one points at work that's already planned or cheap to add.

## What Oxeon is for

**Rust you can change while the program runs.** Try gameplay in a running Bevy game without recompiling it, then move the code into the game as Rust. The same code can ship as a sandboxed mod, or run as a sandboxed program.

That's three uses of one language, in this order of importance:

1. **Iteration.** A Bevy developer writes a system in Oxeon, sees it reload in a running game in milliseconds, and moves it into the game's Rust code when it's settled. Bevy's compile times make this the main reason to use Oxeon.
2. **Mods.** The same code, written by players, sandboxed: it can't crash, freeze or corrupt the game, and can only reach what the game grants.
3. **Programs.** Rust programs that run sandboxed, with the capabilities they state.

Mods for players are one use, not the only one. Oxeon is Rust-like so that code moves into Rust without being rewritten, and so that it works with Bevy's own types.

### Against Lua

`bevy_mod_scripting` already gives Bevy games Lua and Rhai. Oxeon doesn't compete for modders who want Lua. It's for people who write Rust: the game's developers, and players of games whose developers want their mods in the game's own language. A Lua script can't be moved into the game. An Oxeon system can.

### Against hot-patching

Hot-patching native code (Dioxus's `subsecond`, used by `bevy_simple_subsecond_system` and `bevy_hotpatching_experiments`, with upstream work tracked in Bevy's issue #19296) is the closer competitor for the iteration use. It patches the game's own Rust. It needs the `dx` command-line tool, runs patched systems one at a time instead of in parallel, can't reliably change components or resources, and doesn't work on the web or in a shipped game.

Oxeon's edge is everything else: mods define components and resources at runtime, reload on the web, run sandboxed, and ship. Its weakness is that the code isn't Rust until it's moved. The promotion guarantee below closes that gap, and a benchmark (reload time and frame time against hot-patching) keeps the comparison honest.

## Where things stand (December 2026)

- **Mods are checked against Rust.** A mod may import what it uses as a module of the game would (`use bevy::prelude::*;`, `use crate::Health;`); the bindings bring them in when it doesn't. Every example game compiles its mod with `rustc` as one of its modules and runs it that way with `--native`, and the tests compare the two. Unknown paths into other crates (`use bevy::prelude::Nope;`) aren't errors in a mod yet: only `rustc` catches them.
- **The runtime has no Bevy in it.** `oxeon-runtime` runs a module in Wasmtime or a browser, with fuel, memory limits and capabilities. Only the `oxeon` crate (the plugin) depends on Bevy.
- **The compiler does.** Bevy's ECS is built into the compiler:
  - `oxeon-types`: `Ty::Query`, and `SystemParam` rules in resolution and checking;
  - `oxeon-mir`: `build/ecs.rs`, and queries in the borrow checker;
  - `oxeon-codegen`: which functions are systems, their parameters, and `add_systems`' ordering;
  - the library: `library/bevy`.

  ARCHITECTURE.md plans to move this out (`oxeon-host`, `Target`, `oxeon-ecs`; M9).
- **Programs** are the conformance suite for "it's Rust": PROGRAMS.md's nine reference programs, each compared with the same program built by `rustc`. `wc` runs today.

## The parts

### Promotion as a guarantee

The claim "your experiment moves into Rust" is tested, not promised.

- **Explicit imports in mods.** A mod may write the `use`s Rust would need (`use bevy::prelude::*;`, `use crate::Health;`, where `crate` is the game). The bindings still bring them in when it doesn't, so existing mods keep working.
- **`oxeon export <mod>`** writes the mod as a Rust module: its source, with the imports the bindings brought in written out. Nothing else changes; if anything else had to, it would be a difference from Rust and a bug.
- **Every example mod is compiled by `rustc`, in its game.** Each example game under `crates/oxeon/examples/` gets a `native` mode that builds the exported mod into the game instead of loading it. `crates/oxeon/tests/examples.rs` runs both and compares their output frame by frame.
- **"Move to Rust"** in the language server: a code action that exports a mod, or one system, into the game's source.

### A host interface for any Rust program

Bevy becomes the first host, not the only one.

1. **ARCHITECTURE.md steps 5–6:**
   - `oxeon-host`, one table of imports and capabilities;
   - `Target::Mod` and `Target::Program`;
   - `oxeon-ecs` out of the checker, MIR and code generation.

   After them, the compiler knows nothing about Bevy unless a target links `oxeon-ecs`.
2. **The host table, open to hosts.** A Rust program declares what scripts may use: functions, and types through `bevy_reflect` (which works without Bevy) or a derive. From the declaration, the host gets the bindings library the compiler links (as `oxeon-bindings.ox` is generated today) and the imports the runtime provides.
3. **Crates:**
   - an embedding crate: compile, load, call, hot-reload and sandbox, with no Bevy;
   - the Bevy plugin on top of it, with `oxeon-ecs`.

   Today's `oxeon` crate is the plugin. Which of the two keeps the name is open (below).
4. **Two more hosts, as tests:**
   - **a plain Rust program** that embeds Oxeon for rules it reloads (the smallest host, and the template for others);
   - **a macroquad game**: the critic's example, an engine without an ECS, where scripts are functions the game calls each frame.

   Each is an example with a test, as the Bevy games are.

Out of scope: calling any Rust crate's functions from a script without the host declaring them. A sandboxed script reaches only what its host grants; that's what makes it safe to run.

### Accessibility and power

- **Accessibility, for Rust developers:** errors that match `rustc`'s ([DIAGNOSTICS.md](DIAGNOSTICS.md)), the playground, the editor, and reload measured in milliseconds. Teaching Rust to Lua modders isn't a goal.
- **Power:** PROGRAMS.md's reference programs, each valid Rust with the same output as `rustc`'s, and `std_survey.tsv`'s share of `std` that works. Both are shown on the website. The book's "Differences from Rust" page should get shorter with each release.

### Saying it

- README, DESIGN.md's goals and the website's home page lead with iteration: "Change your Bevy game while it runs, in Rust you can keep."
- DESIGN.md's non-goal "a general-purpose language outside Bevy" becomes: Bevy is the first host and the one Oxeon is built around; other Rust programs can host it through the embedding crate.

## Order

Programs stay the first priority. Steps 1–2 are small enough to take alongside them; the rest follows ARCHITECTURE.md's order.

1. **Explicit imports and the `rustc` check** of every example mod in its game, in CI.
2. **Saying it:** README, DESIGN.md, the website's home page.
3. **PROGRAMS.md's reference programs**, as planned (M6).
4. **ARCHITECTURE.md steps 5–6:** `oxeon-host`, Targets, `oxeon-ecs` (M9).
5. **The host table open to hosts,** and the embedding crate.
6. **The plain Rust host,** then the **macroquad host**.
7. **`oxeon export`, "Move to Rust",** and the benchmark against hot-patching.

## Open questions

- **Crate names:** keep `oxeon` as the Bevy plugin and name the embedding crate (`oxeon-embed`), or make `oxeon` the embedding crate and move the plugin to `oxeon-bevy` (a breaking change for every game that uses it)?
- **The second engine:** macroquad, or another engine without an ECS?
