# Writing editor plugins

An editor plugin is an Oxeon package that the editor loads as a mod: it reaches nothing but through the editor's API and the grants you approve. The editor's own panels are plugins written the same way, so the examples are the best documentation.

## The package

A plugin is a package with `kind = "mod"`, the API level it was written for, and the grants it asks for:

```toml
[package]
name = "hierarchy"
version = "0.1.0"
kind = "mod"

[editor]
api = 0

[sandbox]
editor = ["read"]
```

A plugin without `[editor]` is refused, as is one for a level the editor doesn't support. The grants are `read` (the attached games' worlds, their timing and the edit log), `edit` (changing a game: `world.set`, reverting and replaying edits; it gives `read` too), `sessions` (attaching and detaching), `scene` (naming and writing the scene file) and `full`. A panel and the theme need no grant. A plugin may also ask for the machine's `fs`, `net` and `process` grants in `[sandbox]`, as a program does; with `net` it may use TLS (`native_tls`) over its connections, its certificates always checked (`danger_accept_invalid_certs` is refused). What a plugin may do is only what the user approved at install.

## The `editor` library

A package with `[editor]` gets a library crate named `editor`. Calls are `editor::call` (a JSON message) and typed functions such as `editor::ui::panel(name, title, dock)` and `editor::log::list_page(offset, limit)`. Calls are made from a plugin's systems and observers, not from its `plugin` function. A plugin has 64 calls a frame, each with a time limit, and a call needing a grant the plugin lacks fails with `not_granted`. The editor's events (`core.edit_applied`, `core.selection_changed`, `core.theme_changed`, ...) arrive as Bevy observers. Colours and sizes come from the theme's tokens (`Res<editor::Theme>`), never from the plugin, so every panel changes with the theme. The UI is Bevy UI.

A plugin gets no keys: the user types on the command line, or in a text field. A plugin puts `editor::TextField::new("..")` on a node of its panel; the editor edits and draws it when the user clicks it, and on Enter writes its `value` and triggers `editor::TextSubmitted` for its entity, which the plugin observes and then reads the field's `value`. Escape drops the edit.

## The examples

They are in `editor/examples/`, each small enough to read in one sitting:

- `edit_log` (`read`): a panel in the bottom dock listing the session's edits, newest first. It shows how a panel is made with `editor::ui::panel`, and how observers of the log's events only mark it stale while a system makes the rows again once a frame.
- `hierarchy` (`read`): the game's entities as a tree in the left dock, from `world.entities` read in pages of 500. A row is a button; pressing it sets the selection (`selection.set`).
- `inspector` (`edit`): the selected entity's components in a panel, from `world.get`, following `core.selection_changed`. Each string, number and bool is in a text field: click it, type, and Enter writes it through `world.set`, and so through the edit log; a number's `-` and `+` buttons move it a step. A value that isn't of the old one's kind shows an error and isn't sent. With only `read` approved it shows the entity and refuses edits.
- `light_theme` (no grant): defines a theme with `theme.define` and chooses it with `theme.set`. The editor checks contrast and refuses a theme with `low_contrast`, so a mistake in a copy can't make the editor unreadable. Back to the default with `:theme core.default`.

Each has headless tests against the dodge game in `editor/dodge/tests/`. The examples are outside the API's stability promise: copy one and change it, rather than depending on it.

## Install, reload, uninstall

These commands are the user's: a plugin that runs them is refused.

```text
:inspect ../hierarchy
:install ../hierarchy read
:plugins
:uninstall hierarchy
```

- `:inspect <source>` shows what the plugin asks for, and the `:install` line for it. `:install <source> <grant>..` installs it with the grants you name (none named: none approved). The approval is recorded in `Plugins.lock` in the configuration folder.
- A source is a folder on this machine, or a git repository: `git+<url>` with `?branch=..`, `?tag=..` or `?rev=..`. A git plugin is pinned to a commit, so an update upstream changes nothing until you install again.
- A plugin installed from a folder reloads when its files change. If the new version doesn't compile, the old one keeps running and the error shows in the centre. A plugin that asks for more than was approved is refused (`grants_grew`) until you install it again with the new grants.
- `:inspect` for a folder plugin also shows a digest of its files, and its `install` line carries it: `:install` with it refuses (`changed`) a folder whose files changed between the two, so you install what you looked at. `Plugins.lock` records the digest (`digest = "sha256:.."`); a changed folder still loads with the grants approved, and `:plugins` marks it `changed`.
- A folder is refused (`bad_plugin`) when it holds more than 4096 files and folders, a source that isn't a regular file, a source over 4 MiB, or sources over 32 MiB in all.
- `:uninstall <name>` removes the entry and closes the plugin's panels and commands at once. Its folder stays.
- `:plugins` lists what is installed; a folder plugin whose files changed since install shows `changed`.

Limits worth knowing: a plugin's call to the game waits 100 ms and the user's own command 10 s in all, however many requests it makes; a plugin's call waiting on the machine (a child, the network, a file) fails at 30 s even when its schedule stops; and a panel's title can't hold control, bidirectional or zero-width characters (`bad_argument`). Text from a game or a plugin (errors, answers) is shown with such characters escaped (`\n`, `\u{202e}`), and a plugin's `println!` is logged under its name, so it can't forge the editor's answers.

Start with `--no-plugins` if a plugin holds the editor up.

## Next

The [API page](/editor/api/) lists every call, command and event a plugin can use.
