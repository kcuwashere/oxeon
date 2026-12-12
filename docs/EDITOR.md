# The editor: a design

Status: the agreed design. Its first thin step is built: attaching to a game, reading an entity and editing it through the edit log from the command line (`editor/`), with grants for plugins and an installer that records the user's approval of them. How plugins run in the editor, the events they hear, and the UI and theme they use are designed below and in [editor/API.md](editor/API.md), before their code; built since, with the first panel on them, the edit log, an example plugin.

## In one paragraph

A minimal editor for Bevy games, built with Bevy, that works with any Bevy game, whether or not the game uses Oxeon. It edits a game live while it runs, and can later make those edits permanent. Its core is a small scaffold: a command line, attaching to a game, and a plugin installer. Everything else is a plugin written in Oxeon, including the panels it comes with, which are working examples to copy and change rather than fixed features. The model is Neovim: a small, stable core, and users who extend it in any direction and build an ecosystem around it.

## Principles

1. **The API is the product.** Users build the editor they need from the core's API, so that API is small, documented, versioned and stable. Features are plugins.
2. **Configuration is code.** A user's editor is an Oxeon package (`init.ox` and its plugins), kept in git like any other code.
3. **The examples are the documentation.** The editor's own features (hierarchy, inspector, edit log, and the rest) are working examples, written against the same API a user's plugin gets. Nothing depends on them, and a user can replace or remove any of them. If they can be built with the API, so can anything like them.
4. **Minimal interference.** Attaching the editor must not change how a game behaves, beyond the edits made on purpose. A bug seen with the editor attached also shows without it.
5. **The user decides access.** What the editor may do to a game, and what each plugin may do on the user's machine, is visible and decided by the user.
6. **One language.** Plugins are written in Oxeon. One package system, one set of docs, plugins that build on each other, and one sandbox for all of them.

## The examples

The examples are what an ecosystem starts from, so they are rich and varied, not minimal:

- **Broad.** They cover the kinds of plugin people will write: panels (hierarchy, inspector, edit log), tools that edit the world (move, duplicate, align), commands and keymaps, gizmos, file and asset handling, and the scene writer's use. Between them they use every block of the API.
- **Built to be taken apart.** Each is small enough to read in one sitting, documented, and written to be copied and changed; shared pieces are libraries other plugins can use.
- **Not stable.** The examples are maintained with care (tested, reviewed, with a changelog), but they are outside the API's stability promise: any release may change them. Users copy and adapt them, or pin a version in their lockfile; plugins build on the API, not on the examples.
- **Tested.** Each example has headless tests, and together they are the API's acceptance tests: an API feature is done when an example uses it and a test runs that example.

Built: the edit log (`editor/examples/edit_log`), a panel listing the session's edits, and a light theme (`editor/examples/light_theme`), a theme plugin; their tests (`editor/dodge/tests/edit_log.rs`, `light_theme.rs`) install them from their folders, as a user would, and run them against dodge.

## The reference game

The dodge game (`examples/programs/dodge`) is the reference target. It runs headless, is deterministic, and is tested in CI on Linux and Windows. Each editor step is done when a headless test performs it against dodge.

The editor's tests run dodge as a game's developer would run it with the editor: `editor/dodge` builds dodge's own source, unchanged, with the companion and stable ids for the entities the tests read, added by a plugin of that build's own (a build for development; dodge's `Cargo.toml`, `oxeon run` and their comparison don't change). `editor/dodge/tests/attach.rs` starts it headless and attaches the editor, which reads dodge's score text by its stable id.

## Theming

Plugins from different authors have to look like one editor, so theming is part of the API, and every plugin, the examples included, follows its rules:

