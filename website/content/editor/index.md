# The Oxeon editor

A minimal editor for Bevy games, built with Bevy. It works with any Bevy game, whether or not the game uses Oxeon, and edits the game live while it runs. Its core is small: a command line, attaching to a game, and a plugin installer. Everything else is a plugin written in Oxeon, and the panels it comes with are working examples to copy and change. The model is Neovim: a small core, and users who extend it in any direction.

## Status

The editor is early. Its API is at level 0: until level 1, a release may break plugins (each break comes with a migration note). It is not released as a download yet; you build it from the repository. What is built: attaching to a game, reading and editing entities through an edit log, keeping edits in a scene file, plugins with grants and an installer, a window with docks, a command line, and four example plugins (edit log, hierarchy, inspector, light theme). The plans and their order are in the [roadmap](/#roadmap) and [docs/EDITOR.md](https://github.com/kcuwashere/oxeon/blob/main/docs/EDITOR.md).

## Run it

The editor is its own Cargo workspace, `editor/` in the [repository](https://github.com/kcuwashere/oxeon). From a checkout:

```sh
cd editor
cargo run -p oxeon-editor-app
```

This builds and starts the `oxeon-editor` executable. It opens a window. Options:

- `--headless`: no window; the command line reads standard input. This is also what it does on Linux and the BSDs when there is no display, or when the window can't open.
- `--no-plugins`: start without loading any plugin, the way back in when a plugin breaks the editor. The command line still works, `:uninstall` included.
- `--config <folder>`: where installed plugins are kept (`Plugins.lock` and a git cache). The default is `$OXEON_HOME/editor`, `~/.oxeon/editor`.
- `--build-deadline <seconds>`: how long a plugin may take to build.

## Attach to a game

The editor talks to a game through a plugin the game adds: `OxeonEditorCompanion` (the `oxeon-editor-companion` crate in `editor/companion`). Add it in place of Bevy's `RemoteHttpPlugin` (next to `RemotePlugin`):

```rust
app.add_plugins(OxeonEditorCompanion::default());
```

The companion serves Bevy's remote protocol on `127.0.0.1` only, and every request needs a token. The token signs each request and answer and is never sent, so a program holding the game's port while the game isn't running learns nothing and can't answer as the game. Use an editor and a companion of the same version. The port is 15702, or the `OXEON_EDITOR_PORT` variable, or `with_port`. The token is a random one printed once on the game's standard error, or the `OXEON_EDITOR_TOKEN` variable, or `with_token`. It is off in release builds unless the game says otherwise (`in_release_builds`), and the game can limit what the editor may do (`read_only()`, `hide_component::<C>()`). The reference game, dodge, is wired this way in `editor/dodge`.

Then, in the editor's command line:

```text
:attach 127.0.0.1:15702 "the token"
:entities
:get #player
:set #player Transform.translation.1 100
:log
:revert 0
```

`:get`, `:entities` and the others are the names of `core.get`, `core.entities`, ... The full list is on the [API page](/editor/api/). An entity is named as Bevy displays it (`12v0`) or by a stable id (`#player`). Every edit goes through the edit log, so it can be reverted (`:revert`, `:revert_all`) or kept in the game's scene file (`:keep`, `:scene`, `:move`). The editor never stops on a bad line: an error shows with its code.

## The window

The window has docks on the left, right and bottom around a centre. The centre is the command line and its output; plugins' panels go in the docks.

- `:` starts a line. Typed text goes in at the cursor.
- Left and Right move the cursor a character; Home and End (Ctrl+A, Ctrl+E) go to either end.
- Backspace deletes the character before the cursor, Delete the one at it.
- Ctrl+V (Cmd+V on macOS, Shift+Insert) pastes the clipboard's text at the cursor.
- Up and Down go through the last 100 lines run. Enter runs the line, Escape drops it.
- The mouse wheel scrolls the centre, or the panel under the cursor. Between each dock and the centre is a splitter: drag it with the left button to resize the dock. The sizes are kept in `docks.toml` in the configuration folder.
- `:panels`, `:hide <panel>` and `:show <panel>` list, close and open panels.

## What next

- [Writing plugins](/editor/plugins/): the package, grants, the example plugins, install and reload.
- [The API](/editor/api/): every call, command and event.
