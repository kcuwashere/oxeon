//! The inspector, as a panel: the selected entity's components and their
//! values, read-only (docs/editor/API.md, "The selection", "Reading an
//! entity"). Select an entity with `:select 12v0` (or `:select #id`).
//!
//! An example plugin, written against the API every plugin gets, to copy
//! and change. It shows how a panel follows the selection:
//!
//! - `ui.panel` makes the panel, from a system, in the right dock;
//! - `core.selection_changed` marks the rows stale, and `selection.get`
//!   says what is selected: the first entity is shown;
//! - one `world.get` reads every component of it, by full type path; the
//!   panel names each by the last part of its path (`Transform`), sorted,
//!   one line per field below it (fields come sorted by name: the core's
//!   JSON keeps no order); those the game couldn't give are listed last,
//!   muted, with why;
//! - the edit log's and the sessions' events, and `core.theme_changed`,
//!   mark the rows stale too; the game changes values every frame without
//!   telling the editor (watches come later), so they're also read again
//!   every second;
//! - rows are made only for what shows: the first 80 lines, and a line
//!   counting the rest; a long value is cut;
//! - colours and sizes are the theme's tokens (`Res<editor::Theme>`).
//!
//! It needs `read` (`selection.get`, `world.get`, and hearing the events).

use bevy::prelude::*;

/// The panel's name, in the plugin's namespace: `inspector.entity`.
const PANEL: &str = "entity";
/// The lines shown; the rest are counted in a line of their own.
const SHOWN: usize = 80;
/// The longest value shown, in characters; a longer one is cut.
const MAX_VALUE: usize = 80;
/// How often the entity is read again, in seconds, without an event.
const EVERY: f32 = 1.0;

#[derive(Resource, Default)]
struct Inspector {
    /// The panel's node, once made.
    panel: Option<Entity>,
    /// The panel couldn't be made: said once, not tried again.
    failed: bool,
    /// The selection, a session, an edit or the theme changed since the
    /// rows were made.
    stale: bool,
    /// When the entity was last read, in seconds since the editor started.
    read_at: f32,
}

/// The node holding the rows, made again on each refresh.
#[derive(Component)]
struct Rows;

/// How a line is shown.
#[derive(Clone, Copy, PartialEq)]
enum Tone {
    /// The entity, and a component's values.
    Text,
    /// A component's name.
    Accent,
    /// Nothing selected, counts, and components that couldn't be read.
    Muted,
    /// Why the entity couldn't be read.
    Warning,
}

struct Line {
    text: String,
    tone: Tone,
}

fn line(text: String, tone: Tone) -> Line {
    Line { text, tone }
}

fn selected(_: On<SelectionChanged>, mut inspector: ResMut<Inspector>) {
    inspector.stale = true;
}

fn detached(_: On<SessionDetached>, mut inspector: ResMut<Inspector>) {
    inspector.stale = true;
}

fn lost(_: On<SessionLost>, mut inspector: ResMut<Inspector>) {
    inspector.stale = true;
}

/// An edit changes a value.
fn applied(_: On<EditApplied>, mut inspector: ResMut<Inspector>) {
    inspector.stale = true;
}

fn reverted(_: On<EditReverted>, mut inspector: ResMut<Inspector>) {
    inspector.stale = true;
}

fn dropped(_: On<EventsDropped>, mut inspector: ResMut<Inspector>) {
    inspector.stale = true;
}

fn restyle(_: On<ThemeChanged>, mut inspector: ResMut<Inspector>) {
    inspector.stale = true;
}

