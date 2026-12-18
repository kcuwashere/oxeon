//! The edit log, as a panel: every edit made in this run of the editor,
//! newest first, with its number, its state, what it changed and from what
//! to what (docs/editor/API.md, "Editing the world: the edit log").
//!
//! An example plugin, written against the API every plugin gets, to copy
//! and change. It shows how a panel is made and kept current:
//!
//! - `ui.panel` makes the panel, from a system (a call from `plugin` is
//!   `unavailable`), in the bottom dock, where its long lines fit;
//! - the observers of the log's events (`core.edit_applied`,
//!   `core.edit_reverted`, and `core.events_dropped` when some were lost)
//!   and of `core.theme_changed` only mark the rows stale: events can come
//!   64 a frame, and a plugin has 64 calls a frame, so the rows are made
//!   again once, by a system, with two `log.list`s: one for the log's
//!   length (`limit` 0), one for the newest page (the log comes in pages
//!   of at most 500 entries, oldest first);
//! - colours and sizes are the theme's tokens (`Res<editor::Theme>`),
//!   never its own, and an entry's state is written out, not shown by its
//!   colour alone.
//!
//! It needs `read` (`log.list`, and hearing the log's events).

use bevy::prelude::*;

/// The panel's name, in the plugin's namespace: `edit_log.log`.
const PANEL: &str = "log";
/// The newest entries shown; the rest are counted in a line of their own
/// (a list of every entry would make rows for what doesn't show).
const SHOWN: usize = 50;
/// A value longer than this many characters is cut, with `...`.
const VALUE_WIDTH: usize = 32;

#[derive(Resource, Default)]
struct Log {
    /// The panel's node, once made.
    panel: Option<Entity>,
    /// The panel couldn't be made: said once, not tried again.
    failed: bool,
    /// The log (or the theme) changed since the rows were made.
    stale: bool,
}

/// The node holding the rows, made again on each refresh.
#[derive(Component)]
struct Rows;

fn applied(_: On<EditApplied>, mut log: ResMut<Log>) {
    log.stale = true;
}

fn reverted(_: On<EditReverted>, mut log: ResMut<Log>) {
    log.stale = true;
}

fn dropped(_: On<EventsDropped>, mut log: ResMut<Log>) {
    log.stale = true;
}

fn restyle(_: On<ThemeChanged>, mut log: ResMut<Log>) {
    log.stale = true;
}

/// Makes the panel the first time, and its rows again when they're stale.
fn refresh(mut log: ResMut<Log>, theme: Res<editor::Theme>, rows: Query<Entity, With<Rows>>, mut commands: Commands) {
    if log.failed {
        return;
    }
    if log.panel.is_none() {
        match editor::ui::panel(PANEL, "Edit log", "bottom") {
            Ok(panel) => {
                log.panel = Some(panel.entity);
                log.stale = true;
            }
            Err(e) => {
                warn!("edit log: no panel: {}: {}", e.code, e.message);
                log.failed = true;
                return;
            }
        }
    }
    if !log.stale {
        return;
    }
    let (entries, count) = match newest() {
        Ok(newest) => newest,
        Err(e) => {
            // Tried again next frame (a call over the frame's limits, say).
            warn!("edit log: {}: {}", e.code, e.message);
            return;
        }
    };
    log.stale = false;
    for old in &rows {
        commands.entity(old).despawn();
    }
    let panel = match log.panel {
        Some(panel) => panel,
        None => return,
    };
    let small = theme.font_size_small;
    let font = TextFont::from_font_size(small);
    let container = commands
        .spawn((
            Rows,
            Node {
                flex_direction: FlexDirection::Column,
                padding: UiRect::all(Val::Px(theme.space[1])),
                // Lines at the theme's line height.
                row_gap: Val::Px(small * (theme.line_height - 1.0)),
                ..default()
            },
            BackgroundColor(theme.surface),
            ChildOf(panel),
        ))
        .id();

    commands.spawn((Text::new(summary(count)), font.clone(), TextColor(theme.text_muted), ChildOf(container)));
    let mut i = entries.len();
    while i > 0 {
        i -= 1;
        if let Some(entry) = entries.at(i) {
            let state = entry.get("state").and_then(|s| s.as_str()).unwrap_or("");
            commands.spawn((
                Text::new(describe(entry)),
                font.clone(),
                TextColor(state_color(&theme, state)),
                ChildOf(container),
            ));
        }
    }
    if count > SHOWN {
        commands.spawn((
            Text::new(format!("{} earlier not shown", count - SHOWN)),
            font.clone(),
            TextColor(theme.text_muted),
            ChildOf(container),
        ));
    }
}

