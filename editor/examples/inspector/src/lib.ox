//! The inspector, as a panel: the selected entity's components and their
//! values, numbers editable (docs/editor/API.md, "The selection", "Reading
//! an entity", "Editing the world: the edit log"). Select an entity in the
//! hierarchy, or with `:select 12v0` (or `:select #id`).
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
//! - a number, a string and a bool, and each number of a short list of
//!   them (a vector's `x`, `y`, `z`), has its own line with the value in
//!   an `editor::TextField`: click it, type, and Enter writes it with
//!   `world.set`, as `:set` does, so the edit is in the edit log and
//!   `:revert` undoes it (the editor edits the field, and the plugin hears
//!   `editor::TextSubmitted` with the value written in its field; a value
//!   that doesn't parse as the old one's kind is shown as an error and not
//!   sent); a number's line has a `-` and a `+` button too (Bevy UI's
//!   `Button`, heard through Bevy's `Activate`), which write it one step
//!   away. Both are done by the next refresh, from a system, and a refusal
//!   (`not_granted` without `edit`, a game's error) is shown above the
//!   entity for a few seconds; other values are set on the command line
//!   (`:set #id Transform.scale [2, 2, 2]`); while a field is being typed
//!   in the rows aren't made again (that would take the field away);
//! - rows are made only for what shows: the first 80 lines, and a line
//!   counting the rest; a long value is cut;
//! - colours and sizes are the theme's tokens (`Res<editor::Theme>`).
//!
//! It needs `edit` (`world.set`), which gives `read` (`selection.get`,
//! `world.get`, and hearing the events); approved `read` alone, it shows
//! the entity, and a press is refused.

use bevy::prelude::*;
use bevy::ui_widgets::{Activate, Button};

/// The panel's name, in the plugin's namespace: `inspector.entity`.
const PANEL: &str = "entity";
/// The lines shown; the rest are counted in a line of their own.
const SHOWN: usize = 80;
/// The longest value shown, in characters; a longer one is cut.
const MAX_VALUE: usize = 80;
/// How often the entity is read again, in seconds, without an event.
const EVERY: f32 = 1.0;
/// How far a press of `-` or `+` moves a number.
const STEP: f64 = 1.0;
/// How long a refused edit stays shown, in seconds, unless an event
/// refreshes the panel first.
const HOLD: f32 = 5.0;
/// The longest list of numbers given a line per number (a quaternion).
const MAX_VECTOR: usize = 4;
/// The longest string given a field, in bytes: what a field takes.
const MAX_TYPED: usize = 4096;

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
    /// A press to do in the next refresh.
    pending: Option<Nudge>,
    /// A field submitted, to write in the next refresh.
    submitted: Option<Entity>,
    /// Until when a refusal stays shown, in seconds since the editor
    /// started.
    hold_until: f32,
}

/// The node holding the rows, made again on each refresh.
#[derive(Component)]
struct Rows;

/// A `-` or `+` button: the number it changes, by the key of its
/// component's type path and field (a plugin's own components hold
/// numbers, not strings), and by how much.
#[derive(Component, Clone, Copy)]
struct Nudge {
    key: u64,
    by: f64,
}

/// A value's field: the value it edits, by the key of its component's
/// type path and field.
#[derive(Component, Clone, Copy)]
struct Edit {
    key: u64,
}

/// What a value's line edits: the component's full type path, the field
/// (`translation.1`; none for a component that is a number), and the
/// value shown.
struct Target {
    key: u64,
    component: String,
    field: Option<String>,
    value: editor::Json,
}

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
    /// The text; a value's line, its label (`  translation.1: `).
    text: String,
    tone: Tone,
    /// The value the line's field (and a number's buttons) change.
    target: Option<Target>,
}

