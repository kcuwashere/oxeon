# The editor's API, level 0: sessions, commands, reading and editing an entity

Status: the spec of the first building blocks, before their code; the UI and the theme are specified, not built. The rest of the API (keymaps, storage) gets a spec of its own before it is built. The design behind it is [EDITOR.md](../EDITOR.md).

This is API level 0: breaking changes are allowed, each with a migration note in the changelog. Level 1 is the first stable one.

## Conventions

These hold for every block, including the ones still to come.

- **Calls are messages.** Every call is a request and a response, both plain data with one JSON form. A plugin makes them as Oxeon function calls; the core, tests and (later, perhaps) other processes send the same messages. Nothing in a message is a live object, a closure or a pointer: functions are named, entities and sessions are ids.
- **Names.** A command (and later an event) is named `namespace.name`. Both parts are lowercase ASCII letters, digits and `_`, starting with a letter. The namespace is the plugin's package name; `core` is the core's. A plugin can register names only in its own namespace, so two plugins never clash and every name says where it comes from.
- **Calls** are named after their block: `session.attach`, `command.run`, `world.get`. Only the core defines calls.
- **Errors** are `{ "code": "...", "message": "..." }`. Codes are strings, listed below for each call, and stable: a plugin can match on them. The message is for people and may change. Two codes can come from any call: `bad_call`, a message that isn't a call or whose fields don't fit it, and `bad_argument`, a field the call can't use (an address that isn't `host:port`, an entity that isn't one); a call that works on a game can also give `game_error`, an error from the game the call has no code of its own for (the message names the BRP method and the game's message). A call a plugin makes can also give `not_granted` (see "Grants").
- **Values from the game** are the JSON that Bevy's reflection serializer writes, keyed by full type path (`bevy_transform::components::transform::Transform`). At level 0 the editor passes them through unchanged.
- **Optional fields** may be left out of a request. A response may gain fields at the same level; plugins ignore fields they don't know.

## Sessions

A session is one attached game.

```text
SessionId = u32                          // given by the editor; never reused in one run of it
Session   = { id: SessionId, address: string, bevy: string, read_only: bool, state: "attached" | "lost", scene?: string }
```

