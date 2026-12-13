// The editor's own names, re-exported by the `editor` library when the
// editor's app builds a plugin: its bindings define them (the app's
// resources and events), so `oxeon check` and the language server, which
// don't have those bindings, leave this part out.

/// The current theme, a resource of the editor's world: a plugin's system
/// takes `Res<editor::Theme>` and styles its nodes with its tokens
/// (`BackgroundColor(theme.surface)`), never colours or sizes of its own.
pub use Theme;

/// The core's events, for a plugin's observers (`fn on_edit(e:
/// On<editor::EditApplied>)`): ids only, read with a call. Observing one
/// needs `read`, but `ThemeChanged` (read `Res<editor::Theme>`) none.
/// (They're the editor's, given as a game gives its events.)
pub use {EditApplied, EditReverted, EventsDropped, SelectionChanged, SessionAttached, SessionDetached, SessionLost, ThemeChanged};
