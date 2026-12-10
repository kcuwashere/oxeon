# The editor's API, level 0: sessions, commands, reading an entity

Status: the spec of the first building blocks, before their code. The rest of the API (edits, events, keymaps, UI, theme, storage) gets a spec of its own before it is built. The design behind it is [EDITOR.md](../EDITOR.md).

This is API level 0: breaking changes are allowed, each with a migration note in the changelog. Level 1 is the first stable one.

## Conventions

These hold for every block, including the ones still to come.

- **Calls are messages.** Every call is a request and a response, both plain data with one JSON form. A plugin makes them as Oxeon function calls; the core, tests and (later, perhaps) other processes send the same messages. Nothing in a message is a live object, a closure or a pointer: functions are named, entities and sessions are ids.
- **Names.** A command (and later an event) is named `namespace.name`. Both parts are lowercase ASCII letters, digits and `_`, starting with a letter. The namespace is the plugin's package name; `core` is the core's. A plugin can register names only in its own namespace, so two plugins never clash and every name says where it comes from.
- **Calls** are named after their block: `session.attach`, `command.run`, `world.get`. Only the core defines calls.
- **Errors** are `{ "code": "...", "message": "..." }`. Codes are strings, listed below for each call, and stable: a plugin can match on them. The message is for people and may change. Two codes can come from any call: `bad_call`, a message that isn't a call or whose fields don't fit it, and `bad_argument`, a field the call can't use (an address that isn't `host:port`, an entity that isn't one); a call that works on a game can also give `game_error`, an error from the game the call has no code of its own for (the message names the BRP method and the game's message).
- **Values from the game** are the JSON that Bevy's reflection serializer writes, keyed by full type path (`bevy_transform::components::transform::Transform`). At level 0 the editor passes them through unchanged.
- **Optional fields** may be left out of a request. A response may gain fields at the same level; plugins ignore fields they don't know.

## Sessions

A session is one attached game.

```text
SessionId = u32                          // given by the editor; never reused in one run of it
Session   = { id: SessionId, address: string, bevy: string, state: "attached" | "lost" }
```

| Call | Request | Response | Errors |
|---|---|---|---|
| `session.attach` | `{ address, token }` | `Session` | `refused` (wrong token), `unreachable`, `not_local`, `incompatible`, `bad_argument` |
| `session.detach` | `{ session }` | `{}` | `no_session` |
| `session.list` | `{}` | `[Session]`, oldest first | |

- `address` is `host:port`. At level 0 the host must be a loopback address, `127.0.0.1`, `[::1]` or `localhost` (which is `127.0.0.1`), as the companion takes no other `Host`; any other host is `not_local`, and an address that isn't `host:port` is `bad_argument`. The companion listens on IPv4 only for now, so `[::1]` is `unreachable`.
- `token` is the game's editor token (see "The companion"). Attaching checks it with one request, which also reports the game's Bevy version (`bevy`, as `0.20`); a version the editor has no adapter for is `incompatible`.
- A session becomes `lost` when the game stops answering: no connection, or no answer within 10 s. It stays listed until detached, so its id is never reused by a plugin by mistake.
- Detaching leaves the game running and changes nothing in it.
- Every call that works on a game takes the `session` explicitly. Only the command line has a "current" session: the one attached last that is still attached.

## Reading an entity

```text
EntityRef  = { entity: u64 } | { id: string }
EntityData = { entity: u64, id?: string, components: { <type path>: <value> }, skipped: { <type path>: string } }
```

- `{ entity }` is Bevy's `Entity` as BRP sends it (`Entity::to_bits`). It names an entity for this session only: the next run of the game may give it to another.
- `{ id }` is a stable id: the value of the companion's `StableId` component, which the editor's scene file gives the entities it owns (until it exists, the game gives them, as `editor/dodge` does). It names the same entity in every run.
- `StableId`'s type path is `oxeon_editor_companion::StableId` for every Bevy version (scene files keep it). It is the type's Rust path on purpose: BRP lists an entity's components by Rust type name and reads them by type path, so a type whose two differ can be listed but not read.

| Call | Request | Response | Errors |
|---|---|---|---|
| `world.get` | `{ session, entity: EntityRef, components?: [type path] }` | `EntityData` | `no_session`, `lost`, `no_entity`, `ambiguous_id`, `game_error` |