- **Tokens, not colors.** The theme is a set of named tokens (surface, text, muted text, accent, selection, warning, error, borders; spacing steps; font sizes; line height). Plugins use tokens only; a hard-coded color or size is a bug.
- **A theme is a plugin.** It defines the tokens' values. Changing theme changes every panel at once, the examples' and the user's.
- **Contrast is a rule, not a taste.** Text against its surface meets a minimum contrast ratio (WCAG's 7:1 for body text in the default theme, 4.5:1 for any theme), and state never shows by color alone (selection, errors and warnings also have a shape, mark or text).
- **How a theme is named and read** is in [editor/API.md](editor/API.md), "Theme".
- **The default theme** is the core's (`core.default`), so the editor has one with nothing installed; the theme example (`editor/examples/light_theme`) defines its own through the same API, to copy. It is dark and high-contrast, and puts productivity before looks: dense layouts, every action reachable from the keyboard and the command line, no animation that delays input, and no decoration that costs space.

## The core

Only what plugins can't do for themselves, and what an ecosystem needs to form:

- **A command line**, for running commands and loading plugins. With nothing installed, the editor is still usable from it.
- **Attaching** to a running game, and starting one.
- **A plugin installer**, with:
  - plugins from a folder or git, git ones pinned in a lockfile to an exact commit, so a setup is reproducible and an update never changes under the user;
  - a check of the editor API level each plugin needs, refusing one that won't work;
  - each plugin's grants, shown at install for the user to approve.
- **The API** plugins are written against (next section).

## The API's building blocks

| Block | What it covers |
|---|---|
| Sessions | Games the editor is attached to; attach, detach, start |
| Queries and edits | Reading a game's world; changing it with edits that go through the edit log |
| Events | Game attached, selection changed, edit applied, entity spawned, ... |
| Commands and keymaps | Named commands, for the command line and for keys |
| UI | Panels and layout. The UI is Bevy UI, as ECS entities in the editor's world, so plugins build it with the same bridge mods already use for a game's world. The UI API is retained and batched from its first version, with virtualized lists |
| Theme | The theme's tokens, which every plugin's UI uses (see "Theming") |
| Storage | Scene files, the game's assets, and each plugin's own state |

Each block gets a short spec before its code: the first ones (sessions, commands and the command line, reading an entity, editing it through the edit log) are in [editor/API.md](editor/API.md), which also fixes how commands and events are named (`namespace.name`, the namespace being the plugin's package).

The API has a level, starting at 0. Until level 1, breaking changes are allowed, each with a migration note. From level 1, a change that breaks plugins needs a new level and a deprecation period. The API is made of plain, serializable calls and messages, so that it could be reached over RPC later without a redesign; nothing promises that yet.

## Plugins

- A plugin is an Oxeon package. Plugins can depend on other plugins as libraries.
- A plugin declares the grants it needs in its `Oxeon.toml`'s `[sandbox]`, as Oxeon programs do (below). The installer shows them; the user approves once and can widen or narrow them at any time. A plugin may declare `full` access: that is allowed, but always visible. No plugin gets access it hasn't declared.
- Editor plugins get their own fuel and memory limits, separate from a game's mods'.
- Plugins follow the mod rules: a version that doesn't compile leaves the previous one running, and a system that crashes is disabled, with a report. A broken plugin can't break the editor you'd use to fix it.

### Grants

What a plugin may do beyond its own code and state is a short list of grants, each of which a user can judge at install.

- **What a grant names.** Through the editor, one grant per kind of reach: `read` (the attached games' worlds, their time per frame, and the edit log, which holds their values), `edit` (changing those games: `world.set`, reverting and replaying edits; it gives `read` too, as every edit reads first, and as `fs`'s `write` gives reading), `sessions` (attaching to games and detaching), `scene` (naming a game's scene file and writing kept edits into it: a file on this machine), and `full`, every grant the editor has, now and in later versions. Listing the sessions needs `read` too, as they name the games' addresses and scene files; what says nothing of a game (`command.list`, running a command) needs none. Of the machine, the programs' grants (`fs`, `net`, `process`, `env`, `threads`) come when plugins run in the editor; until then a plugin is refused them, as every mod is.
  *Why coarse:* five names a user can decide on at install. Finer limits (which components, read-only) are the game's, set with the companion's access limits, which hold for every plugin and the user alike.
- **Where a plugin declares them.** In its `Oxeon.toml`: `editor = ["read", "edit"]` in `[sandbox]`. A plugin is a mod (`kind = "mod"`): Oxeon code the editor loads, which reaches nothing but through the editor; `editor` in a program's or a game's manifest is an error.
  *Why `[sandbox]`:* it's where every package's grants are, so the installer shows one table, and a plugin's machine grants will join it there. *Why a key of its own, not `allow`:* a mod's capabilities (`allow`) are on unless denied, because they act in the world that loads it; the editor's reach other processes' games and the user's files, so they're off unless declared.
- **How it's enforced, and where.** In the editor, where a call takes effect: every request to a game goes through one function, which needs `read` for the methods that only read (the companion's read-only list, now shared by both in the protocol crate) and `edit` for the rest; attaching and detaching need `sessions`; naming the scene file and reading or writing it need `scene`. Each call (and each core command) also checks its grants before it starts ([editor/API.md](editor/API.md), "Grants"), so a refused one changes nothing, not even the editor's state.
  *Why both:* the check before a call keeps a refusal clean; the check where it takes effect means no path around it, so a command a plugin runs (`command.run` of `:set`) has the plugin's grants, not the user's.
- **Who has what.** The user (the command line, the editor's own code) has every grant. A plugin's call has the plugin's grants; a plugin's code always runs as the plugin, a command of its run by the user included (when plugins load, their commands' handlers make their calls with `call_as`), and a call made while another plugin's runs (one plugin's command run by another) has only what both have, so grants narrow along a chain and never widen.
- **What is refused without one:** the call, with `not_granted`, naming the plugin, the grant, what needed it, and the line to add to `[sandbox]`.
- **Approved, not declared.** A plugin has the grants the user approved when installing it (below), and only those it still declares: a plugin that stops asking for a grant loses it. One that declares more than was approved is refused until the user approves again.

### The installer

The thinnest installer that keeps the user in charge: it reads a plugin from a folder or a git repository, shows what it asks for, and records what the user approved in a lockfile. The editor's app loads every installed plugin at start, checked again, and runs it ("Running in the editor"); loading one gives its grants ([editor/API.md](editor/API.md), "Plugins").

- **Where from.** A folder on this machine (`:install ../inspector`, kept as its absolute path) or a git repository, `git+<url>`, with `?branch=..`, `?tag=..` or `?rev=..` (`:install git+https://example.com/inspector?tag=v1`), named as `Oxeon.lock` names a git dependency. No registry, as packages have none.
  *Why:* the package format already has both, and the git cache and checkout code with them.
- **What it reads.** The plugin's `Oxeon.toml`: a mod package (`kind = "mod"`), its `editor = [..]` in `[sandbox]`, and the API level it targets, `[editor] api = 0`. A plugin without `[editor]` is refused: a plugin that doesn't say which level it was written for can't be checked.
  *Why a table:* the rest of what the editor reads from a plugin (its entry point, its commands) will join it, as `[game]` holds a game's.
- **The API level.** The editor supports levels from `MIN_API_LEVEL` to `API_LEVEL` (both 0 now); a plugin for another is refused with `api_level`, at install and again at every load (an editor update can drop a level). Until level 1 a level-0 plugin can break with any release (its migration note says how); from level 1 a level stays supported through its deprecation period.
- **Approval.** `:inspect <source>` shows the plugin's name, version, level and each grant it asks for with what it allows. It also gives the `:install` line for what it read, a git source pinned to the commit shown (`?rev=..`), so a branch that moves between the two can't change what's approved. `:install <source> <grant>..` installs it with the grants named, each one it asks for (`edit` approves `read` too, as it gives it); none named installs it with none. Installing again (an update) replaces the record, with the grants named then. Only the user can inspect or install: a plugin, even one granted `full`, is refused with `not_granted`, since approving grants is the user's decision and installing fetches code and runs `git`.
  *Why approval is a list typed, not a yes:* the user can narrow at install as at any time, and the line says exactly what was approved.
- **The lockfile**, `Plugins.lock`, in the editor's configuration folder (`--config`, by default `$OXEON_HOME/editor`, `~/.oxeon/editor`), beside its git cache (`git/`, laid out as oxeon's own). One entry per plugin: its name, its source, its version (from `[package]`, if it has one), the commit for a git source, the API level, the grants it asked for, and the grants approved. A git plugin loads from its locked commit, so an update upstream changes nothing until the user installs again. A folder is the user's own code, changing as they work: it's recorded by version, not pinned, and its grants and level are checked at each load like any plugin's.
  *Why a lockfile of its own, not `Oxeon.lock`:* `Oxeon.lock` is oxeon's, for builds, and holds commits only; the approvals are the user's decisions, and outlive a configuration package's rewrites. The user can narrow a plugin's grants by editing its `grants` (the file is plain TOML), and commit the file with their configuration.
- **Loading** (`Editor::plugin(name)`) reads the record and the plugin's `Oxeon.toml` at its folder or locked commit, and refuses: a plugin not installed (`not_installed`), a level the editor doesn't support (`api_level`), a different package at that place (`bad_plugin`), and a plugin that now asks for a grant it didn't ask for when approved (`grants_grew`, naming the new grants and the `:install` line approving them). Otherwise it has the approved grants it still asks for.
  *Why refuse rather than drop the new grant:* a plugin that asks for more has changed what it does; running it with less would fail in ways the user can't trace to the update.
- **Dependencies.** A plugin builds from its own files and from commits it names, never from the user's other files: each path dependency (its own, and its path dependencies', transitively) is inside the plugin's folder, compared after links are followed, so a link inside the folder can't point out of it; each git dependency is pinned to a commit by the plugin's `Oxeon.lock` (`oxeon check` in its folder writes it); and no package of it has host extensions. Otherwise it's refused with `bad_dependency`, at `:inspect`, at `:install` and at every load; at load the project as loaded for the build is checked again, so a dependency's `Oxeon.toml` changed in between can't reach outside either.
  *Why:* a plugin's folder is what the user approved; a path dependency outside it (`../../secrets`) or a branch that moves would build code the user never saw, with the plugin's grants.
- **Not yet:** a digest of a folder's files, removing a plugin by command (delete its entry), plugin dependencies' grants (a library a plugin uses is compiled as its code, so it has the plugin's), and the machine's grants (with plugins running in the editor).

### Running in the editor

The design for plugins' code running in the editor; the roadmap's M11 lists it as steps, each one pull request. Built: the app, loading and running plugins (the first step), plugins' calls to the editor (the second), plugins' commands (the third), and panels (the UI's nodes, headless; no window yet), the theme, and the first panel, the edit log.

- **Built: the app.** `editor/app` (the `oxeon-editor-app` crate, with the `oxeon-editor` executable, headless) adds `OxeonPlugin` with limits of the editor's own: 10 million fuel a call and 50 million a frame for each plugin, 32 MB of memory (one instance), 250 ms a call; a system that fails is disabled with a report (`ModFailurePolicy::Always(DisableSystem)`); no `assets` capability, as a plugin has no asset folder. At start it reads `Plugins.lock` and checks each plugin with `Editor::plugin_package` (the core's `Editor::plugin`, with the plugin's folder, or its git checkout at the locked commit); a refused one is a `PluginRefused` message, with the core's error (`grants_grew`, `api_level`, `bad_plugin`, ...), and `oxeon-editor` prints it on standard error. A plugin checked is built into one module with its dependencies, against the editor's bindings, and loaded as a mod is (`ModReport` says what happens to it, under its name); `LoadedPlugins` holds those built, with their grants. Its git dependencies are those already cached: loading fetches nothing. The build uses the project the core checked, from the `Oxeon.toml` it read once, so grants or dependencies changed between the check and the build never reach it; one whose `Oxeon.toml` changed meanwhile is refused all the same (`plugin_changed`). Its source files are read only inside its packages' folders, links followed. Each plugin is checked right before it's built, one at a time. A panic in the compiler (an internal compiler error) is that plugin's `CompileFailed`, not the editor's crash. The limits hold for the module compiled ahead of time as for a mod's source: a plugin that allocates past 32 MB or never returns is stopped and its system disabled, and the editor and the other plugins run on. A compile has no deadline yet (the roadmap lists it).
- **Built: editor calls.** `oxeon_editor` is in `oxeon-host` (`call`, `response`), and only a runtime with `RuntimeConfig::editor_calls` links it: the editor's app sets it, and every other host (a game, `oxeon run`, programs, the browser) refuses a module importing it when it loads. The app's `Core` answers (`oxeon::editor::serve::<Core>`): a plugin's system or observer whose module imports the calls takes `Core` mutably, so Bevy runs them one at a time and the core has no lock; the host lends the core to the call for its length only: it's moved out of its resource into the plugin's instance and back after, also when the call traps (`ModInstance::with_editor`, no `unsafe`), its `Default` standing in meanwhile, which nothing sees. Each call is made with `Editor::call_json_as` as the plugin whose module runs (named by the app when it loaded it, never by the plugin), with the grants it was loaded with. The response is `{ "ok": value }` or `{ "error": { code, message } }`. Limits: a request of at most 1 MiB and a response of at most 4 MiB (`too_large` past either), 64 calls per plugin per frame, from all its systems and observers (`too_many_calls` past them), and 100 ms of calls per plugin per frame (`too_slow` once spent; a game's answer to a plugin's call waits at most 100 ms, `timed_out` past it with the session kept, the user's 10 s, each from connecting to the answer's end: so a plugin's call stays within its own 250 ms limit); reading the request and copying the response cost fuel. A call from `plugin(app)` is `unavailable`. A malformed request is `bad_call`. None of these trap: the plugin gets the error and runs on. Plugins get the `editor` library as a crate of their own when the app builds them (`editor/app/library/editor.ox`): `editor::Json` (numbers kept as their text, so 64-bit entities survive; nesting limited to 128), `editor::call` and `call_text`, `editor::Error`, and typed calls for `log.list` (`editor::log::list()`) and `world.get` (`editor::world::get(session, entity)`); more come as plugins need them.
  *Not as designed:* the compiler doesn't give the `editor` library to packages with `[editor]` yet; the editor's app adds it when it builds a plugin, so `oxeon check` in a plugin's folder doesn't know `editor::`. The `#[editor]` declarations it uses are body-less functions as `std`'s `#[wasi]` ones, which any crate can write: what stops a game's mod is the runtime's refusal at load, not the compiler. A call to a game blocks the editor's frame until the game answers (the call time limit doesn't interrupt the host).
  *Why a lent core:* the core stays the app's resource and the editor's other systems (the command line) use it as before, with no lock; a lock would deadlock when a plugin's command, run inside the core, calls the editor (the next step).
  *Why the app builds the package:* `OxeonPlugin` compiles one source file or loads a module compiled ahead of time; a plugin is a package, which the app builds as `oxeon build` builds a mod package and hands over as such a module, so the plugin crate needs no change. Reloading a plugin as its files change comes later.
- **Built: plugins' commands.** A plugin registers a command with `command.register` (`editor::command::register(name, summary, args, handler)`), from a system (a call from `plugin(app)` is `unavailable`), its handler a public function of the plugin taking nothing and returning nothing; the user runs it from the command line and other plugins with `command.run` (`editor::command::run`). The handler runs in the plugin's instance as the plugin (`PluginCode`, given by the app: `oxeon::editor::run_command`, which lends the core to it as to a system's call), reads its arguments with `command.args` and gives its value with `command.reply`. Names: a plugin's own namespace only, never `core.`; a name another plugin has is `taken`, its own again replaces it; a name alone the core has is the core's. A plugin whose code waits further up can't be run again (`reentered`): no deadlock on its one instance, and no recursion; and at most two plugins' commands nest (`too_deep`), bounding the thread's stack. A plugin registers at most 256 commands. Its calls, fuel and time are its plugin's per frame, as its systems'. A failing handler is `command_failed`; the plugin isn't stopped for it.
- **Built: panels.** The app makes the core's frame as Bevy UI in its world (`editor/app/src/ui.rs`, the `Frame` resource): a root, the `left` and `right` docks beside the centre, the `bottom` dock, and the command line, all `oxeon::HiddenFromMods`. `ui.panel` (no grant, as API.md says) records the panel in the core, which takes its node's entity from the app's world (a `RemoteAllocator`, so the call needs no world), and the app spawns it before the call's commands apply (`EditorHost::apply`), so a plugin puts its nodes under `panel.entity` in the same system. The panel's node is `oxeon::OwnedByMod` by its plugin, under an outer node and a title row the core keeps. The mods' plugin enforces both markers for every mod: a hidden entity isn't in mods' queries; a call that inserts on, despawns, observes or puts an entity under a hidden entity (or anything under it), or another mod's owned entity (or anything under it), is refused before any of its commands apply, a failure as any other; the owner can't despawn or move its panel's node itself. Narrower than this section first said ("plugins may change each other's nodes"): other plugins can't put nodes in a panel or despawn its nodes, and their queries don't see a panel's nodes at all (each node at or under a panel's carries its plugin's marker, kept as the hierarchy changes, and every other plugin's queries filter it out), so no plugin reads or changes what another shows. A plugin has at most 16 panels, each name at most 64 bytes; an unloaded or reloaded plugin's panels go (`Editor::plugin_unloaded`, which the unload and reload path will call: the editor doesn't unload or reload plugins yet). A plugin that fails (any `ModReport::Failed`, or a compile failure that keeps nothing) loses its panels; it may make them again. Not yet: a window (the app stays headless), the centre's lines, and keys.
  *Not as designed:* a handler's Bevy commands aren't applied (it runs outside the world), and the commands a plugin no longer registers stay until reloading plugins comes (re-registering replaces).
  *Why a handler takes nothing:* the host calls only functions with numbers in and out; arguments and value as calls keep one message format and need no ABI of their own. *Why refuse re-entry:* a plugin has one instance, busy while its code waits; a second would see half-done state.
- **Built: the theme.** The core keeps the themes as text and checks each at `theme.define` (`editor/core/src/theme.rs`: WCAG's contrast for the pairs API.md lists, `#rrggbb`, positive sizes); `core.default` is the current one with nothing installed (every checked pair at least 7:1). The app keeps the current one as the resource `editor::Theme` (`editor/app/src/theme.rs`, Bevy `Color`s), rewritten in `First` when the core's current theme changes, and styles the core's nodes (root, panels' outer nodes, title rows, command line) from it. *Not as designed:* themes stay when their plugin is unloaded (a reload replaces them in place, no flicker to `core.default`); `space` is a `Vec<f32>` in the resource, as arrays don't cross to mods yet. When the current theme changes the core queues `core.theme_changed` (no grant, no fields), triggered after `sync` in the same frame, so its observers read the new resource; an observer can't change the current theme (`in_event`).
- **Built: the first panel, the edit log.** An example plugin, `editor/examples/edit_log` (package `edit_log`, granted `read`), on the API alone: the core has nothing for it. Its system makes the panel `edit_log.log` (`ui.panel`, the bottom dock: its lines are long) the first frame it runs, and a node of rows under it, one per entry of `log.list`, newest first: the entry's number, its state, what it changed (`#id` or the entity, the component's or resource's last path segment, the field) and from what to what, values cut at 32 characters. The newest 50 show, and a line counts the rest, as the UI's rule on lists asks until virtualized lists come. Colours and sizes are the theme's: the rows' node `surface` with `space[1]` around it, lines at `font_size_small` in `text` (applied), `text_muted` (reverted, and the count lines) or `warning` (overwritten, unverified), the state written out too, so it never shows by colour alone. Tested headless against dodge (`editor/dodge/tests/edit_log.rs`): installed from its folder, its rows read from the app's world as the user edits, reverts and changes the theme.
  *Why observers only mark the rows stale:* the log's events can come 64 a frame and a plugin has 64 calls a frame; a `log.list` per event would run out, so the observers (`core.edit_applied`, `core.edit_reverted`, `core.events_dropped`, `core.theme_changed`) set a flag and one system makes the rows again with one call. *Why the rows are made again, not changed in place:* entries change state (reverted, overwritten) as well as arrive, and refreshes come only on events, so remaking them is simplest to read and costs nothing between events.
  *Not as designed:* the theme's `line_height` is the gap between rows (`font_size_small` × (`line_height` − 1)), as Bevy's `LineHeight` isn't given to mods yet.
- **Built: the theme example, a light theme.** An example plugin, `editor/examples/light_theme` (package `light_theme`, no grant), on the API alone. A `Startup` system defines `light_theme.light` with `theme.define` (its tokens a JSON text in the source, every one given) and chooses it with `theme.set`; if the editor refuses the tokens (`low_contrast`, `bad_argument`, `bad_call`) it logs the code and message and leaves the theme as it was. Every pair the core checks is at least 7:1, as in `core.default`, and `border` 3.3:1 on `surface`; the sizes are `core.default`'s. Tested headless against dodge (`editor/dodge/tests/light_theme.rs`): installed beside the edit log, the core's frame and the edit log's rows take its colours, and `:theme core.default` and back restyles both; a copy with a muted text under the rule leaves `core.default` current and says why.
  *Why it chooses its theme at start:* installing a theme plugin is choosing a look, as API.md's "Choosing" has a theme plugin do; the user goes back with `:theme core.default` (until the storage block keeps the user's choice, the plugin chooses again at each start). *Why tokens as JSON text:* `theme.define` takes JSON, and a copy changes one value per line, with the ratios beside it.

- **The editor is a Bevy app with `OxeonPlugin`.** A plugin is a mod, so it runs as one: the editor's app adds `OxeonPlugin`, with fuel and memory limits of its own, and each installed plugin is loaded as a mod is in a game, its `plugin(app)` adding its systems and observers to the editor's world. At start the app loads every plugin in `Plugins.lock` through `Editor::plugin`, so the checks of an install (level, grants that grew, the package at its place) hold at every start, and a refused plugin is reported and not run. A plugin package is built into one module with its dependencies, as `oxeon build` builds a mod package.
  *Why:* the mod rules (a version that doesn't compile leaves the old one running, a crashing system is disabled, fuel and memory limits), reloading, observers and Bevy UI for mods all exist; a runtime of the editor's own would redo them.
- **Where it lives.** A new crate, `editor/app`, the Bevy app: it owns the core's `Editor` as a resource, adds `OxeonPlugin` (the main workspace's `oxeon` crate, by path, as `oxeon-game` uses it, so Wasmtime stays pinned by it), and later the window and the UI. The `oxeon-editor` executable moves there. `editor/core` stays as it is, with no Bevy and no Wasmtime.
  *Why:* the core's calls and checks are tested in seconds without a world; the app is the only place that needs a runtime, and it is what would be replaced if the API were served over RPC.
- **Editor calls are one host function, made as the plugin.** A new module in `oxeon-host`, `oxeon_editor`, has two functions: `call` takes a request (the API's JSON message, as in [editor/API.md](editor/API.md)) and gives the length of the response, and `response` copies the response into memory the plugin allocated. Only the editor's app gives this module; a game's mod can't import it, and the compiler gives the `editor` library only to a package with `[editor]`. The host knows which plugin's code is running, and makes every call with `Editor::call_as` and that plugin's approved grants, so a plugin can't claim another's, and the grants are checked where they are now: by the core, before each call and where it takes effect. In the host table the two need nothing beyond the module, as a call's grants depend on the call, not on the function.
  On the Oxeon side, the `editor` library (Oxeon source, like `bevy`) has a JSON value type, its parser and printer, and a typed function per call (`editor::world::get(session, entity)`), each building a message and reading its response.
  *Why one function, with JSON:* the API's calls are already plain messages with one JSON form; values from a game are reflection's JSON of any type, which no fixed layout could hold; a new call at a later level needs core code only, not a new host function; and the module adds one entry point to review, not one per call.
- **When plugin code runs.** In the editor's frame, as a mod's runs in a game. A call blocks the plugin's code until it answers, which for a game is at the game's next frame (BRP answers between frames); panels refresh on events, not every frame, so calls stay few. A plugin's systems that call the editor take the core's resource mutably, so Bevy runs them one at a time and the core needs no lock. A plugin's command (registered with `command.register`, its handler a public function of the plugin) runs inside the core's `command.run`, with the core's state, as the plugin.
  *Why blocking:* a call that answers later needs a callback, which the events give for what changes; reads stay simple, and the messages allow an asynchronous form later without changing.
- **The machine stays out of reach.** Plugins are mods: refused the OS layer (files, sockets, processes, threads). The machine's grants (`fs`, `net`, `process`) come later, on top of this.

### Events

A plugin hears what changes in the editor through observers, as a mod hears a game's events: `app.add_observer(on_edit)` with `fn on_edit(e: On<editor::EditApplied>)`. Every plugin granted `read` hears every one, the plugin whose call caused it too: events carry no author.

- **Level 0's events**, named as commands are (`core.` for the core's): `core.session_attached`, `core.session_detached` and `core.session_lost` (a session's id); `core.selection_changed` (the session and its selected entities: the selection is the core's, set and read with `selection.set` and `selection.get`, so panels agree on it); `core.edit_applied` and `core.edit_reverted` (the log entry's number, a replay's steps included); and with the UI, `core.theme_changed`.
- **Ids, not values.** An event says what changed; the plugin reads it with a call. So an event needs the grant its read needs (`read` for all of level 0's), checked when a plugin's observer of it loads (`not_granted`), and the grants stay the calls'.
- **Delivered after the call, in order.** The core queues events while a call runs; the app triggers them in the editor's world once per frame, in order, before the plugins' systems run. An observer's own calls see the state after the call that caused the event, and the core is never re-entered from inside a call.
  *Why the game's mechanism:* observers of the host's events are already how mods are called back (`expose_event_to_mods`), with their limits; a callback registered by name would be a second way.
- Plugins talking to each other use their own events (`commands.trigger`), which every plugin declaring the same event hears; the core isn't involved.
- **Only the editor triggers them.** A plugin may observe the core's events but not trigger them (`expose_host_event_to_mods`), so no plugin can make another hear an edit that wasn't made.
- **Bounded.** At most 64 a frame are triggered, the rest waiting in order; the core keeps at most 1024 waiting and drops past that, the newest edit's first, so the sessions' events still arrive, and says how many first next frame (`core.events_dropped`): a flood can't grow the editor's memory or a frame's work, and a plugin knows to read the state again.
- **Observers don't make events.** While events are delivered, a plugin's call that would make one (a write to a game, attaching, detaching, also through a command it runs) is refused (`in_event`); reads go on. An edit in answer to an event is made from a system, a frame later.
  *Why:* an observer editing on each `core.edit_applied` (or two answering each other) would edit forever and grow the edit log without limit; a cap per frame would only slow that down. A system that edits each frame can still do it, as it could without events, but not by accident of two plugins listening.
- **Failing alone.** An observer that traps or runs out of fuel fails as a mod's system does; other plugins hear the same and later events, and the editor runs on.
- Built: the sessions', the edit log's and the theme's events ([editor/API.md](editor/API.md), "Events"); `core.selection_changed` comes with the selection. A plugin names them `editor::EditApplied` (the library re-exports the editor's event types, which the app gives as a game gives its events).

## Attaching to a game

- The game adds Bevy's remote protocol (BRP, `bevy_remote`) and a small companion plugin of ours. BRP ships with each Bevy version, so it always matches the game's Bevy. In Bevy 0.20 it offers queries, getting, inserting, removing and mutating components and resources (down to a field), spawning, despawning, reparenting, the type registry's schema, and watches that stream changes. It speaks JSON over HTTP, on `127.0.0.1:15702` by default.
- BRP sees only types registered for reflection (`#[reflect(Component)]`, `#[reflect(Resource)]`). That's Bevy's rule, and the editor's too: a type the game doesn't register can't be shown or edited.
- The editor and the game are separate processes. The game's Bevy version can differ from the editor's, and an editor crash leaves the game running. The editor speaks each supported Bevy version's BRP and scene format through a small adapter per version.
- **What the companion plugin adds**, because BRP lacks it:
  - a token, so only the editor that started or was given the game can connect (BRP has no authentication). BRP is plain HTTP on 127.0.0.1, which web pages in the user's browser can reach, so the token is mandatory, requests with a foreign `Host` or `Origin` header are rejected, and there is no fallback to BRP without the token;
  - access limits: lists of components and resources to hide, and a read-only mode, checked by the companion's own server before a request reaches BRP (read-only serves a list of reading methods; a request naming a hidden type is refused, and answers that list types leave hidden ones out);
  - the game's time per frame and BRP's share of it, read by the editor with one call (`session.timing`);
  - stable ids for entities (below).
- **The companion stays tiny**: the token, access limits, stable ids and timing. Everything else is editor-side, so each Bevy version costs one small crate.
- **Access to the game:** full by default; the user restricts it with the companion's limits.
- **Shipping:** both pieces are off in release builds by default, and listen only on localhost.
- For an Oxeon game run by `oxeon-game`, the runner adds both, so the game's own code holds none.

### Minimal interference, as rules

1. **Edits land at one point per frame.** BRP handles requests in one exclusive system, in its own schedule after `Last`: after all of the game's systems, before the next frame. Nothing the editor does runs in the middle of the game's systems.
2. **Copy only what's asked for.** BRP reads only the components a request names, and watches send only changes. Nothing copies the whole world each frame; the companion caps result sizes and the number of watches.
3. **Nothing in the game's data.** The world changes only through edits the user made. The editor adds no components to the game's entities and nothing that shows up in the game's queries of its own types or in its saves. BRP's own machinery (a few resources, and an entity per request handler) is the exception, and the editor hides it from its own views.
4. **The cost is shown.** The companion measures BRP's schedule each frame, and the editor shows it.
5. **Detaching stops the work.** Detaching ends every watch. The server stays, idle: one system that finds no requests.

## Identity

An edit has to name the same entity tomorrow as today, but an `Entity` id changes from run to run. So:

- entities that come from the editor's scene file carry a stable id, saved in the file. It's part of the game's data, present with or without the editor;
- entities the game's code spawns are live-only unless the code names them: they are known for the session only (by `Entity`, shown with their `Name` where they have one). For these, an edit can't be kept in the scene and can't be replayed across restarts, because nothing tells the editor which entity the next run means. Moving one into the scene file gives it a stable id (below).

## Live editing and the edit log

- **Data** (entities, component and resource values, assets) can be edited live in any game.
- **Behaviour** is live through Oxeon mods, for games that use `OxeonPlugin`. For Rust code, live editing is up to the game's own build; Rust hot patching may be looked at later.
- The edit log lives in the editor, not in the game. Before each write, the editor reads the old value, so every entry records what changed, from what, to what. The log can revert one edit or all of them ("revert all" is the game as built), replay them one at a time to find the one behind a bug (from all reverted, a step forward or back at a time, into this run of the game or the next one by stable id; an edit it can't make is skipped and listed, never dropped silently), and keep them. Entries name entities by their stable id where they have one.
- Some edits the game overwrites (physics, animation, its own systems). After the next frame the editor reads the value back and, if it differs, marks the edit "overwritten by the game" and offers to pause or disable the writing system. Such an entry is never shown as applied.
- Pause and step set Bevy's virtual time. They're resource edits underneath, but they stay out of the log: "revert all" shouldn't unpause the game.

## Phasing in

- **Kept data edits** are written into the game's scene file: Bevy's `.scn.ron` (`bevy_world_serialization` in Bevy 0.20), which the game loads at startup with Bevy's own loader (`DynamicWorldRoot`), so the game needs nothing of the editor's to read it. The editor writes the file itself, on its side: entities by stable id, components and resources sorted by type path, so diffs stay small. Asset handles are written by their asset path, as Bevy's own writer does. (Bevy's newer scene format, BSN, has no file format yet in 0.20.)
- **A kept edit to a resource** goes into the file's resources. Bevy's loader puts each over the game's own when the file loads, so the game's code still inserts its default first: the file's value holds from the frame the scene is loaded on. A resource needs no stable id, as a game has one of each type.
- **A kept edit to an entity the game's code spawns** can't go into the scene, because the code would still spawn the old one. The editor offers two ways: move the entity into the scene (the editor writes it there under a stable id, and the user removes the spawning code), or keep the edit live only. The next run doesn't match the file's entity to the code's: a merge would have the companion change the world as the file loads, so the game would need the editor to read its own scene file, and an entity would hold values from two places. Removing the code keeps the file plain Bevy and each entity in one place; what the file can't hold (components the game doesn't reflect, handles to assets the game made at run time, which no path names) the move lists, for the code to keep giving. Opening the spawning code at its line comes with opening code at all.
- **Kept behaviour**, for an Oxeon mod, means its source moving into the game: into `src/` for an Oxeon game, or compiled as a plain Bevy plugin with `oxeon-shim` for a Rust one.
- Code is written in the user's own editor. The editor opens a file at a line, and saving reloads it. The language server serves every editor that speaks LSP.

## Where it lives

In this repository, because it depends on Oxeon and on APIs that still change in most pull requests. Kept apart from the rest:

- `editor/` is its own Cargo workspace with its own `Cargo.lock`, like `playground/`, so the main workspace doesn't build windowing and rendering;
- its own CI job (`.github/workflows/editor.yml`), run only when `editor/` changes;
- the core in `editor/core` (no Bevy), the editor's Bevy app, which runs plugins and draws the UI, in `editor/app` (see "Running in the editor"), the protocol (no Bevy in it) in `editor/protocol`, the companion plugin in `editor/companion`, the examples in `editor/examples/`. The companion is in the editor's workspace, not the main one, because Bevy 0.20's remote protocol depends on Bevy's dev tools, and they on Bevy's audio, UI and picking (and ALSA on Linux): the main workspace would build all of that for every pull request. Games depend on the companion as on any crate.

It can move to its own repository once the API reaches level 1.

On the website: until the editor's first working step, only its roadmap milestone. Then a section of oxeon.dev, `oxeon.dev/editor/`, with its own landing page and the plugin API's docs, built and deployed with the rest of the site and linked to the language docs. `editor.oxeon.dev` can redirect there, and becomes its own site only if the editor moves to its own repository.

## What Oxeon needs first

Language and package work, which becomes roadmap items, in this order:

- events and callbacks in a host API (begun: mods' observers of the game's events, `On<E>` with `app.add_observer`, and of Bevy's lifecycle events, `On<Add<T>>`; mods triggering events, `commands.trigger`, the game's and their own, which mods declaring the same event share, so plugins can talk to each other);
- mods building UI through the bridge (Bevy UI components exposed to mods; nodes, text, colors, nesting, buttons heard through observers, and `Query::get`, also in helpers lent the query, are in);
- packages that depend on other packages, and plugins calling each other's code;
- grants for editor plugins, reusing the programs' `[sandbox]` (begun: the editor's own, `editor = [..]`, enforced by the core; the machine's come with plugins running in the editor).

The first thin step needs none of them: its core is Rust. The first plugin needs only events and callbacks, and commands. So the editor and language tracks unblock each other step by step, and neither waits for the other to finish.

## Not goals, for now

- A code editor inside the app (a small one could come later, as a plugin).
- A VS Code extension for the editor. The existing extension stays a language extension.
- Plugins in other languages.
- The browser.

## Open questions

- How stable BRP's schema output and the `.scn.ron` format are across Bevy versions, which decides how much each version's adapter must do.
- Rust hot patching for live behaviour edits in Rust games.
- Whether BRP's queries include disabled entities (Bevy's `Disabled`), and how the editor shows them.