fn line(text: String, tone: Tone) -> Line {
    Line { text, tone, target: None }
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

/// A `-` or `+` pressed: done by the next refresh. (Other buttons, and
/// other plugins' (out of this plugin's reach), aren't nudges.)
fn pressed(press: On<Activate>, nudges: Query<&Nudge>, mut inspector: ResMut<Inspector>) {
    let Ok(nudge) = nudges.get(press.entity) else {
        return;
    };
    inspector.pending = Some(*nudge);
    inspector.stale = true;
}

/// Enter in one of the panel's fields: written by the next refresh.
fn submitted(e: On<editor::TextSubmitted>, edits: Query<&Edit>, mut inspector: ResMut<Inspector>) {
    if edits.get(e.entity).is_ok() {
        inspector.submitted = Some(e.entity);
        inspector.stale = true;
    }
}

/// Makes the panel the first time, and its rows again when they're stale
/// or a second old.
fn refresh(
    mut inspector: ResMut<Inspector>,
    theme: Res<editor::Theme>,
    time: Res<Time>,
    rows: Query<Entity, With<Rows>>,
    fields: Query<(&editor::TextField, &Edit)>,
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
    // A field being typed in stays: the rows are made again once it's
    // done (Enter, Escape, or a click elsewhere).
    for (field, _) in &fields {
        if field.focused {
            return;
        }
    }
    let now = time.elapsed_secs();
    if !inspector.stale && (now - inspector.read_at < EVERY || now < inspector.hold_until) {
        return;
    }
    inspector.stale = false;
    inspector.read_at = now;
    let done = match (inspector.pending.take(), inspector.submitted.take()) {
        (Some(nudge), _) => Some(edit(nudge.key, None, nudge.by)),
        (None, Some(field)) => match fields.get(field) {
            Ok((field, e)) => Some(edit(e.key, Some(&field.value), 0.0)),
            Err(_) => None,
        },
        (None, None) => None,
    };
    let refused = match done {
        Some(Err(e)) => {
            inspector.hold_until = now + HOLD;
            Some(line(format!("{}: {}", e.code, e.message), Tone::Warning))
        }
        _ => None,
    };
    // An error is shown in the panel, and the entity read again in a
    // second, rather than logged every second.
    let mut lines = match read() {
        Ok(lines) => lines,
        Err(e) => vec![line(format!("{}: {}", e.code, e.message), Tone::Warning)],
    };
    if let Some(refused) = refused {
        lines.insert(0, refused);
    }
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
        let target = match l.target {
            Some(target) => target,
            None => {
                commands.spawn((Text::new(l.text), font.clone(), TextColor(color), ChildOf(container)));
                continue;
            }
        };
        let key = target.key;
        // A value's line: its label, its field, and a number's `-` and
        // `+`.
        let row = commands
            .spawn((
                Node {
                    flex_direction: FlexDirection::Row,
                    column_gap: Val::Px(theme.space[1]),
                    ..default()
                },
                ChildOf(container),
            ))
            .id();
        commands.spawn((Text::new(l.text), font.clone(), TextColor(color), ChildOf(row)));
        commands.spawn((
            editor::TextField::new(&raw(&target.value)),
            Edit { key },
            Node {
                padding: UiRect::horizontal(Val::Px(theme.space[1])),
                ..default()
            },
            BackgroundColor(theme.surface_raised),
            ChildOf(row),
        ));
        let number = match target.value {
            editor::Json::Number(_) => true,
            _ => false,
        };
        if !number {
            continue;
        }
        commands.spawn((
            Button,
            Nudge { key, by: -STEP },
            Node {
                padding: UiRect::horizontal(Val::Px(theme.space[1])),
                ..default()
            },
            BackgroundColor(theme.surface_raised),
            Text::new("-"),
            font.clone(),
            TextColor(theme.text),
            ChildOf(row),
        ));
        commands.spawn((
            Button,
            Nudge { key, by: STEP },
            Node {
                padding: UiRect::horizontal(Val::Px(theme.space[1])),
                ..default()
            },
            BackgroundColor(theme.surface_raised),
            Text::new("+"),
            font.clone(),
            TextColor(theme.text),
            ChildOf(row),
        ));
    }
}

/// The selection's session and first entity, if any.
fn first_selected() -> Result<Option<(u32, u64, usize)>, editor::Error> {
    let selection = editor::selection::get()?;
    let session = selection.get("session").and_then(|s| s.as_u64());
    let entities = selection.get("entities");
    // The first page of the selection, and how many come after it.
    let after = selection.get("truncated").and_then(|t| t.as_u64()).unwrap_or(0) as usize;
    let count = entities.map(|e| e.len()).unwrap_or(0) + after;
    let first = entities.and_then(|e| e.at(0)).and_then(|e| e.as_u64());
    match (session, first) {
        (Some(session), Some(entity)) => Ok(Some((session as u32, entity, count))),
        _ => Ok(None),
    }
}

/// Does a press or a field's Enter: reads the entity again, finds the
/// value by its key, and writes it (`typed`, parsed as the value's kind,
/// or one step `by` away) with `world.set` (the edit log's call). A value
/// gone since (the selection or the entity changed) is left.
fn edit(key: u64, typed: Option<&str>, by: f64) -> Result<(), editor::Error> {
    let (session, entity) = match first_selected()? {
        Some((session, entity, _)) => (session, entity),
        None => return Ok(()),
    };
    let data = editor::world::get(session, entity)?;
    let mut lines = Vec::new();
    components(&data, &mut lines);
    for l in lines {
        if let Some(target) = l.target {
            if target.key == key {
                let value = match typed {
                    Some(text) => parsed(&target.value, text)?,
                    None => match stepped(&target.value, by) {
                        Some(value) => value,
                        None => return Ok(()),
                    },
                };
                let field = match &target.field {
                    Some(field) => Some(field.as_str()),
                    None => None,
                };
                editor::world::set(session, entity, &target.component, field, value)?;
                return Ok(());
            }
        }
    }
    Ok(())
}

/// `value` moved by `by`: an integer (written without `.` or an exponent)
/// stays one, so the game's integer fields take it.
fn stepped(value: &editor::Json, by: f64) -> Option<editor::Json> {
    let text = match value {
        editor::Json::Number(text) => text,
        _ => return None,
    };
    if !text.contains('.') && !text.contains('e') && !text.contains('E') {
        if let Ok(n) = text.parse::<i64>() {
            // Past `i64`'s range: no step, rather than a panic.
            return n.checked_add(by as i64).map(|n| editor::Json::Number(n.to_string()));
        }
    }
    let n = text.parse::<f64>().ok()?;
    Some(editor::Json::Number(format!("{:?}", n + by)))
}