- Without `components`, every component of the entity is read. A component the game didn't register for reflection, or one that can't be serialized, is listed in `skipped` with the reason; it never fails the call.
- `ambiguous_id` means two entities carry the same stable id (the game spawned a copy); the message names both.
- A read sees the world between two frames: after all of the game's systems, before the next frame.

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
| `command.register` | `{ spec: CommandSpec, handler: string }` | `{}` | `bad_name`, `taken` |
| `command.list` | `{}` | `[CommandSpec]`, sorted by name | |
| `command.run` | `{ line: string }` | the command's value | `unknown_command`, `ambiguous_command`, `bad_argument`, the command's own |

- `handler` names a public function of the registering plugin's package. Naming it, rather than passing it, keeps the message plain data.
- `taken` is a name already registered: the first registration stays (a plugin reloading its own commands replaces them; that comes with plugins).

### The command line

```text
:core.get 12v0 Transform
:get #player
:attach 127.0.0.1:15702 "the token"
```

- A line is a command name and its arguments, separated by spaces. A leading `:` is allowed and ignored. An argument with spaces is quoted with `"`; `\"` and `\\` escape inside quotes.
- A command can be named in full (`core.get`) or by its name alone (`get`) when only one namespace has a command of that name. When more than one does, the line fails with `ambiguous_command`, listing the full names.
- Argument kinds as typed:
  - `entity`: `12v0`, Bevy's own display of an `Entity` (index `v` generation), or `#player` for a stable id;
  - `session`: its number;
  - `integer`, `string`: as written.
- In a command that reads components, a component is named by its full type path, or by the last part of it (`Transform`) when only one of the entity's components has that name.
- An error shows on the line, with its code; the editor never stops on a bad line.

### Level 0's core commands

| Command | Arguments | Does |
|---|---|---|
| `core.attach` | `address`, `token` | `session.attach`; the new session becomes the current one |
| `core.detach` | `session?` | `session.detach`, the current session by default |
| `core.sessions` | | `session.list` |
| `core.get` | `entity`, `component*` | `world.get` on the current session |
| `core.help` | `command?` | the command's spec, or every command's name and summary |

## The companion

The game-side piece is a Bevy plugin, `OxeonEditorCompanion`, added next to Bevy's `RemotePlugin` in place of `RemoteHttpPlugin`. Its wire protocol is internal: plugins never see it, and it can change at any level. It is written down here because its checks are a security boundary.

- It serves BRP's JSON-RPC over HTTP on `127.0.0.1`, from its own server instead of `RemoteHttpPlugin`'s, because that one has no place to check a request before running it. The port is the game's (`with_port`), or the `OXEON_EDITOR_PORT` environment variable, or 15702; 0 takes any free one. A port that is taken leaves the game running without the companion: the editor is never why a game doesn't start.
- It is off in release builds unless the game says otherwise (`in_release_builds`).
- Every request needs `Authorization: Bearer <token>`. A missing or wrong token gets `401` and nothing runs. There is no mode without a token.
- The token is the game's (`with_token`), or the `OXEON_EDITOR_TOKEN` environment variable, or 128 bits from the operating system's random source, in hex, printed and logged once at start. A token shorter than 16 characters is refused for a random one, with an error; without a random source the companion is off. An editor that starts the game (later) sets the variable. Tokens are compared in constant time.
- A request whose `Host` isn't a loopback address with the companion's port, or that has an `Origin` header at all, gets `403`: a web page in the user's browser can reach `127.0.0.1`, and both headers are how a browser's requests show (the editor sends neither `Origin` nor a foreign `Host`).
- Requests are capped in size (16 KiB of head, 1 MiB of body), and watches (`+watch` methods) are refused until the events block specifies them. A request with `Transfer-Encoding`, or without `Content-Length`, is refused.
- Time and connections are capped too: a client has 10 s to send its whole request, however slowly it sends it, and the game 10 s to answer it (BRP answers between two frames; a game paused at a breakpoint gets an error instead of holding the connection); both can be changed (`with_request_timeout`, `with_answer_timeout`). At most 8 connections are served at once; more are closed unanswered. One request per connection.
- It adds one method, `oxeon.hello`, answering `{ "protocol": 0, "bevy": "0.20" }`, and one component, `StableId(String)`, registered for reflection.

## Not in level 0's first blocks

Starting a game, watches, events, edits and the edit log, keymaps, UI, theme and storage. Each gets a spec like this one before its code.