/// Makes the panel the first time, and its rows again when they're stale
/// or a second old.
fn refresh(
    mut inspector: ResMut<Inspector>,
    theme: Res<editor::Theme>,
    time: Res<Time>,
    rows: Query<Entity, With<Rows>>,
    mut commands: Commands,
) {
    if inspector.failed {
        return;
    }
    if inspector.panel.is_none() {
        match editor::ui::panel(PANEL, "Inspector", "right") {
            Ok(panel) => {
                inspector.panel = Some(panel.entity);
                inspector.stale = true;
            }
            Err(e) => {
                warn!("inspector: no panel: {}: {}", e.code, e.message);
                inspector.failed = true;
                return;
            }
        }
    }
    let now = time.elapsed_secs();
    if !inspector.stale && now - inspector.read_at < EVERY {
        return;
    }
    inspector.stale = false;
    inspector.read_at = now;
    // An error is shown in the panel, and the entity read again in a
    // second, rather than logged every second.
    let lines = match read() {
        Ok(lines) => lines,
        Err(e) => vec![line(format!("{}: {}", e.code, e.message), Tone::Warning)],
    };
    for old in &rows {
        commands.entity(old).despawn();
    }
    let panel = match inspector.panel {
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
    for l in lines {
        let color = match l.tone {
            Tone::Text => theme.text,
            Tone::Accent => theme.accent,
            Tone::Muted => theme.text_muted,
            Tone::Warning => theme.warning,
        };
        commands.spawn((Text::new(l.text), font.clone(), TextColor(color), ChildOf(container)));
    }
}

/// The panel's lines: the entity, then its components.
fn read() -> Result<Vec<Line>, editor::Error> {
    let selection = editor::selection::get()?;
    let session = selection.get("session").and_then(|s| s.as_u64());
    let entities = selection.get("entities");
    let first = entities.and_then(|e| e.at(0)).and_then(|e| e.as_u64());
    let (session, entity) = match (session, first) {
        (Some(session), Some(entity)) => (session as u32, entity),
        _ => return Ok(vec![line("Nothing selected".to_string(), Tone::Muted)]),
    };
    let data = editor::world::get(session, entity)?;
    let mut lines = vec![line(title(&data), Tone::Text)];
    let more = entities.map(|e| e.len()).unwrap_or(1) - 1;
    if more > 0 {
        lines.push(line(format!("and {} more selected", more), Tone::Muted));
    }
    components(&data, &mut lines);
    if lines.len() > SHOWN {
        let rest = lines.len() - SHOWN;
        lines.truncate(SHOWN);
        lines.push(line(format!("{} more lines not shown", rest), Tone::Muted));
    }
    Ok(lines)
}

/// The entity as the hierarchy names it: its name, then `#id` or `12v0`.
fn title(data: &editor::Json) -> String {
    let mut text = String::new();
    let name = data
        .get("components")
        .and_then(|c| c.get("bevy_ecs::name::Name"))
        .and_then(|n| n.as_str());
    if let Some(name) = name {
        text.push_str(name);
        text.push(' ');
    }
    match data.get("id").and_then(|i| i.as_str()) {
        Some(id) => {
            text.push('#');
            text.push_str(id);
        }
        None => text.push_str(data.get("display").and_then(|d| d.as_str()).unwrap_or("?")),
    }
    text
}

/// Each component by its short name, sorted, its fields below it; then
/// those that couldn't be read, with why.
fn components(data: &editor::Json, lines: &mut Vec<Line>) {
    let empty = editor::Json::Object(Vec::new());
    let read = match data.get("components").unwrap_or(&empty) {
        editor::Json::Object(fields) => fields,
        _ => return,
    };
    let mut order: Vec<(String, usize)> = Vec::new();
    for i in 0..read.len() {
        order.push((short(&read[i].0), i));
    }
    order.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, i) in order {
        lines.push(line(name, Tone::Accent));
        let value = &read[i].1;
        match value {
            editor::Json::Object(fields) if !fields.is_empty() => {
                for (field, value) in fields {
                    lines.push(line(format!("  {}: {}", field, shown(value)), Tone::Text));
                }
            }
            _ => lines.push(line(format!("  {}", shown(value)), Tone::Text)),
        }
    }
    if let Some(editor::Json::Object(skipped)) = data.get("skipped") {
        for (path, why) in skipped {
            let why = cut(why.as_str().unwrap_or("not readable").to_string());
            lines.push(line(format!("{}: {}", short(path), why), Tone::Muted));
        }
    }
}

/// A type path's last part, its generic arguments kept:
/// `bevy_transform::components::transform::Transform` is `Transform`.
fn short(path: &str) -> String {
    let (head, generics) = match path.find('<') {
        Some(at) => (&path[..at], &path[at..]),
        None => (path, ""),
    };
    let name = match head.rfind("::") {
        Some(at) => &head[at + 2..],
        None => head,
    };
    format!("{}{}", name, generics)
}

/// A value on one line, cut past [`MAX_VALUE`] characters.
fn shown(value: &editor::Json) -> String {
    let mut text = String::new();
    write(value, &mut text);
    cut(text)
}

/// `text`, cut past [`MAX_VALUE`] characters.
fn cut(text: String) -> String {
    if text.chars().count() > MAX_VALUE {
        let mut cut: String = text.chars().take(MAX_VALUE - 1).collect();
        cut.push('…');
        return cut;
    }
    text
}

/// JSON as people read it: `[1, 2]`, `{ x: 1, y: 2 }`, strings quoted.
fn write(value: &editor::Json, out: &mut String) {
    match value {
        editor::Json::Object(fields) => {
            if fields.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{ ");
            let mut first = true;
            for (key, item) in fields {
                if !first {
                    out.push_str(", ");
                }
                first = false;
                out.push_str(key);
                out.push_str(": ");
                write(item, out);
            }
            out.push_str(" }");
        }
        editor::Json::Array(items) => {
            out.push('[');
            let mut first = true;
            for item in items {
                if !first {
                    out.push_str(", ");
                }
                first = false;
                write(item, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_text()),
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Inspector>();
    app.add_observer(selected);
    app.add_observer(detached);
    app.add_observer(lost);
    app.add_observer(applied);
    app.add_observer(reverted);
    app.add_observer(dropped);
    app.add_observer(restyle);
    app.add_systems(Update, refresh);
}