/// `text` as a value of `old`'s kind: an integer stays one (the game's
/// integer fields take nothing else), a number is finite, a bool is
/// `true` or `false`, a string is taken as typed. Otherwise an error the
/// panel shows, and nothing is sent.
fn parsed(old: &editor::Json, text: &str) -> Result<editor::Json, editor::Error> {
    let bad = |what: &str| editor::Error {
        code: "bad_value".to_string(),
        message: format!("`{}` isn't {}", cut(text.to_string()), what),
    };
    match old {
        editor::Json::Number(old) => {
            let typed = text.trim();
            if !old.contains('.') && !old.contains('e') && !old.contains('E') {
                return match typed.parse::<i64>() {
                    Ok(n) => Ok(editor::Json::Number(n.to_string())),
                    Err(_) => Err(bad("an integer")),
                };
            }
            match typed.parse::<f64>() {
                Ok(n) if n.is_finite() => Ok(editor::Json::Number(format!("{:?}", n))),
                _ => Err(bad("a number")),
            }
        }
        editor::Json::Bool(_) => match text.trim() {
            "true" => Ok(editor::Json::Bool(true)),
            "false" => Ok(editor::Json::Bool(false)),
            _ => Err(bad("`true` or `false`")),
        },
        _ => Ok(editor::Json::Str(text.to_string())),
    }
}

/// A value as its field holds it: a number as written, a string as it is
/// (not quoted), a bool as `true` or `false`.
fn raw(value: &editor::Json) -> String {
    match value {
        editor::Json::Str(text) => text.clone(),
        editor::Json::Bool(b) => b.to_string(),
        other => other.to_text(),
    }
}

/// The line's key: FNV-1a of the component's type path and the field,
/// apart by a byte no UTF-8 text has.
fn key(component: &str, field: Option<&str>) -> u64 {
    let mut hash = fnv(0xcbf29ce484222325, component.as_bytes());
    hash = fnv(hash, &[0xff]);
    if let Some(field) = field {
        hash = fnv(hash, field.as_bytes());
    }
    hash
}

fn fnv(mut hash: u64, bytes: &[u8]) -> u64 {
    for &byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// The panel's lines: the entity, then its components.
fn read() -> Result<Vec<Line>, editor::Error> {
    let (session, entity, count) = match first_selected()? {
        Some(first) => first,
        None => return Ok(vec![line("Nothing selected".to_string(), Tone::Muted)]),
    };
    let data = editor::world::get(session, entity)?;
    let mut lines = vec![line(title(&data), Tone::Text)];
    let more = count - 1;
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
        let (path, value) = &read[i];
        match value {
            editor::Json::Object(fields) if !fields.is_empty() => {
                for (field, value) in fields {
                    value_lines(path, Some(field), value, lines);
                }
            }
            _ => value_lines(path, None, value, lines),
        }
    }
    if let Some(editor::Json::Object(skipped)) = data.get("skipped") {
        for (path, why) in skipped {
            let why = cut(why.as_str().unwrap_or("not readable").to_string());
            lines.push(line(format!("{}: {}", short(path), why), Tone::Muted));
        }
    }
}

/// A value's lines: one, or one per number of a short list of numbers
/// (`translation.1`); a number's line edits it.
fn value_lines(component: &str, field: Option<&str>, value: &editor::Json, lines: &mut Vec<Line>) {
    if let editor::Json::Array(items) = value {
        let numbers = items.iter().all(|item| item.as_f64().is_some());
        if numbers && !items.is_empty() && items.len() <= MAX_VECTOR {
            for i in 0..items.len() {
                let path = match field {
                    Some(field) => format!("{}.{}", field, i),
                    None => i.to_string(),
                };
                value_line(component, Some(path.as_str()), &items[i], lines);
            }
            return;
        }
    }
    let editable = match value {
        editor::Json::Number(_) | editor::Json::Bool(_) => true,
        editor::Json::Str(text) => text.len() <= MAX_TYPED,
        _ => false,
    };
    if editable {
        value_line(component, field, value, lines);
        return;
    }
    let text = match field {
        Some(field) => format!("  {}: {}", field, shown(value)),
        None => format!("  {}", shown(value)),
    };
    lines.push(line(text, Tone::Text));
}

/// A value's line, its label `  translation.1: ` (the field shows the
/// value), with what its field and buttons change.
fn value_line(component: &str, field: Option<&str>, value: &editor::Json, lines: &mut Vec<Line>) {
    let text = match field {
        Some(field) => format!("  {}: ", field),
        None => "  ".to_string(),
    };
    let mut l = line(text, Tone::Text);
    l.target = Some(Target {
        key: key(component, field),
        component: component.to_string(),
        field: field.map(|f| f.to_string()),
        value: value.clone(),
    });
    lines.push(l);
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
    app.add_observer(pressed);
    app.add_observer(submitted);
    app.add_systems(Update, refresh);
}