| Call | Request | Response | Errors |
|---|---|---|---|
| `session.attach` | `{ address, token }` | `Session` | `refused` (wrong token, or another program on the port; or the game's clock is off), `not_the_game`, `unreachable`, `not_local`, `incompatible`, `bad_argument`, `plugin_port` |
| `session.detach` | `{ session }` | `{}` | `no_session` |
| `session.list` | `{}` | `[Session]`, oldest first | |
| `session.scene` | `{ session, path }` | `Session` | `no_session` |

- `address` is `host:port`. At level 0 the host must be a loopback address, `127.0.0.1`, `[::1]` or `localhost` (which is `127.0.0.1`), as the companion takes no other `Host`; any other host is `not_local`, and an address that isn't `host:port` is `bad_argument`. The companion listens on IPv4 only for now, so `[::1]` is `unreachable`.
- `token` is the game's editor token (see "The companion"). Attaching checks it with one request, which also reports the game's Bevy version (`bevy`, as `0.20`); a version the editor has no adapter for is `incompatible`. A token is 1 to 256 printable ASCII characters without spaces (the companion's random ones are hex); any other is `bad_argument`, before anything connects, as the token keys the requests' signatures ("The companion"; it is never sent). A server on the port that isn't the companion is `incompatible` (or `unreachable` if it doesn't answer HTTP), and nothing it answered is in the message: the caller may be a plugin, which has no network of its own.
- An answer that isn't signed with the token for its request, its status included, is `not_the_game`, and nothing of it is read: another program holds the port, one started before the game or after it ended (a program a plugin's `process` grant runs, say). It learnt nothing from the request (the token isn't in it) and can't answer as the game. A session that gets such an answer becomes `lost` (the call is `not_the_game`, the calls after it `lost`), a refusal (`401`) or another status too. In `session.attach` an unsigned refusal is `refused`, as the game's refusal of a wrong token can't be signed with the token the editor has: its message says another program may hold the port; another unsigned status is `incompatible`. The game's signed refusal (the token right, the clocks more than 60 s apart, or too many requests) is `refused`, and leaves a session attached.
- A port a plugin granted `net` listens on (at any address, IPv4 or IPv6) is `plugin_port`, before anything connects: the plugin would get the editor's requests. From the start of an attach until its session is detached, no plugin listens on its port (the plugin's `bind` is `PermissionDenied`), whenever it asks.
- A session becomes `lost` when the game stops answering: no connection, or no answer within 10 s. The 10 s are for the user's whole command or call, however many requests it makes (`world.entities` may make several), so a game answering each slowly holds the window at most that long per command (`Editor::set_command_time`). It stays listed until detached, so its id is never reused by a plugin by mistake.
- `read_only` is the game's access limit (see "The companion"): a read-only game refuses every call that would change it, with `read_only`.
- Detaching leaves the game running and changes nothing in it.
- `scene` is the game's scene file, where kept edits go (see "Keeping edits"). The editor's user names it with `session.scene`, as a path on this machine (relative paths are the editor's); the game never does, so a game can't make the editor write anywhere. The name ends in `.scn.ron` or `.scn` (the extensions Bevy's scene loader takes), or it is `bad_argument`. Naming it reads nothing yet.
- Every call that works on a game takes the `session` explicitly. Only the command line has a "current" session: the one attached last that is still attached.
- **In the `editor` library**: `editor::session::attach(address, token)`, `editor::session::detach(session)`, `editor::session::list()`, `editor::session::scene(session, path)`.

## Reading an entity

```text
EntityRef  = { entity: u64 } | { id: string }
EntityData = { entity: u64, display: string, id?: string, components: { <type path>: <value> }, skipped: { <type path>: string } }
```

- `{ entity }` is Bevy's `Entity` as BRP sends it (`Entity::to_bits`). It names an entity for this session only: the next run of the game may give it to another.
- `{ id }` is a stable id: the value of the companion's `StableId` component, which the editor's scene file gives the entities it owns (until it exists, the game gives them, as `editor/dodge` does). It names the same entity in every run.
- `StableId`'s type path is `oxeon_editor_companion::StableId` for every Bevy version (scene files keep it). It is the type's Rust path on purpose: BRP lists an entity's components by Rust type name and reads them by type path, so a type whose two differ can be listed but not read.

| Call | Request | Response | Errors |
|---|---|---|---|
| `world.get` | `{ session, entity: EntityRef, components?: [type path] }` | `EntityData` | `no_session`, `lost`, `no_entity`, `ambiguous_id`, `hidden`, `game_error` |

- Without `components`, every component of the entity is read. A component the game didn't register for reflection, or one that can't be serialized, is listed in `skipped` with the reason; it never fails the call.
- A component the game hides (see "The companion") is never listed: reading every component leaves it out, as if the entity didn't have it. Naming it is `hidden`, and nothing is read.
- `ambiguous_id` means two entities carry the same stable id (the game spawned a copy); the message names both.
- `display` is the entity as Bevy displays it (`12v0`), as `world.entities`' rows have it, so a plugin shows it without decoding `entity`.
- A read sees the world between two frames: after all of the game's systems, before the next frame.
- **In the `editor` library**: `editor::world::get(session, entity)` (`entity` as `Entity::to_bits`, every component). The typed functions name entities by their bits; a stable id (`{ id }`) or `components` goes through `editor::call`.

## Listing entities

```text
Entities = { rows: [EntityRow], truncated: u64 }
EntityRow = { entity: u64, display: string, id?: string, name?: string, parent?: u64 }
```

| Call | Request | Response | Errors |
|---|---|---|---|
| `world.entities` | `{ session, offset?, limit? }` | `Entities`, a page of rows by index | `no_session`, `lost`, `game_error` |

- Every entity of the game, each with what a hierarchy shows: its stable id (`id`), its `Name` (`name`, Bevy's `bevy_ecs::name::Name`) and its parent (`parent`, the entity its `ChildOf` names, as `Entity::to_bits`). `display` is the entity as Bevy displays it and the command line takes it (`12v0`): how an entity's bits hold its index differs between Bevy versions, which the core's adapter knows, so a plugin shows `display` and never decodes `entity`. A field the entity doesn't have is left out. Rows are in the order of the entities' index, as Bevy displays them (`0v0`, `1v0`, `2v3`, ...), mostly the order they were spawned; a parent's children are the rows naming it, in that order.
  *Why one call for all three:* a hierarchy needs every entity and its parent to draw the tree, and one BRP query gives them in one frame of the game's, so the tree is never half old. The exceptions: a game that hides one of the three types (below) is asked for each of them in a query of its own, and a game that refuses the `IsResource` filter is asked again without it; those queries may land in different frames, so a row's name or parent may be a frame older or newer than the list of entities (an entity spawned or despawned between them shows without them, or not at all).
- **Bevy's own entities.** Bevy 0.20 keeps its resources as entities (`IsResource`); they're left out (in a game that registers `IsResource` for reflection, as Bevy's default plugins do), as they're no part of the game's world (`world.get_resource` reads them). Bevy's BRP ignores a type it doesn't register in a filter; one that refuses it instead (a `game_error`) is asked again without `IsResource`, keeping the companion's marker (below), and its resources are listed; only a game that refuses the marker too (an older companion's) is asked without a filter. Its observers and registered systems (one-shot systems, BRP's methods among them) are entities too, and are left out as well: their own markers (`Observer`, `SystemIdMarker`) aren't `Reflect`, so BRP can't filter by them, and the companion marks each of them with its `Internal` instead (see "The companion"), which the filter names. A game like `editor/dodge` has about 140 of them beside its own 8 entities. A game whose companion predates the marker lists them.
- A type the game hides (see "The companion") is left out of every row, as if no entity had it; the call doesn't fail. A game that hides `ChildOf` shows a flat list; one that hides `Name`, ids and entities only.
- It needs `read`, as `world.get`.
- **In pages.** The answer is a page of the rows: from row `offset` (default 0), at most `limit` (default and at most 500, `MAX_PAGE`; more is taken as 500, 0 gives no rows). `truncated` counts the entities after the page: 0 on the last one, so a plugin reads the next page at `offset + rows.len()` until `truncated` is 0, and an empty page (`limit: 0`, or an `offset` at or past the end) still says how many come after `offset`. Each call reads the game again, so pages read in different frames may disagree (an entity spawned between them shifts the rest by one); a plugin that needs one frame's list reads the pages in one system. Each page costs a whole read of the game's list (up to 10,000 rows), sliced afterwards: reading many pages spends the frame's calls and time. The editor reads at most 10,000 rows (`MAX_ENTITY_ROWS`), the lowest indices; entities past them are only counted in `truncated`, as the UI's rule on lists asks.
  *Why pages:* a plugin pays fuel for each row it parses (the `editor` library's JSON, about 12,000 fuel a row), and a call gets 10 million: some 800 rows fit, so one answer of 10,000 couldn't be read. A page of 500 takes about 6 million, leaving the rest of the call to use them. Pages and not a cheaper parser, as a parser's cost still grows with the list, and a page bounds it whatever the game.
- **In the `editor` library**: `editor::world::entities(session)` gives the first page, `editor::world::entities_page(session, offset, limit)` any; `editor::session::list()` (`session.list`) finds the session.
- **The hierarchy panel** built on it is an example plugin (`editor/examples/hierarchy`, [EDITOR.md](../EDITOR.md), "Running in the editor"): the tree of the newest attached session's entities, each under its parent; a row pressed selects its entity ("The selection").

## The selection

What the user works on: entities of one session, which panels follow (the inspector shows the first).

```text
Selection = { session?: SessionId, entities: [u64], truncated: u64 }
```

| Call | Request | Response | Errors |
|---|---|---|---|
| `selection.set` | `{ session, entities: [u64] }` | `Selection`, its first page | `no_session`, `bad_argument`, `in_event` |
| `selection.get` | `{ offset?, limit? }` | `Selection`, a page of `entities` | |

- `entities` are `Entity::to_bits`, as `world.entities`' rows give them, so a plugin compares a row with the selection as it is. In the order given, the first being the one a panel showing one entity shows; an entity given twice is kept once, the first time. `entities: []` selects nothing, and the answer leaves `session` out.
- **The editor's state, not the game's.** Setting the selection sends nothing to the game, so an entity selected may be gone, or go on the game's next frame: reading it is `no_entity`, which a panel shows as such.
  *Why not check:* a check would cost a request to the game on every click, and would be stale a frame later all the same.
- **At most 10,000 entities** (`MAX_SELECTION`, as many as `world.entities` lists); more is `bad_argument`, counted as given, before an entity given twice is dropped. The answers give them in pages as `world.entities` does (`offset`, `limit`, `truncated`); `selection.set`'s, the first. In the `editor` library, `editor::selection::get()` (the first page) and `editor::selection::get_page(offset, limit)`.
- **Changing it** queues `core.selection_changed` (see "Events"); setting the selection it already is queues nothing. Detaching the selection's session selects nothing, with the event; a lost session keeps its selection (reading it is `lost`).
- It needs `read`, as both name a game's entities. From an observer of the editor's events, a `selection.set` that would change it is refused with `in_event`, as it makes an event; a plugin selecting in answer to an event does it from a system.
- **On the command line**, `:select <entity>*` selects entities of the current session (`12v0`, or `#id`, which the game is asked for, as `:get` does); none selects nothing.
- **In the `editor` library**: `editor::selection::get()`, `editor::selection::set(session, entities)` (`entities` a `Vec<u64>`), and the event `editor::SelectionChanged`.
- **The hierarchy panel** sets it: pressing an entity's row selects that entity, and the selected rows show it.
- **The duplicate tool** built on it and `world.spawn` is an example plugin (`editor/examples/duplicate`, [EDITOR.md](../EDITOR.md), "Running in the editor"): `:duplicate` copies each selected entity and selects the copies.
- **The inspector panel** built on it is an example plugin (`editor/examples/inspector`, [EDITOR.md](../EDITOR.md), "Running in the editor"): the first selected entity's components and their values, each number with `-` and `+` buttons that write it a step away with `world.set` (so it needs `edit`, and the edit log undoes it).

## Reading a resource

```text
ResourceData = { resource: string, value: <value> }
```

| Call | Request | Response | Errors |
|---|---|---|---|
| `world.get_resource` | `{ session, resource: type path }` | `ResourceData` | `no_session`, `lost`, `no_resource`, `hidden`, `game_error` |

- `resource` is the resource's full type path; `value` is in the same JSON as a component's. A resource the game doesn't have, or didn't register for reflection, is `no_resource`; a hidden one, `hidden`.
- **In the `editor` library**: `editor::world::get_resource(session, resource)`.

## The game's time per frame

```text
Timing = { frames: u64, frame_us: u64, remote_us: u64, frame_total_us: u64, remote_total_us: u64 }
```

| Call | Request | Response | Errors |
|---|---|---|---|
| `session.timing` | `{ session }` | `Timing` | `no_session`, `lost`, `game_error` |

- One call reads it all; the editor asks as often as it shows it.
- `frame_us` is the last whole frame's wall-clock time, in microseconds: from the start of BRP's schedule in one frame to its start in the next. `remote_us` is the part of it BRP's schedule took (the editor's requests and BRP's own cleanup): the editor's cost to the game. The game's own time is the difference.
- `frames` counts the frames measured; `frame_total_us` and `remote_total_us` add up their times. Two reads give the averages between them (`(total₂ − total₁) / (frames₂ − frames₁)`), with no state kept in the game for any reader. Before the first whole frame, every field is 0.
- The call is answered between two frames like any other, so it describes the frame before the one it ran in.
- **In the `editor` library**: `editor::session::timing(session)`.

## Editing the world: the edit log

Every change the editor makes to a game's world goes through one of two calls, `world.set` (a value) and `world.spawn` (an entity), and is recorded in the edit log. The log lives in the editor, not in the game: the game gains nothing for it.

```text
LogEntry = { n: u32, kind: "set" | "spawn", session: SessionId, entity?: u64, id?: string, component?: string, resource?: string, field?: string,
             old: <value>, new: <value>, state: "applied" | "overwritten" | "reverted" | "unverified",
             warning?: string, kept?: bool }
```

| Call | Request | Response | Errors |
|---|---|---|---|
| `world.set` | `{ session, entity: EntityRef, component: type path, field?: string, value }` or `{ session, resource: type path, field?: string, value }` | `LogEntry` | `no_session`, `lost`, `read_only`, `no_entity`, `ambiguous_id`, `hidden`, `no_component`, `no_resource`, `no_field`, `bad_argument`, `game_error` |
| `world.spawn` | `{ session, components: { type path: value, ... } }` | `LogEntry` (`kind: "spawn"`) | `no_session`, `lost`, `read_only`, `hidden`, `bad_argument`, `replaying` |
| `log.list` | `{ offset?, limit? }` | `{ entries: [LogEntry], truncated: u64 }`, a page, oldest first | |
| `log.revert` | `{ n }` | `LogEntry` | `no_edit`, `later_edit`, `has_children`, `overwritten`, `reverted`, and `world.set`'s |
| `log.revert_all` | `{}` | `[LogEntry]`, the entries it changed, newest first | |

- `world.set` writes one component of one entity, or one resource (`resource` in place of `entity` and `component`; a call with both, or neither, is `bad_call`): the whole value, or one `field` of it. A resource's edit is an entry like a component's, with `resource` in place of `entity`, `id` and `component`; everything below holds for it, with "the resource" for "the entity's component" (a resource the game removed since counts as overwritten), and a resource needs no stable id: every run of the game has the one resource of its type. A resource the game doesn't have is `no_resource`. An entity without the component (or with one the game can't serialize) is `no_component`; a field the value doesn't have, `no_field`. `field` is a path into the component's value as `world.get` shows it: keys and array indices separated by `.` (`translation.1` is a `Transform`'s y). Values are in the same JSON as `world.get`'s.
- Before writing, the editor reads the component, and the entry records the old value and the new one, at `field` (or whole). The write itself is only the edited field (BRP's `world.mutate_components` at the field's path), so a field the game changes between the read and the write is not undone; the whole value is read for the log alone.
- An immutable component (or resource) can't be changed in place: `world.set` of one, as `ChildOf` in Bevy 0.20, is refused with `bad_argument` naming the type as immutable, nothing written or logged (the companion refuses it, below; Bevy's reflection would panic the game). To move an entity to another parent, spawn a copy with the new `ChildOf` (`world.spawn`).
- `n` numbers the entries from 1, never reused in one run of the editor. Entries name the entity by its bits and, where it has one, its stable id; entries of a session that is detached stay listed.
- **Overwritten by the game.** After writing, the editor waits for the game's next whole frame (it reads `session.timing` until `frames` grows) and reads the value back. If it isn't the new value (or the entity or the component is gone), the game's own systems wrote over it, and the entry is `overwritten`, never `applied`. The entry is recorded as soon as the write is done, so an edit stays in the log even if the game is lost before the check. If the game stops before the check can finish, the write stands and the entry is `unverified`, with a `warning` saying why (the call still returns the entry); an `unverified` entry can be reverted like an `applied` one. Numbers compare as numbers (`100` is `100.0`). Most of a game's numbers are `f32`, so a value that survives a trip through `f32` (the game's echo) matches what was written when both are the same `f32`: `0.1` matches `0.10000000149011612`. When neither side survives the trip (an `f64` field), or an integer `f32` can't hold meets a fraction, they must be exactly equal: `f64` drift is a change.
- **Reverting** an `applied` (or `unverified`) entry writes its old value back at the same `field`, and the entry is `reverted`. Reverting is not itself an entry. Two checks come first:
  - a later `applied` entry of the same entity and component must be reverted before it (the call fails with `later_edit`, naming it), so that edits undo in order;
  - the value must still be the entry's new value. If it isn't (or the entity or the component is gone), the game changed it since: nothing is written, the entry becomes `overwritten`, and the call fails with `overwritten`.
- An `overwritten` entry isn't in the game any more, so reverting it writes nothing and fails with `overwritten`; a `reverted` one fails with `reverted`; a number no entry has, with `no_edit`.
- `log.revert_all` reverts every `applied` entry, newest first, so the game is back as built. An entry it finds changed is marked `overwritten` and left; the call fails only for an error of the game's or the session's, or a spawn whose entity has children (`has_children`, below), and then the error's `data` is `{ "reverted": [LogEntry] }`: what it reverted before it.
- **Spawning.** `world.spawn` spawns one entity with the components given, by full type path, in the JSON `world.get` reads them in (BRP's `world.spawn_entity`), so a plugin copies an entity by reading it with `world.get` and spawning what it read. Its entry has `kind: "spawn"`, `entity` (the entity spawned), the components as `new` and `old` null, and no `id`, `component`, `resource` or `field`; a `world.set` entry has `kind: "set"`. A `ChildOf` spawns the entity as a child of that parent (a copy of a child is its sibling); nothing spawns an entity's children. Refused with `bad_argument`, nothing spawned or logged: no components; the companion's `StableId` (it names one entity: `scene.move` gives a spawned entity one) or `Internal`; Bevy's `IsResource`; `Children` (it would take the entities it lists from their parent, and reverting the copy would despawn them); `Window` and `PrimaryWindow` (one would open a window of the operating system's, the other break the game's queries of its one primary window); `Disabled` (it would hide the entity from `world.entities`, other plugins and the game's queries); and a component the game can't make (a type it doesn't register, a value that isn't the type's), with the game's message. A type the game hides is `hidden`. After spawning, the editor waits for the game's next frame as for `world.set`: an entity the game despawned meanwhile makes the entry `overwritten`. Its components are the game's from then on, so reverting checks only that the entity is still there and has nothing linked to it: it despawns the entity (the companion's `oxeon.despawn_unlinked`, below) and the entry is `reverted`; an entity the game despawned since makes it `overwritten`. An entity with children (the game's, or another spawn's with `ChildOf` naming it), or with entities of any other relationship that despawns with its target (Bevy's `linked_spawn`, the game's own too, also one the editor can't see), is refused with `has_children`, nothing despawned: despawning it would take them along, and they may be the game's. Revert the spawns of the children, or let the game move them, first. A later live entry of the same entity (a `world.set` of the copy) must be reverted first (`later_edit`). A spawn is live only: `log.keep` refuses it with `no_stable_id`. Replayed, a spawn spawns its entity again with the same components: a new entity, which the entry names from then on, and so do the later entries of the old one in the same game; a spawn of another session needs no stable id. The limits are `world.set`'s: the request's size (the companion reads 1 MiB at most) and the time a call waits for the game.
- A read-only session refuses `world.set` (and reverting) with `read_only`, before anything is read or written. The companion refuses every write of a read-only game as well.
- Pause and step (to come) set Bevy's virtual time. They are resource writes underneath but stay out of the log: "revert all" shouldn't unpause the game.
- The log is in memory: it ends with the editor. An edit outlives it only kept, in the scene file (below).
- **In the `editor` library**: `editor::world::set(session, entity, component, field, value)` (`entity` as `Entity::to_bits`, `component` a full type path, `field` an `Option<&str>`, `value` a `Json`) gives the entry, and `editor::world::set_resource(session, resource, field, value)` a resource's; `editor::world::spawn(session, components)` (`components` a `Json` object) spawns and gives the entity's bits (`Entity::to_bits`: an entity of the game's, not the editor's); `editor::log::list()` (the first page of 500) and `editor::log::list_page(offset, limit)` (paged as `world.entities` is, "Listing entities"), `editor::log::revert(n)`, `editor::log::revert_all()`.

## Replaying the log, one edit at a time

To find the edit behind a bug, the log's edits are replayed into the game one at a time: all reverted first, then applied again in order, a step forward or back at a time, until the bug shows.

```text
Replay  = { session: SessionId, edits: [u32], at: u32, current?: LogEntry, skipped: [Skipped] }
Skipped = { n: u32, code: string, message: string }
```

| Call | Request | Response | Errors |
|---|---|---|---|
| `log.replay` | `{ session }` | `Replay`, with `at` 0 | `replaying`, `no_session`, `lost`, `read_only`, `game_error` |
| `log.step` | `{}` | `Replay` | `no_replay`, `at_end`, `no_session`, `lost`, `read_only` |
| `log.back` | `{}` | `Replay` | `no_replay`, `at_start`, `later_edit`, `has_children`, `no_session`, `lost`, `read_only`, `game_error` |
| `log.replay_state` | `{}` | `Replay`, or `null` when none runs | |
| `log.replay_end` | `{}` | `Replay`, as it ended | `no_replay` |

- **Starting.** `log.replay` takes the log's live entries (`applied` or `unverified`), oldest first, as the replay's `edits`, and reverts the ones of `session`'s game, newest first, as `log.revert_all` does: the replay starts from the game as built. Entries already `overwritten` or `reverted` aren't in the game, so they aren't replayed. If an error of the game's or the session's stops the start, no replay runs, and the error's `data` is `{ "reverted": [LogEntry] }`.
- **`edits[..at]` are applied**, the rest reverted; `current` is the last one applied, the edit the game is at. Every call returns the whole `Replay`, so the command line always shows where it is.
- **`log.step`** applies the next edit: it reads the value at the entry's field, writes the entry's `new` value, and checks it after the next frame as `world.set` does (it may become `overwritten` and still be the current edit). The entry's `old` becomes the value it replaced, so stepping back writes that. **`log.back`** reverts the current edit, as `log.revert` does.
- **Skipped, never silently.** An edit the replay can't make is left out of `edits` and listed in `skipped`, with the error it met, and the replay goes on: at the start, one the game changed since (`overwritten`); on a step, one whose entity or component is gone or can't be written here (`no_entity`, `ambiguous_id`, `no_component`, `no_resource`, `no_field`, `hidden`, `game_error`), after which the step applies the next edit; on a step back, one the game changed since (`overwritten`, the entry marked so). A step that skips every edit left returns the replay at its end. Errors of the session (`lost`, `no_session`) stop the call and change nothing in the replay.
- **Into the next run of the game.** A resource's entries of another session are replayed into `session`'s resource of the same type. Entries of another session (the game ran again and was attached anew, or another game) are replayed by stable id: the entity with the entry's id in `session`'s game. Their own game isn't changed: nothing is reverted there. An entry of another session whose entity has no stable id is live only: nothing names it in this run, so it's skipped with `no_stable_id`. A replayed entry becomes `session`'s, with its entity there.
- **A replay runs alone in its game.** While it runs, `world.set`, `world.spawn`, `log.revert` and `log.revert_all` of its session's game are refused with `replaying` (`log.revert_all` everywhere), and so is a second `log.replay`: the game changes by the replay's steps only, so its edits undo in order. `log.keep` is allowed.
- **Ending** leaves the game as it is, `edits[..at]` applied: step to the end first to have every edit back. The entries keep their states, so `log.revert` and `log.revert_all` work on them as before.
- **In the `editor` library**: `editor::log::replay(session)`, `editor::log::step()`, `editor::log::back()`, `editor::log::replay_state()` (`Json::Null` when none runs) and `editor::log::replay_end()`.

## Keeping edits: the scene file

An edit is live: the game loses it when it stops. Keeping one writes it into the game's scene file, which the game loads at its start, so the next run starts with it. The file is Bevy's own `.scn.ron` (in Bevy 0.20, `bevy_world_serialization`'s `DynamicWorld`, which a game loads with `DynamicWorldRoot`): the game needs nothing of the editor's to read it, and the editor is not needed to run it.

| Call | Request | Response | Errors |
|---|---|---|---|
| `log.keep` | `{ n }` | `LogEntry`, with `kept: true` | `no_edit`, `overwritten`, `reverted`, `no_stable_id`, `no_scene`, `not_in_scene`, `scene_error`, `no_field`, `no_session`, `lost`, `game_error` |
| `scene.move` | `{ session, entity, id? }` | `Moved` | `no_stable_id`, `ambiguous_id`, `in_scene`, `no_scene`, `scene_error`, `read_only`, `no_entity`, `no_session`, `lost`, `game_error` |

```text
Moved = { session: SessionId, entity: u64, id: string, number: u64, components: [string], left: { "<type path>": string } }
```

- A resource's edit is kept in the file's `resources`, by its type path: every resource the file holds is put over the game's own when Bevy loads it (after the game's code inserted its own, a few frames after the start while the file loads; resources come after the file's entities). A resource the file doesn't have gets the whole value the game holds now, as below for a component.
- Only an entity of the scene file can have an edit kept: one the file gives a stable id (its `StableId` component), found in the file by the entry's id. An entity without a stable id is the game's code's, and nothing names it in the next run: its edits are live only (`no_stable_id`). An entity with a stable id the file doesn't have (`not_in_scene`) is spawned by the game's code too, which names it: writing it into the file would make the next run spawn it twice. Such an entity is moved into the scene first (`scene.move`, below); then its edits can be kept.
- What is written is the entry's new value at its field, into the component's value as the file holds it: a field the game changed live is not written with it. An entity of the file without the component gets the whole value the game holds now. The edit's state in the game doesn't matter beyond `applied` or `unverified`: an `overwritten` or `reverted` entry is refused with its state's code.
- Keeping is editor-side: the editor reads the file, changes the one component and writes it back whole (to a new file, renamed over the old one). It needs the session still attached: the game translates the component's value between `world.get`'s JSON and the file's RON (the companion's `oxeon.to_ron` and `oxeon.from_ron`, below), because the RON keeps what the JSON loses (a tuple from a list, a struct from a map, `None` from a unit) and a type with its own serialization (`Vec3`) is known only to the game's Bevy.
- The file is written as Bevy writes one (read from `bevy_world_serialization` 0.20: its builder keeps entities in a map by `Entity`, so they come out by their number, and components are sorted by type path): two-space indents, entities by their number in the file, each entity's components by type path, resources by type path (Bevy orders resources by registration, which the file doesn't hold, so a file written by Bevy may have its resources reordered by the first kept edit). The file is not reordered otherwise: entities keep their numbers and places. Comments between entries are not kept. The component an edit is kept in is written again whole, by the game's Bevy: its other fields are re-formatted (`1` becomes `1.0`) and comments inside it are lost; every other component is copied as it was. Keeping the same edit twice writes the same bytes.
- The write goes to a new file of its own name in the same folder (`<name>.oxeon-editor-<pid>-<n>.tmp`), renamed over the scene file, so two writes never use each other's file and a failed one leaves the old file. The new file has the old one's permissions from its creation (without setuid, setgid or sticky bits), so a private scene file is never readable by others. A scene file that is a symbolic link is replaced by a regular file: the link goes, the file it pointed to is left as it was.
- Reverting a kept entry changes the game only: the value stays in the file until another kept edit replaces it. A kept entry is still `applied`, and can be kept again.
- `scene_error` is a file that can't be read, isn't a scene file or can't be written; the message says which, and where. Nothing is written then. Only a regular file of at most 64 MiB is read (a device or a FIFO is refused before it is opened).
- **Asset handles** are kept by their asset path, as Bevy's own scene writer keeps them: a sprite's image the game loaded from `ship.png` is written `image: Path("ship.png")`, and the next run's loader loads it from there (a handle by a constant id is written `Uuid("...")`, as Bevy writes it). A handle to an asset the game made at run time has no path, and no file can name it: its component can't be written. `log.keep` refuses it (`game_error`, saying so), `scene.move` lists it in `left` with that reason, rather than writing the default handle in its place as Bevy's writer does. `world.get` reads a handle as its reference (`{ "Path": "ship.png" }`), so the other fields of a component holding one can be edited and kept; the handle itself can't be set yet. The translation takes only handles to assets the game has: it starts no load (a path the game hasn't loaded is a `game_error`).

### Moving an entity into the scene file

`scene.move` makes an entity the game's code spawns one of the scene file's: the editor writes it into the file under a stable id, and the user removes the code that spawns it. From the next run on, the file spawns it, and its edits can be kept.

- **The stable id** is `id`, or the one the game's code gave the entity (its `StableId`). An entity with neither is refused with `no_stable_id`; one whose code gave it another id than `id`, with `bad_argument` (the code's id names it in every run, so it moves with that one). An `id` another entity of the game has is `ambiguous_id`; one the file has already, `in_scene` (the entity, or another one, was moved before).
- **What is written** is a new entity at the end of the file, numbered one past the file's last, with every component of the entity the game can translate to RON (`oxeon.to_ron`), its live values included, and its `StableId`. The rest are listed in `left`, with the reason: components the game doesn't register for reflection (a game's private markers, often), values holding a handle to an asset the game made at run time (no asset path names it), components hidden by the game's access limits (not listed: the editor doesn't see them), and Bevy's hierarchy (`ChildOf`, `Children`), as the file doesn't have the other entities. The game's code has to keep giving what is left, to the entity with the stable id; or the entity is moved without it. Components Bevy computes from others are left out too (`GlobalTransform`, `TransformTreeChanged`, `InheritedVisibility`, `ViewVisibility`): each is required by one the file holds, so the loader adds it back, and the game computes its value.
- **In the game,** the entity gets its `StableId` too, if it had none, so it's found by `#id` at once; the log's entries of the entity in this session name it by the id from then on, so they can be kept and replayed into the next run. Nothing else changes in the game. This is the editor's one write to the game outside `world.set`, and it isn't logged: the id is what the file now holds, and reverting the log doesn't take the entity out of the file.
- **Then the user removes the code that spawns the entity.** Until they do, the next run has two: the code's and the file's. The editor doesn't merge them: a merge (the file's entity matched to the code's by stable id at load, its components put over the code's) would need the companion to change the world as the file loads, so a game would need the editor's code to read its own scene file, and the merged entity would hold values from two places. Removing the code keeps the file plain Bevy and the entity in one place. Where the code gave the entity its stable id, the next run's two copies show as `ambiguous_id` on `#id`.
- The file is written as by `log.keep` (above): the same order, the same new file renamed over the old one; nothing is written when the call fails, and if the game refuses the id after the file is written, the call fails with the file written (`game_error`).
- **In the `editor` library**: `editor::scene::move_entity(session, entity, id)` (`entity` as `Entity::to_bits`, `id` an `Option<&str>`; `move` is a keyword) and `editor::log::keep(n)`.

## Commands and the command line

A command is a named action for people: typed on the command line, and later bound to keys. It calls the API like any plugin code.

```text
CommandSpec = { name: string, summary: string, args: [ArgSpec] }
ArgSpec     = { name: string, kind: "string" | "integer" | "entity" | "session", optional?: bool, many?: bool }
```

- Only the last argument may be `many`; `optional` ones come after the required ones.
- A command returns a JSON value (or an error). The command line shows it.

| Call | Request | Response | Errors |
|---|---|---|---|
| `command.register` | `{ spec: CommandSpec, handler: string }` | `{}` | `bad_name`, `taken`, `bad_handler`, `bad_call`, `too_many_commands`, `too_large`, `unavailable` |
| `command.list` | `{}` | `[CommandSpec]`, sorted by name | |
| `command.run` | `{ line: string }` | the command's value | `unknown_command`, `ambiguous_command`, `bad_argument`, `reentered`, `too_deep`, `command_failed`, `unavailable`, the command's own |
| `command.args` | `{}` | the running command's arguments, an array | `no_command` |
| `command.reply` | `{ value?: any, error?: { code, message } }` | `{}` | `no_command` |

- `handler` names a public function of the registering plugin's package that takes nothing and returns nothing (`pub fn greet()`); one it hasn't is `bad_handler`. Naming it, rather than passing it, keeps the message plain data. Only a plugin registers this way (the user's `command.register` is `bad_call`); the core's commands are registered from Rust.
- A plugin registers only in its own namespace, its package's name with `-` as `_`: a name alone (`greet`) is put in it, and another namespace, `core`'s included, is `bad_name`. So two plugins never share one, a plugin whose namespace an installed one has already (`foo_bar` beside `foo-bar`) is refused at install and at load (`namespace_taken`).
- `taken` is a name another plugin registered: the first registration stays. A plugin registering one of its own names again replaces it. When a plugin reloads, its commands go before its new version runs, which registers again those it still has.
- The handler runs as the plugin that registered it, whoever runs the command: its calls have that plugin's grants, and, run by another plugin, only what both have. It reads its arguments with `command.args` and gives the command's value with `command.reply` (the last one given; `null` without one), or its error with `command.reply`'s `error`. Both are for the handler while it runs (`no_command` otherwise).
- A handler that panics, or runs out of fuel or time, fails the command with `command_failed`, its message saying why; the plugin and the editor run on. A plugin that isn't loaded, or was stopped, is `unavailable`. Its Bevy commands aren't applied: it runs outside the world.
- **Limits.** A handler's calls count as its plugin's, within the plugin's 64 calls and 100 ms of calls a frame, and it runs on the plugin's fuel for the frame, as its systems do; run by another plugin, its time counts in the caller's too. A plugin's code can't run while it waits further up: a command running itself, or a chain of commands back to a plugin whose code is running, is refused with `reentered`; and at most 2 plugins' commands run one inside another (`too_deep`), as each holds its plugin's code and stack on the thread running them. A plugin registers at most 256 commands (`too_many_commands`), each spec at most 4 KiB as JSON (`too_large`). A command's arguments and its reply are at most 1 MiB each as JSON (`too_large`).

### The command line

```text
:core.get 12v0 Transform
:get #player
:attach 127.0.0.1:15702 "the token"
```

- A line is a command name and its arguments, separated by spaces. A leading `:` is allowed and ignored. An argument with spaces is quoted with `"`; inside quotes only `\"` and `\\` escape; any other backslash is literal, so a Windows path is typed as it is (`:scene "C:\games\level.scn.ron"`). A path ending in a backslash writes it twice (`"C:\dir\\"`), as `\"` would be a quote.
- A command can be named in full (`core.get`) or by its name alone (`get`) when only one namespace has a command of that name. When more than one does, the line fails with `ambiguous_command`, listing the full names. The core's commands keep their names alone: `get` is `core.get` whatever plugins add, so a plugin can't take a core command's name from the user.
- Argument kinds as typed:
  - `entity`: `12v0`, Bevy's own display of an `Entity` (index `v` generation), or `#player` for a stable id;
  - `session`: its number;
  - `integer`, `string`: as written.
- In a command that reads or writes components, a component is named by its full type path, or by the last part of it (`Transform`) when only one of the entity's components has that name.
- An error shows on the line, with its code; the editor never stops on a bad line.
- **Keys**, in the window: `:` starts a line, typed text goes in at the cursor, Left and Right move it a character, Home and End (Ctrl+A, Ctrl+E) to either end, Backspace takes the character before it back (and the line once it's empty), Delete the one at it, Ctrl+V (Cmd+V on macOS, Shift+Insert) pastes the clipboard's text at it (line breaks as spaces, other control characters dropped, within the line's 4 KB), Escape drops the line, Up and Down go through the lines run (the last 100, the cursor at the end), Enter runs it. The centre shows the line as typed, then the answer, its JSON a line at a time (at most 200 lines; a line counts the rest) or `error[code]: message`; a line longer than 1 KB is cut there, ending in `…`. Headless (`oxeon-editor --headless`; without a display; or when the window can't open, which it says on standard error), lines come from standard input, answers go to standard output and errors to standard error. Over SSH and in CI, pass `--headless`: on macOS and Windows the editor can't tell there's no display before trying.

### Level 0's core commands

| Command | Arguments | Does |
|---|---|---|
| `core.attach` | `address`, `token` | `session.attach`; the new session becomes the current one |
| `core.detach` | `session?` | `session.detach`, the current session by default |
| `core.sessions` | | `session.list` |
| `core.get` | `entity`, `component*` | `world.get` on the current session |
| `core.entities` | `session?` | `world.entities`, the current session by default |
| `core.select` | `entity*` | `selection.set` on the current session; none selects nothing |
| `core.resource` | `resource` | `world.get_resource` on the current session; `resource` is a full type path or the last part of one of the game's resources (`Speed`) |
| `core.set_resource` | `resource`, `value` | `world.set` of a resource on the current session; `resource` as for `core.resource`, with `.field` after it, if any (`Rules.lives`); `value` as for `core.set` |
| `core.set` | `entity`, `component`, `value` | `world.set` on the current session; `component` is a component's name with `.field` after it, if any (`Transform.translation.1`); `value` is JSON, or a string when it isn't JSON (`hello` is `"hello"`) |
| `core.log` | | `log.list` |
| `core.revert` | `n` | `log.revert` |
| `core.revert_all` | | `log.revert_all` |
| `core.keep` | `n` | `log.keep` |
| `core.move` | `entity`, `id?` | `scene.move` on the current session |
| `core.replay` | `session?` | `log.replay`, into the current session by default |
| `core.step` | | `log.step` |
| `core.back` | | `log.back` |
| `core.replay_end` | | `log.replay_end` |
| `core.scene` | `path` | `session.scene` on the current session |
| `core.timing` | `session?` | `session.timing`, the current session by default |
| `core.help` | `command?` | the command's spec, or every command's name and summary |
| `core.inspect`, `core.install`, `core.uninstall`, `core.plugins` | | see "Plugins" |
| `core.panels`, `core.hide`, `core.show` | `panel` for `hide` and `show` | see "UI" |

## Grants

A plugin's calls are checked against its grants: `editor = [..]` in its `Oxeon.toml`'s `[sandbox]` ([EDITOR.md](../EDITOR.md), "Grants"). The user's calls (the command line, the editor's own code) have every grant.

| Grant | Calls that need it |
|---|---|
| `read` | `session.list`, `session.timing`, `world.get`, `world.entities`, `world.get_resource`, `selection.get`, `selection.set`, `log.list`, `log.replay_state`; `log.keep` (with `scene`) |
| `edit` (gives `read`) | `world.set`, `world.spawn`, `log.revert`, `log.revert_all`, `log.replay`, `log.step`, `log.back`, `log.replay_end`; `scene.move` (with `scene`) |
| `sessions` | `session.attach`, `session.detach` |
| `scene` | `session.scene`, and with the above, `log.keep` and `scene.move` |
| `full` | every grant, now and at later levels |
| none | `command.list`, `command.run`, `command.register`, `command.args`, `command.reply`; the UI's and the theme's calls (`ui.*`, `theme.*`) |

- A call is checked before it starts, so a refused call changes nothing. It is checked again where it takes effect: each request to a game needs `read` for the methods a read-only game serves (see "Access limits") and `edit` for the rest, and the scene file needs `scene`. So a command has the grants of the plugin that runs it (`command.run` of `set` needs `edit`), and a core command needs its call's grants.
- A call made while another plugin's call runs (one plugin's command run by another) may do only what both plugins may.
- The refusal is `not_granted`; its message names the plugin, the grant, what needed it, and the line that asks for it (`editor = ["edit"]` in `[sandbox]`).
- A plugin has the grants the user approved when installing it, of those it still asks for (see "Plugins"); declaring a grant gives nothing by itself.
- In Rust, `Editor::plugin(name)` loads an installed plugin with its approved grants, and `Editor::call_as` (or `call_json_as`) makes a call as that plugin.

## Plugins

A plugin is a mod package (`kind = "mod"`) whose `Oxeon.toml` names the API level it's written for and asks for its grants:

```toml
[package]
name = "inspector"
version = "0.1.0"
kind = "mod"

[editor]
api = 0

[sandbox]
editor = ["read"]
```

The user installs it from the command line. These commands are the user's only: run by a plugin (`command.run`), whatever its grants, they're refused with `not_granted`.

| Command | Arguments | Does |
|---|---|---|
| `core.inspect` | `source` | What the plugin asks for: `{ name, source, version?, commit?, digest?, api, grants: [{ grant, allows }], machine?: [{ grant, allows, lists, warnings? }], pinned, install }`; installs nothing. `machine` is the machine's grants (`fs`, `net`, `process`), each with what it lists (`read data`, `connect example.com:443`, `git`); `warnings` what to know before approving it (a `listen` on every address, `0.0.0.0` or `::`, which other machines can reach; one on this machine's own, `localhost`, `*.localhost` or loopback, which every program on it and web pages in its browser can); `process`'s `allows` says a program run can run any code as the user. One it couldn't be given (a folder holding the editor's configuration folder, or another plugin; a folder with code to write; the editor's port to listen on) is refused here already, `grant_refused`. `digest` is a folder's, as `core.install` would record it. `pinned` is the source at what was read (a git source at its commit, `?rev=..`), and `install` the line installing it with every grant it asks for, a folder's with its `digest`: install that line, so a branch that moves, or a folder whose files (its `[sandbox]` lists too) change, in between changes nothing |
| `core.install` | `source`, `digest?`, `grant*` | Installs it with the grants named, each one it asks for (`edit` approves `read` too, as it gives it; `fs`, `net` or `process` approves that kind of the machine's grants whole): its entry in `Plugins.lock`, `{ name, source, version?, commit?, digest?, api, asked, grants, machine_asked?, machine?, replaced? }`, `machine_asked` what it lists of the machine and `machine` what was approved (`{ fs_read?, fs_write?, connect?, listen?, process? }`). Installing again replaces the entry: a git plugin is fetched again, and the grants named are the ones approved; `replaced` is the old entry's source when it was another. A folder given a `digest` (`sha256:..`, as `core.inspect`'s `install` line has it) is installed only if its files still have it, read before and after its `Oxeon.toml`; otherwise `changed`, and nothing is installed (a git source given one: `bad_argument`, `?rev=..` pins it) |
| `core.uninstall` | `plugin` | Removes the plugin: its entry leaves `Plugins.lock` and is the answer, and it stops running in the editor (below). A plugin not installed is `not_installed` |
| `core.plugins` | | The installed plugins' entries, by name; a folder plugin whose files aren't the ones installed has `changed: true` |

- `source` is a plugin's folder (kept as its absolute path; a relative one whose name starts with `git+` or `path+` is written with `./`) or a git repository, `git+<url>`, with `?branch=..`, `?tag=..` or `?rev=..` (the default branch without). A git plugin is fetched into the configuration folder's `git/`, and its entry records the commit installed.
- The configuration folder holds `Plugins.lock`: `--config <folder>` for `oxeon-editor`, by default `$OXEON_HOME/editor` (`~/.oxeon/editor`); `Editor::with_config` in Rust.
- A plugin approved `net` may speak TLS (`native_tls`, as programs do) over a connection it opened: TLS reaches nothing that connection doesn't, so it needs no grant of its own. Its certificates are always checked, for the name it gives, against Mozilla's roots and any it adds (`add_root_certificate`); asking not to (`danger_accept_invalid_certs`, `danger_accept_invalid_hostnames`) fails its `connect` with a message saying so, where a program's is let through as in Rust's `native-tls`. A plugin not approved `net` that names `native_tls` doesn't compile, as for `std::net`.
- A plugin's waits for a child (`wait`, `status`, `output`, reading its output or writing its input), on the network (connecting, a lookup, accepting, a socket's read or write, TCP's and UDP's, TLS's handshake, reads, writes and `shutdown`) and on its files (opening, reading, writing, listing a folder: a FIFO no one writes to, a slow disk) don't hold the editor's frame: the plugin's system call is suspended while the child, socket or file is waited for on a thread of the plugin's, and resumed on a later frame, so to the plugin they block as in Rust (on Unix a read, write or accept that has its bytes or connection already doesn't suspend the call, nor does listening at an address, not a name, nor a file operation that ends within 2 ms). Each waits at most 5 seconds, past which it fails with `TimedOut` (a child is killed; a socket's read or write fails as its own timeout does, `WouldBlock`, and a TLS handshake with `TimedOut`'s message; a file operation fails the whole call with `TimedOut`, its system disabled, as it can't be stopped: its thread stays until the machine answers, and while 4 of a plugin's are stuck so, its next file operation that would wait fails its call at once, saying so; the 4 are counted for each load of the plugin, not across the editor, so a plugin reloaded or reinstalled again and again can leave 4 more each time), and no longer than a timeout the plugin set on the socket; the call's time limit (250 ms) counts only the plugin's own code, not the wait. A file operation given up or refused fails the whole call rather than returning an `io::Error` the plugin could handle: it may still be running on its stuck thread, so what it did to the file can't be reported (the drops a panic runs as it unwinds have their file operations bound the same way). A call stays suspended at most 30 seconds, its waits together (a loop of waits, each within its bound): it's then dropped, its child killed, and fails with `TimedOut`, its system disabled. While a call waits, the plugin's other systems don't run, its observers miss their events (counted in its `ModHealth::missed_events`), its commands' handlers fail (`command_failed`), and another mod's system writing what the waiting one writes doesn't run either (counted in that mod's `ModHealth::held_off`); a system of the plugin waiting for its instance meanwhile is skipped; the call's limit holds even when its schedule stops running (a `FixedUpdate` system while time is paused); when the call ends, a change it made to data that changed meanwhile is refused and the call changes nothing (it fails, saying what changed). Uninstalling or reloading the plugin while it waits, or its system being disabled meanwhile, ends the call and kills the child, or on Unix ends the socket's wait at once (elsewhere it lasts at most its 5 seconds; a lookup can't be stopped, its thread ends on its own). An observer's waits are suspended as a system's are: the trigger returns at once, and the observer's call goes on in later frames, polled in `First` before the frame's systems and before the editor delivers that frame's events; when it ends, its changes (refused as above if the data changed meanwhile) and commands apply there. While it waits, that observer's own events are missed and counted too. An observer of the editor's events stays one after its wait: a call that would make another event stays refused (`in_event`). A wait inside `catch_unwind` is suspended too, and a panic after it is caught as usual; so is a wait in a panic hook (`std::panic::set_hook`), the panic going on (caught, or failing the call) once the hook returns. A child waited for past its bound is killed, with every process it started: on Unix its process group, on Windows its job. Reading a FIFO fails (`Other`): WASI reads a file at its offset, which a FIFO refuses. Work that takes longer polls (`try_wait`, a non-blocking socket). A plugin's children left when it goes are reaped on a thread of their own, not on the frame. On Unix a plugin's child is also killed with its process group when the plugin drops its `Child` before waiting for it (unlike Rust, where it runs on) and when the plugin goes: unloaded, reloaded, uninstalled, or the editor ending. The group is ended only while the child isn't reaped yet: after the plugin waited for it, a grandchild left running isn't killed, and a process that leaves the group (`setsid`, `setpgid`) escapes it. On Windows a plugin's child runs in a job object of its own, which no process it starts can leave (one started through another service, WMI or the task scheduler, isn't in it): it's ended whole in the same cases, and what's left in it also when the plugin lets go of a child it waited for (the plugin closing it, or going). So on Windows closing a child's handle or unloading the plugin ends the child's whole job even after the plugin waited for it (a grandchild left running dies), while Unix leaves a waited child's group alone. A program a `process` grant runs isn't the plugin: the editor's port checks don't reach it, so it can listen on a game's port before `:attach` (which refuses only a port a plugin's own listener holds), or after the game ends; it gets the editor's requests then, but not the token (requests are signed with it, "The companion"), and its answers are refused (`not_the_game`). A plugin that stalls the editor at every start is uninstalled from `oxeon-editor --no-plugins`. A plugin's child never gets the editor's input, output or error (null unless piped: headless, the editor's output carries its answers).
- `oxeon-editor --no-plugins` starts without loading any plugin (none built, run or watched; the `PluginBuild` resource's `no_plugins` in Rust), saying so on standard error: the way back in when a plugin holds up or breaks the editor. The command line works, `:uninstall` included; what it changes loads at the next start.
- Start waits at most 30 seconds for each plugin's build: `oxeon-editor --build-deadline <seconds>` (a positive number, decimals allowed), the app's `PluginBuild` resource in Rust. A plugin not built by then isn't run (`build_timed_out`); the editor starts without it.
- A folder plugin's entry records a digest of its files at install, `digest = "sha256:<hex>"`: the SHA-256 (in `oxeon extensions approve`'s format: each file's path, length and bytes, in order of path) of the files it's built from, the ones a reload watches (its `.ox` files, `Oxeon.toml`s and `Oxeon.lock`s, outside hidden folders and `target`, links to files followed, at most 8 folders deep). Refused at install and before every build (`bad_plugin`): a link leading out of the plugin's folder (anywhere the walk lists, made since install too); a folder of more than 4096 files and folders, counting only those the walk lists (not inside hidden folders, `target`, or past 8 folders deep), so that every file a reload watches is covered; a source that isn't a regular file once links are followed (a FIFO or a device: reading it could wait forever or never end); a source larger than 4 MiB, or more than 32 MiB of sources in all. A link to a folder isn't followed. `:plugins` counts a folder it can't digest as `changed`. A git plugin has none: its commit pins it. The digest is a record, not a lock: a folder whose files changed since loads and reloads as before, with the grants approved, and `core.plugins` marks it `changed` until it's installed again, which records its files as they are then. `oxeon_editor::digest(folder)` gives it in Rust.
  *Why not refuse a changed folder:* a folder is the user's own code, changing as they work, and the editor reloads it on every change; refusing it would make each edit an `:install`. What the user approved, the grants, is checked at every load against what the plugin asks for, whatever its files hold, so a changed folder never gets a grant it wasn't given (`grants_grew`). What changes without approval is its code, as with any edit; the digest tells the user whether what runs is what they installed (a `git pull` in a plugin's folder shows as `changed`), and gives a value to compare with one a plugin's author publishes.
- Uninstalling (`core.uninstall`, `:uninstall <name>`) removes the plugin's entry and takes it out of the running editor: its panels close and its commands go at once (as before a reload's new version), its calls are refused from then on, its systems and observers are taken out as the next frame starts its update (one more tick of theirs at most, its calls refused), and its folder is no longer watched. Its folder, or a git plugin's checkout in the cache, stays. Nothing else is refused or removed with it: a plugin used by another as a library is compiled into that plugin, from its folder or a commit its `Oxeon.lock` names, so removing an installed one never breaks another. Installed again, it loads at the editor's next start. Deleting an entry from `Plugins.lock` by hand takes effect at the next start.
- `Editor::plugin(name)` loads an installed plugin from its folder, or from its git commit as recorded (an update upstream changes nothing until it's installed again), and checks it again. Its grants are the approved ones it still asks for.
- `Editor::plugin_package(name)` is the same, with the folder the plugin's package is in: what the editor's app builds and runs at start, for every plugin in `Plugins.lock`. A plugin refused then isn't run, and `oxeon-editor` reports it on standard error with the error's code (`error[grants_grew]: ..`).
- A plugin installed from a folder reloads when its files change (its `.ox` files, `Oxeon.toml` and `Oxeon.lock`, looked at twice a second): checked again as at start, with the grants approved (one asking for more is refused, `grants_grew`), built, and swapped in. The old version runs with its own grants until the new one replaces it. A plugin installed again from another folder reloads from it. Its panels close and its commands go right before the new version runs, which makes again those it wants. A version refused or not compiling leaves the old one running; a plugin that failed at start loads once fixed. A git plugin loads from its locked commit, so only installing it again changes it.

```toml
version = 1

[[plugin]]
name = "inspector"
source = "git+https://example.com/inspector?tag=v1"
version = "0.1.0"
commit = "4f1c0d6e2b..."
api = 0
asked = ["edit"]
grants = ["read"]

[[plugin]]
name = "edit_log"
source = "path+/home/me/plugins/edit_log"
version = "0.1.0"
digest = "sha256:9b2f6c..."
api = 0
asked = ["read"]
grants = ["read"]
```

The user may edit `grants` to narrow a plugin's (or widen it, up to `asked`).

| Error | When |
|---|---|
| `bad_plugin` | the source has no `Oxeon.toml`, or it isn't a mod's, or has no `[editor]`; or the plugin at an installed source is now another package; or a folder its digest refuses (more than 4096 files and folders; a source that isn't a regular file; a source over 4 MiB or sources over 32 MiB in all) |
| `api_level` | the plugin is written for an API level this editor doesn't support (level 0 only, now): at install and at every load |
| `bad_argument` | a grant it doesn't ask for, a name that isn't a grant, or a source that can't be read |
| `grants_grew` | the plugin now asks for a grant it didn't ask for when installed (`full` included, as it covers later grants), or for more of the machine (a folder, a folder to write, an address, a program); the message names them and the `:install` line that approves them |
| `grant_refused` | a machine grant the plugin can't be given wherever it's approved: a folder outside its own (through a link), overlapping the editor's configuration folder, or, to write, overlapping another installed plugin's folder (or its own folder inside one another plugin may write), the plugin's own folder, one in its `src` or in a `.git`, one holding at any depth `Oxeon.toml`, `Oxeon.lock`, `src`, `.git` or a file its build reads (a link to one from its sources too), or one of more than 4096 files and folders or more than 8 deep (too large to check); a `listen` on the editor's port (15702, `OXEON_EDITOR_PORT`) |
| `bad_dependency` | a path dependency outside the plugin's folder (links followed), a git dependency its `Oxeon.lock` doesn't pin to a commit, or host extensions: at inspect, install and every load |
| `plugin_changed` | the plugin's `Oxeon.toml` changed between the check at start and its build: it isn't run (restart the editor to load it as it is now) |
| `build_timed_out` | the plugin wasn't built within the build deadline at start: it isn't run, and the editor starts without it |
| `not_installed` | `Editor::plugin` or `core.uninstall` of a name not installed |
| `fetch_failed` | `git` couldn't fetch or check out the plugin |
| `bad_lock` | `Plugins.lock` can't be read or written, or an entry doesn't fit its source (a git plugin without its `commit` or with a `digest`, a folder with a `commit` or a `digest` that isn't `sha256:` and 64 lowercase hexadecimal digits) |
| `no_config` | the editor has no configuration folder |

## Calls from plugins

A plugin makes calls with the `editor` library, which the compiler gives every package with `[editor]` (as a crate named `editor`, so `oxeon check` and the language server know it too, with the editor's own names, `editor::Theme` and the events, and Bevy UI's types as the app gives them): `editor::call(&Json)` (or `editor::call_text(&str)`) sends a call's message and gives the response's value or an `editor::Error { code, message }`; typed functions build the message and read the response (`editor::log::list()`, `editor::world::get(session, entity)`). `editor::Json` is a JSON value whose numbers keep their text (`as_u64`, `as_f64`, ...), with `editor::json::parse` and `to_text`.

```rust
fn show() {
    // A page of no entries: `truncated` counts them all.
    match editor::log::list_page(0, 0) {
        Ok(log) => info!("{} edits", log.get("truncated").and_then(|t| t.as_u64()).unwrap_or(0)),
        Err(e) => info!("{}: {}", e.code, e.message),
    }
}
```

- A call is made as the plugin, with the grants it was loaded with: one needing a grant it hasn't is `not_granted`.
- Calls are made from a plugin's systems and observers. Elsewhere (its `plugin` function) a call is `unavailable`.
- On the wire (the `oxeon_editor` host module, for other languages' tools): `call(addr, len) -> len` sends the message's bytes and gives the response's length; `response(addr, len)` copies it into memory the plugin allocated. The response is `{ "ok": value }` or `{ "error": { "code", "message" } }`.

| Error | When |
|---|---|
| `bad_call` | the request isn't JSON, or isn't a call (as for every call) |
| `too_large` | a request over 1 MiB, or a response over 4 MiB |
| `too_many_calls` | more than 64 calls in a frame, from all the plugin's systems and observers |
| `too_slow` | a call once the plugin's calls took 100 ms in this frame; not the calls the editor answers from its own memory (`command.args`, `command.reply`, `selection.get`, `selection.set`), so a handler whose edits spent the time still answers: each request of these at most 256 KiB, and 1 MiB of them in the frame, past which they are timed too. Refused calls still count toward the 64 |
| `timed_out` | a game didn't answer the plugin's call within 100 ms (the user's calls wait 10 s); the session stays |
| `unavailable` | a call outside a system or observer |
| `not_granted` | a call needing a grant the plugin hasn't |

## Events

What changes in the editor, for plugins' observers ([EDITOR.md](../EDITOR.md), "Events"). Built: the sessions', the edit log's, the selection's and the theme's events.

| Event | In a plugin | Fields | When |
|---|---|---|---|
| `core.session_attached` | `editor::SessionAttached` | `session` | `session.attach` |
| `core.session_detached` | `editor::SessionDetached` | `session` | `session.detach` |
| `core.session_lost` | `editor::SessionLost` | `session` | a request finds the game gone (once per session) |
| `core.edit_applied` | `editor::EditApplied` | `n`, the log entry; `kind`, its kind (`"set"`, `"spawn"`) | `world.set`, `world.set_resource`, `world.spawn`, a replay's `log.step` |
| `core.edit_reverted` | `editor::EditReverted` | `n`; `kind`, as above (a `spawn` reverted is despawned) | `log.revert`, `log.revert_all` (one per entry), a replay's `log.back` |
| `core.selection_changed` | `editor::SelectionChanged` | none: read `selection.get` | `selection.set` or `core.select` changing the selection, detaching its session |
| `core.theme_changed` | `editor::ThemeChanged` | none: read `Res<editor::Theme>`, already the new theme | `theme.set` or `core.theme` choosing another theme, `theme.define` replacing the current one |
| `core.events_dropped` | `editor::EventsDropped` | `n`, how many | events were dropped, more than the core keeps waiting; heard first |

- **Observing.** A plugin's observer takes the event first, as a mod's takes a game's: `app.add_observer(on_edit)` with `fn on_edit(e: On<editor::EditApplied>)` (the bare name, `EditApplied`, works too). An event carries ids only: the plugin reads what changed with a call (`log.list`, `world.get`).
- **Grants.** Each of these needs the grant its read needs: `read`, but `core.theme_changed` none (as `theme.get`). A plugin with an observer of one it isn't granted is refused when it loads (`PluginRefused`, `not_granted`, naming the event), so it never hears it.
- **Delivered after the call, in order.** The core queues events while a call runs (a refused call queues none); the app triggers them in the editor's world at the start of each frame (Bevy's `First`), oldest first, before the plugins' systems run. So an observer's calls see the state after the call that caused the event, and the core is never re-entered from inside a call. Events queued before a plugin has loaded aren't kept for it: a plugin reads the state it starts with.
- **A plugin's own calls.** An edit a plugin makes (from a system or a command) is heard by every plugin granted `read`, the one that made it too, in a later frame (events carry no author).
- **Observers don't make events.** While the app delivers events, a plugin's call that would make one is refused with `in_event`: a write to a game (`world.set`, `world.set_resource`, `world.spawn`, `log.revert`, a replay's step, ..., also from a command the observer runs), `session.attach`, `session.detach`, changing the selection (`selection.set`, and `:select` from a command, whatever it selects) and changing the current theme (`theme.set` of another, `theme.define` of the current one), before the call reads anything, so the refusal doesn't depend on the game's answer. Reads go on. So observers can't answer each other's edits forever (one alone, editing on each `core.edit_applied`, or two feeding each other), and the edit log can't grow that way; a plugin that edits in answer to an event does it from a system, in a later frame.
- **Failing alone.** An observer that traps or runs out of fuel fails as a mod's system does (`ModReport::Failed`); other plugins' observers of the same event hear it and the later ones.
- **Only the editor triggers them.** A plugin's `commands.trigger(EditApplied { .. })` fails its call (`` `EditApplied` is triggered only by the host ``), so no plugin can make another hear what didn't happen. Plugins' own events (`commands.trigger` of their types) are theirs, as mods' are, whatever their names: a plugin's own `EditApplied` (in a module, `mine::EditApplied`, or at its root, where it shadows the editor's) is another event, which only the plugin's own triggers reach.
- **Bounds.** The app triggers at most 64 events a frame (`MAX_EVENTS_PER_FRAME`); the rest wait, in order, for the next frames. The core keeps at most 1024 waiting (`MAX_QUEUED_EVENTS`): past it, the newest of the edit log's events is dropped first, so the sessions' events are kept (one of those is dropped only when no edit's is left); the selection's and the theme's are kept as the sessions' are, so a plugin selecting often can push queued edit events out (counted in `core.events_dropped`), and the next frame delivers `core.events_dropped` with the count first (the app logs a warning too): a plugin that hears it reads the state again (`log.list`, `session.list`). A plugin's observer runs once per event within the plugin's fuel and its 64 calls for the frame.

## The companion

The game-side piece is a Bevy plugin, `OxeonEditorCompanion`, added next to Bevy's `RemotePlugin` in place of `RemoteHttpPlugin`. Its wire protocol is internal: plugins never see it, and it can change at any level. It is written down here because its checks are a security boundary.

- It serves BRP's JSON-RPC over HTTP on `127.0.0.1`, from its own server instead of `RemoteHttpPlugin`'s, because that one has no place to check a request before running it. The port is the game's (`with_port`), or the `OXEON_EDITOR_PORT` environment variable, or 15702; 0 takes any free one; with the variable, the bound address is printed (`Oxeon editor address: ..`, also logged). An empty variable is ignored; one that is not unicode or not a port is reported. A port that is taken leaves the game running without the companion: the editor is never why a game doesn't start.
- It is off in release builds unless the game says otherwise (`in_release_builds`).
- Every request is signed with the token, which never goes over the wire: `Authorization: Oxeon-HMAC nonce=<n>, ts=<t>, mac=<m>`, with `n` 32 random bytes in hex, fresh for each request, `t` the editor's clock in Unix milliseconds (decimal digits, no leading `0`), and `m` HMAC-SHA256 keyed with the token over `oxeon-editor-request\n`, `n`, `\n`, `t`, `\n` and the body, in hex (`oxeon_editor_protocol::auth`). The companion refuses with `401`, and runs nothing, a request without it, with a MAC that isn't the token's for that body, a time more than 60 s from its own clock either way, or a nonce it has seen (it keeps the nonces of the requests it let in for those 60 s, at most 65536 of them: past that it refuses rather than forgets, so more than about 550 requests a second, sustained, are refused until the oldest nonces expire). It forgets a nonce once requests of its time are refused anyway, by a floor 60 s behind its clock that never goes back: a clock stepped back more than 60 s refuses every request until it catches up, as going back would let a forgotten nonce in again. Each refusal of a signed request is the same `401` with no body, whatever failed, so a client learns nothing of why; a request in the old form (`Bearer`) gets a body saying so (below). There is no mode without a token.
- Each answer to a request whose `Authorization` parses, a refusal too, is signed for it: `X-Oxeon-Auth: mac=<m>`, HMAC-SHA256 with the token over `oxeon-editor-answer\n`, the request's nonce, `\n`, the HTTP status, `\n` and the answer's body. The editor checks it before acting on anything of the answer, its status included (`not_the_game` without it, or `refused` for a `401` in `session.attach`). An answer to a request with no such `Authorization`, or one refused before it is read that far (its method, its `Host`), isn't signed: there is no nonce to sign for.
  *Why:* a program on this machine can listen on the game's port while the game isn't there (before it starts, after it ends), and so get the editor's requests: with the token in them (protocol 0's `Authorization: Bearer <token>`) it learnt the token and could answer as the game. Signed, a request teaches it nothing it can use (the token is at least 16 characters, the random ones 128 bits: a MAC can't be turned back into it), a caught request can't be replayed to the game (its nonce is spent, its time runs out), and it can't sign an answer. One replay is left, with a fixed token (`with_token`, the variable) only: a request caught before the game started can be sent once to a game started with the same token within those 60 s (a new run's companion hasn't seen its nonce), or to another game with the same token; only a request the editor made, unchanged. A random token, the default, leaves none. *Why no fallback to `Bearer`:* a program on the port could then ask for it. A request with `Bearer` gets `401` with a body saying the editor is older than the game's companion: the editor and the companion must both be of protocol 1 (an editor of protocol 1 attaching to a companion of 0 gets `refused`).
- The token is the game's (`with_token`), or the `OXEON_EDITOR_TOKEN` environment variable, or 128 bits from the operating system's random source, in hex, printed once at start on stderr (the log says only that there is one, as a log may be kept in a file). A token shorter than 16 characters, longer than 256, or with a character other than printable ASCII without spaces, is refused for a random one, with an error; without a random source the companion is off. An editor that starts the game (later) sets the variable. MACs are compared in constant time.
- A request whose `Host` isn't a loopback address with the companion's port, or that has an `Origin` header at all, gets `403`: a web page in the user's browser can reach `127.0.0.1`, and both headers are how a browser's requests show (the editor sends neither `Origin` nor a foreign `Host`).
- Requests are capped in size (16 KiB of head, 1 MiB of body), and watches (`+watch` methods) are refused until the events block specifies them. A request with `Transfer-Encoding`, or without `Content-Length`, is refused.
- Time and connections are capped too: a client has 10 s to send its whole request, however slowly it sends it, and the game 10 s to answer it (BRP answers between two frames; a game paused at a breakpoint gets an error instead of holding the connection); both can be changed (`with_request_timeout`, `with_answer_timeout`). At most 8 connections are served at once; more are closed unanswered. A request's form and time are checked before its body is read, its MAC after. After a refusal (a wrong token, say) the client has 250 ms more to send what it still sends, so refused clients don't hold the connections. One request per connection.
- It adds five methods, `oxeon.hello`, answering `{ "protocol": 1, "bevy": "0.20", "read_only": false }`, `oxeon.timing`, answering `Timing` (above), `oxeon.to_ron` (`{ type_path, value }`: the value, as `world.get`'s JSON, in RON as the game's scene files have it, a string; or `{ type_path, entity }`: the entity's live component) `oxeon.from_ron` (`{ type_path, ron }`: the other way) and `oxeon.despawn_unlinked` (`{ entity }`: despawns the entity unless it has a relationship target that despawns its sources with it, `linked_spawn` as `Children` has, the game's own unreflected ones too, refused with the error code -23903 (`has_children` in the API), nothing despawned; checked and despawned in one exclusive system, so no frame comes between; it names no type, so it tells nothing of hidden ones), and two components: `StableId(String)`, registered for reflection, and `Internal`, a marker (below). The two translations change nothing: they use the game's type registry, the entity's component for `entity`, and the game's asset server to find the handles a value names (by path, among the assets the game has; never loading one). Both write a handle as Bevy's scene files do, by its asset path, and refuse one with no path. `world.get_components` can't read a component holding a handle, so the editor reads one through the two (`to_ron` with `entity`, then `from_ron`).
- It checks some of BRP's own writing methods in the game before BRP runs them (its entries for them replace BRP's), so that no client, the editor or another, can end the game with a request: `world.mutate_components` and `world.mutate_resources` of an immutable component or resource (its `ComponentInfo` isn't mutable, as `ChildOf` in Bevy 0.20) are refused with the error code -23904 (`bad_argument` in the API, naming the type), as Bevy's `ReflectComponent::reflect_mut` panics on one; `world.mutate_components` on an entity that is gone answers BRP's entity-not-found error (-23401), as BRP's `entity_mut` would panic; a component in `world.spawn_entity` or `world.insert_components` whose value names an entity marked `Internal` or one of Bevy's resource entities (`IsResource`), and the `parent` or any of the `entities` of `world.reparent_entities` naming one, are refused with BRP's invalid-params code (`bad_argument` for `world.spawn`), as Bevy would write a relationship's target (`Children`, ...) or `ChildOf` onto an entity the editor doesn't show; every component is checked, not only relationships, as Bevy knows a relationship only once both its sides are registered; and a child of `world.reparent_entities` that is gone answers entity-not-found naming it, as Bevy's `add_child` would panic (BRP checks only the parent). `world.insert_components` of an immutable component replaces it, which Bevy allows, so it isn't refused.
- Timing costs the game two clock reads and a few additions per frame, in two systems of BRP's schedule (`RemoteLast`): one before BRP handles requests, one after its cleanup. Nothing more happens when nobody asks.
- **`Internal`** (`oxeon_editor_companion::Internal`) marks Bevy's own entities that are no part of the game's world: its observers (`Observer`) and registered systems (`SystemIdMarker`). A system of the companion's in `RemoteLast`, before BRP handles requests, puts it on each that doesn't have it, so every request sees them marked; once all are, its query matches no archetype and costs nothing per entity. The editor leaves them out of `world.entities` with BRP's `without` filter (Bevy's own markers aren't `Reflect`, and BRP filters only by a type the registry has). No new method: the editor's view only narrows.
  *Why registered without `ReflectComponent`:* BRP can filter by it (`with`, `without`, `has`), which needs only the type's registration, but can't insert or read it (a query asking for it as data gets no value), so the editor can't put it on one of the game's own entities to hide it from a hierarchy. A writing method naming it (`world.insert_components`, `world.spawn_entity`, `world.remove_components`, ...) is refused before it reaches BRP, with the error code -32602 (`game_error` in the API): inserting a type without `ReflectComponent` panics Bevy, and taking it off an observer would list that observer until the next frame. Reading methods may name it (filters). What it shows, that an entity is one of Bevy's, `world.list_components` already showed.
  *Why a marker and not a method listing Bevy's entities:* the filter keeps `world.entities` one query, in one frame of the game's; a list from a second method could be a frame apart from it, and would be one more method to check. *Why each frame and not as a required component:* Bevy can't add a required component to a type once entities have it, and a game's observers exist before the companion's plugin is built.

### Access limits

Access is full by default. The game restricts it, and the companion enforces the restriction on its own thread, before a request reaches BRP: a refused request never runs in the game.

- **Read-only** (`read_only()`): only methods that read are served: `oxeon.hello`, `oxeon.timing`, `oxeon.to_ron`, `oxeon.from_ron`, `rpc.discover`, `registry.schema`, `world.query`, `world.get_components`, `world.list_components`, `world.get_resources` and `world.list_resources`. Every other method, BRP's writing ones and the game's own included, is refused with the error code -23902 (`read_only` in the API). It is a list of what is allowed, so a method a later Bevy adds is refused until the companion knows it reads.
- **Hidden types** (`hide_component::<C>()`, `hide_resource::<R>()`, or `hide_type_path(path)`): a request that names a hidden type path anywhere in its parameters (as a string or as an object's key) is refused with the error code -23901 (`hidden` in the API), whatever the method. Answers are cleaned too, for the methods that list types without naming them (`world.list_components`, `world.list_resources`, `world.query` with `option: "all"`, `registry.schema`): a hidden type path is taken out of the answer's lists and objects, down to the components of a query's rows. A hidden component's entity still shows; its value and its name don't. A path no registered type has is warned about at startup. `world.list_components` with an entity lists Rust type names, so the companion hides a type under its Rust type name as well as its type path.
- **A known gap:** `registry.schema` still names a hidden type inside other types' `$ref` and `typePath` strings (a field of that type, say): names and structure, never values.
- The editor learns `read_only` from `oxeon.hello`; the hidden list stays in the game, as the names are part of what it hides.

## UI

Status: built (`editor/app`): the frame's nodes in a window (`oxeon-editor`; headless with `--headless`, without a display, or when the window can't open), plugins' nodes confined to their panels, each panel clipped, the docks and `ui.panel`, `ui.close`, `ui.panels`, `:panels`, `:hide`, `:show`, the centre's lines and answers, keys on the command line, text fields in plugins' panels, the wheel scrolling the centre and the panels, and the docks resized by dragging their splitters, their sizes kept from one start to the next (`docks.toml` in the configuration folder).

The editor's UI is Bevy UI in the editor's own world. The core draws the frame: a window split into docks, and the command line. A plugin draws inside panels, with the Bevy UI components mods already have (`Node`, `Text`, `BackgroundColor`, `BorderColor`, `ChildOf`).

```text
Dock  = "left" | "right" | "bottom"
Panel = { name: string, title: string, dock: Dock, entity: u64, shown: bool }
```

- **A panel** is a node the core makes for a plugin, in a dock, with a title row the core draws. The plugin fills it: its own nodes, parented to the panel's `entity` with `ChildOf`. The core places, shows and hides the panel; the plugin decides what is in it.
  *Why the core makes the node:* the call says which plugin asks, so the name is checked against its namespace, and the dock's layout stays the core's; the plugin needs only an entity to parent to.
- **Docks.** `left` and `right` beside the centre, a fifth of the window's width each, `bottom` above the command line, at most two fifths of its height. The centre shows the command line's lines and answers, the newest at the bottom (the last 500 lines). A dock with no panel shown takes no space; a dock's panels are stacked in the order they were made, each with an equal share. Resizing, tabs and floating panels come later, as the core's.
- **Names** are `namespace.name`, the namespace the plugin's package, as commands' are (a name alone, `log`, is put in it). One panel per name: a plugin making a panel it has again replaces it, with a new, empty node (as a plugin reloading does). A name takes at most 64 bytes, namespace included (`bad_name` past it), a title at most 256 and no control, bidirectional or zero-width characters, as the core draws it as it is (`bad_argument`), and a plugin has at most 16 panels at once (`too_many_panels`; replacing one of its own is no new one, and the user's aren't limited).
- **A panel goes** when its plugin fails (any of its calls, as `ModReport::Failed` reports, or a compile that keeps nothing running), and when its plugin is unloaded or reloaded (a reloaded plugin makes its panels again if it wants them; `Editor::plugin_unloaded`, which the app calls before the new version runs): the plugin may make it again. A plugin refused at start never runs, so has none.

| Call | Request | Response | Errors |
|---|---|---|---|
| `ui.panel` | `{ name, title, dock }` | `Panel` | `bad_name`, `taken`, `bad_argument`, `too_many_panels`, `unavailable` (an editor without the app) |
| `ui.close` | `{ name }` | `{}` | `no_panel` |
| `ui.panels` | `{}` | `[Panel]`, by name | |

- `ui.close` despawns the panel and everything in it. `bad_name` is a name outside the caller's namespace (the user's calls may use any); `taken`, one another plugin has.
- The user shows and hides panels: `core.panels` (`ui.panels`), `core.hide <name>` and `core.show <name>`; a plugin running `hide` or `show` is refused (`not_granted`). A hidden panel keeps its nodes (`Display::None` on its outer node, the core's); its plugin's systems still run.
- **The core's own nodes are out of plugins' reach**: the window's root, the docks, the panels' outer nodes and title rows, and the command line (`oxeon::HiddenFromMods`). A plugin's queries don't see them, and a call whose commands insert on one, despawn it, observe it or put an entity under it (or under anything below it) is refused before any of them applies, a failure reported as any other (`ModReport::Failed`).
  *Why:* what the user approves (installs, grants) and types (tokens on `:attach`) goes through the command line, which a plugin must not be able to draw over or read.
- **A panel is its plugin's**: its node is `oxeon::OwnedByMod`. Another plugin's commands can't put an entity under it, nor insert on, despawn or observe it or anything under it, refused as above. Its plugin can do all of these but despawn or move the panel's node itself (`ui.close` does that). Other plugins' queries don't see the panel's node or anything under it (a node added later, or moved in, included), so they can't read or write its `Text`, `Node`, `BackgroundColor` or any other component; its own plugin's queries see them all. A plugin can't name another's nodes (or the core's) in an event, a message or a component's `Entity` field, can't move into its own panel an entity it didn't spawn (which would hide it from the others), and can't insert `Children` on its panel's nodes (which would set them loose), each refused as above.
  *Why:* a plugin can't read, take over or empty another's panel, by mistake or not. The filter is by archetype (each node in a panel carries its plugin's marker), so it costs a query nothing per row.
  *Known gap:* observers of Bevy's lifecycle events (`On<Add<Node>>`) still hear the core's nodes and other plugins' panel nodes being made: they get the entity, and nothing they can do with it.
- **A plugin's nodes stay in its panel.** Every entity a plugin spawns or moves must end its call at or under its own panel's node: a call that would leave one at the root, under an entity of nobody's, or under one the call despawned (Bevy would then drop its `ChildOf`), or that inserts on, despawns or observes an entity of nobody's, is refused before any of its commands applies (`oxeon::OwnedByMod::confine`). Each panel's outer node clips what's in it (clipped across, scrolled down by the wheel: `Overflow { x: Clip, y: Scroll }`), so a node placed past the panel's edge (absolute, negative margins) isn't drawn or clicked outside it. Plugins get Bevy UI's components alone (`expose_bevy_ui_to_mods`): no `Transform`, `Sprite`, `Camera2d` or `Text2d`, which would draw outside the panels.
  *Why:* a root node, or a camera, would be laid out or drawn over the command line and the centre.
- **Input.** Keys reach plugins as commands (on the command line, and later through keymaps), and as what was typed in a text field once the user presses Enter, not as raw input: the editor doesn't give plugins `ButtonInput`, Bevy's keyboard or text messages (`KeyboardInput`, ...) or any other input, so a plugin naming one doesn't compile (`expose_bevy_ui_to_mods`, not `expose_bevy_to_mods`). What the user types on the command line (tokens, grants) reaches the core alone. Pointer presses on a plugin's own nodes come with buttons (Bevy UI for mods).
- **Text fields.** A plugin puts `editor::TextField` (`{ value: String, focused: bool }`, made with `editor::TextField::new("..")`) on a node of its panel; the core does the editing. A left click on the field focuses it (one shown and not clipped away: a field scrolled out of its panel, or in a hidden one, isn't clicked); while it's focused the keys go to it, not to the command line, and edit it as on the command line (typing at the cursor, Left, Right, Home, End, Backspace, Delete, Ctrl+V; control and format characters dropped, a paste one line, at most 4096 bytes). Enter writes what was typed into `value` and triggers `editor::TextSubmitted { entity }` for the field; Escape drops it. Either unfocuses the field, as does a click elsewhere, or the field going (its node despawned, `TextField` taken off, its plugin unloaded or reloaded) or being hidden (its panel hidden or an ancestor `Display::None`): the keys never go to a field no one sees. The core keeps `focused` (a plugin's write to it changes nothing): a plugin leaves a focused field in place, as making its rows again would take it away.
  *Why the core edits:* the plugin sees no key and no text being typed, only the value submitted; the text and its cursor are drawn by the core in a node of its own under the field, out of plugins' reach. `TextSubmitted` carries the entity alone, not the value, since every plugin observing it hears it (as every plugin hears every button's `Activate`): the value is read from the field, which only its plugin's queries reach. A plugin observes it globally (`app.add_observer`) or on the field (`.observe(..)`); only the editor triggers it, and it needs no grant.
- **Lists.** A panel that lists many things makes rows only for what shows; a virtualized list for that comes with the first panel that needs it (the hierarchy), with its own spec.
- **Grants.** None: panels reach neither a game nor the machine.
- **In the `editor` library**: `editor::ui::panel(name, title, dock)` gives an `editor::ui::Panel` whose `entity` is an `Entity`; `editor::ui::close(name)`, `editor::ui::panels()`.
- **Tests** run the editor headless: a panel's nodes, their parents and their colours, and the centre's lines, are read from the world, and keys written as Bevy's `KeyboardInput` messages, without a window.
- **The first panel** built on these is the edit log, an example plugin (`editor/examples/edit_log`, [EDITOR.md](../EDITOR.md), "Running in the editor"): `ui.panel`, rows remade with two `log.list`s (the log's length, then its newest page) when the log's events or `core.theme_changed` come, styled from `editor::Theme`.

## Theme

Status: built, headless (`editor/app`): `editor::Theme`, `core.default`, `theme.define` with its contrast check, `theme.set`, `theme.get`, `theme.list`, `:theme`, the core's nodes styled from the theme, and `core.theme_changed`.

The theme is a set of named tokens ([EDITOR.md](../EDITOR.md), "Theming"). Plugins read the current theme's values and use nothing else for colours and sizes.

```text
Theme  = { name: string, tokens: Tokens }
Tokens = { surface, surface_raised, text, text_muted, accent, selection, warning, error, border: Color,
           space: [f32; 4], font_size_small, font_size, font_size_large, line_height: f32 }
Color  = "#rrggbb"
```

- `surface` is a panel's background, `surface_raised` the title rows' and the command line's; `selection` is the background of what is selected. `space` is four spacing steps, smallest first, and the font sizes are in logical pixels; `line_height` is a multiple of the font size.
- **Names** are `namespace.name`, the namespace the defining plugin's package. The core has one, `core.default`, the default theme: the editor has a theme with nothing installed.
- **Reading.** The current theme is a resource of the editor's world, `editor::Theme`, its colours as Bevy's `Color`: a plugin's system takes `Res<editor::Theme>` and writes `BackgroundColor(theme.surface)`. When the theme changes, the core triggers `core.theme_changed` (see [EDITOR.md](../EDITOR.md), "Events"), and a plugin restyles its nodes in an observer of it.
  *Why a resource:* it's how mods already read a world's state, with no call per frame; the event says when to read it again.
- **Defining.** A theme plugin calls `theme.define` with its tokens. The core checks contrast, as [EDITOR.md](../EDITOR.md) makes it a rule: `text`, `text_muted`, `accent`, `warning` and `error` against `surface`, `text` against `surface_raised` and against `selection`, each at least 4.5:1 (WCAG's ratio); `core.default` meets 7:1 for `text`. A theme that fails is refused with `low_contrast`, naming the pair and its ratio.
  *Why checked:* a rule a theme can break by accident is a taste; checked, every theme any plugin defines is readable.
- **Choosing.** `theme.set` makes a theme the current one; `core.theme <name>` is the user's. At start the theme is `core.default` until the storage block keeps the user's choice.

| Call | Request | Response | Errors |
|---|---|---|---|
| `theme.define` | `{ name, tokens: Tokens }` | `{}` | `bad_name`, `taken`, `low_contrast`, `bad_argument` |
| `theme.set` | `{ name }` | `Theme` | `no_theme` |
| `theme.get` | `{}` | `Theme`, the current one | |
| `theme.list` | `{}` | `[string]`, the names, sorted | |

- `bad_argument` is a colour that isn't `#rrggbb` (either case; kept lowercase), or a size that isn't positive or is larger than 1000 (logical pixels; `line_height`, a multiple of the font size, at most 10). A token missing, extra or of the wrong type is `bad_call`. A plugin defining a theme again (reloading) replaces it; if it's the current one, `core.theme_changed` follows. A plugin defines at most 16 themes (`too_many_themes`), each name at most 64 bytes. `low_contrast`'s ratio is rounded down (4.48 shows as `4.48:1`, never `4.50:1`).
- **Who may.** A plugin names its themes in its namespace (a name alone is put in it) and can't take another's or the core's (`bad_name`); the user may name any, but not take a plugin's or `core.default` (`taken`). Any plugin may set the current theme (`theme.set`), as a theme plugin does. Themes stay when their plugin is unloaded: they're data, checked when defined, and a reload replaces them in place, so the editor never flickers back to `core.default` meanwhile.
- **Grants.** None, as for panels.
- **The core's nodes** follow the theme: the frame's root and each panel's outer node take `surface`, the title rows and the command line `surface_raised` with `text` at `font_size` and `line_height`, the cursor a block of `text`, and the centre's lines `text_muted` (as typed), `text` (answers) or `error` at `font_size` (`oxeon_editor_app::Styled`).
- **The resource** `editor::Theme` has the tokens as fields, flat (`theme.surface`, `theme.space[2]`), and `name`; `space` is a `Vec<f32>` of four, as fixed-size arrays don't cross to mods yet.
- **In the `editor` library**: `editor::Theme` (with the events, the editor's own names, which `oxeon check` and the language server know from a copy of the app's bindings); `editor::theme::define(name, tokens)` (`tokens` a `Json` object), `editor::theme::set(name)`, `editor::theme::get()`, `editor::theme::list()`.
- **The theme example** is a light theme, an example plugin (`editor/examples/light_theme`, [EDITOR.md](../EDITOR.md), "Running in the editor"): `theme.define` and `theme.set` from a `Startup` system, its tokens at 7:1 for every checked pair.

## Not in level 0's first blocks

Starting a game, watches, edits of assets, setting a handle, keymaps and storage. Each gets a spec like this one before its code.