/// The newest `SHOWN` entries of the log, oldest first, and the log's
/// length: `truncated` past entry 0 of an empty page counts them all.
fn newest() -> Result<(editor::Json, usize), editor::Error> {
    let length = editor::log::list_page(0, 0)?;
    let count = length.get("truncated").and_then(|t| t.as_u64()).unwrap_or(0) as usize;
    let page = editor::log::list_page(count.saturating_sub(SHOWN) as u64, SHOWN as u64)?;
    let entries = page.get("entries").cloned().unwrap_or(editor::Json::Array(Vec::new()));
    Ok((entries, count))
}

fn summary(count: usize) -> String {
    match count {
        0 => "No edits yet".to_string(),
        1 => "1 edit".to_string(),
        n => format!("{} edits, newest first", n),
    }
}

/// An entry's line: `3 applied #score Transform.translation.1: 280.0 -> 100`,
/// or for a spawn (`world.spawn`) `4 applied spawned entity 4294967283`.
fn describe(entry: &editor::Json) -> String {
    let n = entry.get("n").and_then(|n| n.as_u64()).unwrap_or(0);
    let state = entry.get("state").and_then(|s| s.as_str()).unwrap_or("?");
    if entry.get("kind").and_then(|k| k.as_str()) == Some("spawn") {
        let bits = entry.get("entity").and_then(|e| e.as_u64()).unwrap_or(0);
        return format!("{} {} spawned entity {}", n, state, bits);
    }
    let mut what = String::new();
    if let Some(resource) = entry.get("resource").and_then(|r| r.as_str()) {
        what.push_str(short(resource));
    } else {
        match entry.get("id").and_then(|id| id.as_str()) {
            Some(id) => {
                what.push('#');
                what.push_str(id);
            }
            None => {
                let bits = entry.get("entity").and_then(|e| e.as_u64()).unwrap_or(0);
                what.push_str(&format!("entity {}", bits));
            }
        }
        if let Some(component) = entry.get("component").and_then(|c| c.as_str()) {
            what.push(' ');
            what.push_str(short(component));
        }
    }
    if let Some(field) = entry.get("field").and_then(|f| f.as_str()) {
        what.push('.');
        what.push_str(field);
    }
    let mut line = format!("{} {} {}: {} -> {}", n, state, what, value(entry.get("old")), value(entry.get("new")));
    if entry.get("kept").and_then(|k| k.as_bool()).unwrap_or(false) {
        line.push_str(" (kept)");
    }
    line
}

/// A type path's last segment: `Transform` for
/// `bevy_transform::components::transform::Transform`.
fn short(path: &str) -> &str {
    match path.rfind("::") {
        Some(at) => &path[at + 2..],
        None => path,
    }
}

/// A value as JSON, cut to `VALUE_WIDTH` characters.
fn value(v: Option<&editor::Json>) -> String {
    let text = match v {
        Some(v) => v.to_text(),
        None => "?".to_string(),
    };
    if text.chars().count() <= VALUE_WIDTH {
        return text;
    }
    let mut cut: String = text.chars().take(VALUE_WIDTH).collect();
    cut.push_str("...");
    cut
}

/// An entry's colour by its state, also written out in its line: applied
/// in the theme's text, reverted muted, and overwritten or unverified (not
/// in the game as made) as a warning.
fn state_color(theme: &editor::Theme, state: &str) -> Color {
    match state {
        "applied" => theme.text,
        "reverted" => theme.text_muted,
        _ => theme.warning,
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Log>();
    app.add_observer(applied);
    app.add_observer(reverted);
    app.add_observer(dropped);
    app.add_observer(restyle);
    app.add_systems(Update, refresh);
}
