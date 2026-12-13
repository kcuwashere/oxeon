//! The hierarchy, as a panel: the attached game's entities as a tree, each
//! under its parent, with its name and how to name it on the command line
//! (`#id` for a stable id, else `12v0`) (docs/editor/API.md, "Listing
//! entities").
//!
//! An example plugin, written against the API every plugin gets, to copy
//! and change. It shows how a panel follows a game:
//!
//! - `ui.panel` makes the panel, from a system, in the left dock;
//! - `world.entities_page` reads the entities (names, stable ids, parents)
//!   a page of 500 a frame, collecting them in the plugin; when the last
//!   page has come (`truncated` 0) the selection is read the same way and
//!   the tree is built once from all of them, so the panel shows the last
//!   complete tree while a long read goes on, never a partial one. (Each
//!   page is read from the game's list as it is then: entities spawned or
//!   despawned between pages can shift the pages, so a tree of a game that
//!   changes meanwhile can miss or repeat a row until the next read.)
//!   `session.list` finds the game the command line works on (the newest
//!   still attached);
//! - the sessions' and the edit log's events, and `core.theme_changed`,
//!   mark the rows stale, as in the edit log; the game spawns and despawns
//!   without telling the editor (watches come later), so the tree is also
//!   read again every second;
//! - rows are made only for what shows: the first 50 lines, and a line
//!   counting the rest;
//! - each entity's row is a button (Bevy UI's `Button`): pressing it
//!   (Bevy's `Activate`, heard by one observer) selects the entity with
//!   `selection.set`; the selected rows have the theme's `selection`
//!   background, and `core.selection_changed` marks the rows stale;
//! - colours and sizes are the theme's tokens (`Res<editor::Theme>`).
//!
//! It needs `read` (`world.entities`, `session.list`, `selection.get` and
//! `selection.set`, and hearing the sessions', the log's and the
//! selection's events).

use bevy::prelude::*;
use bevy::ui_widgets::{Activate, Button};
use std::collections::{HashMap, HashSet};

/// The panel's name, in the plugin's namespace: `hierarchy.tree`.
const PANEL: &str = "tree";
/// The entities shown; the rest are counted in a line of their own.
const SHOWN: usize = 50;
/// How often the tree is read again, in seconds, without an event.
const EVERY: f32 = 1.0;
/// Entities (and selected ones) read a page a frame: the most a call takes.
const PAGE: u64 = 500;
/// Deeper than this, lines are indented no further.
const MAX_INDENT: usize = 8;

#[derive(Resource, Default)]
struct Tree {
    /// The panel's node, once made.
    panel: Option<Entity>,
    /// The panel couldn't be made: said once, not tried again.
    failed: bool,
    /// A session, an edit or the theme changed since the rows were made.
    stale: bool,
    /// When the last read began, in seconds since the editor started.
    read_at: f32,
    /// A read is going on, a page a frame.
    reading: bool,
    /// The session being read, and whether its entities are all read (the
    /// selection's pages come next).
    session: u32,
    entities_done: bool,
    /// What the read has so far: entities in the game's order, selected ones.
    pending: Vec<Row>,
    selection: Vec<u64>,
}

/// An entity as listed. (`parent` is 0 for none: no entity's bits are 0.)
struct Row {
    entity: u64,
    parent: u64,
    name: String,
    id: String,
    display: String,
}

/// The node holding the rows, made again on each refresh.
#[derive(Component)]
struct Rows;

/// An entity's row: pressing it selects the entity. (A plugin's own
/// components hold numbers, not strings: the row keeps the entity's bits.)
#[derive(Component)]
struct Pick {
    session: u32,
    entity: u64,
}

/// How a line is shown.
#[derive(Clone, Copy, PartialEq)]
enum Tone {
    /// An entity with a name or a stable id.
    Text,
    /// The summary, the count of the rest, and entities with neither.
    Muted,
    /// Why the tree couldn't be read.
    Warning,
}

struct Line {
    text: String,
    tone: Tone,
    /// The entity's row: its session and bits, and whether it's selected.
    pick: Option<(u32, u64)>,
    selected: bool,
}

fn line(text: String, tone: Tone) -> Line {
    Line { text, tone, pick: None, selected: false }
}

fn attached(_: On<SessionAttached>, mut tree: ResMut<Tree>) {
    tree.stale = true;
}

fn detached(_: On<SessionDetached>, mut tree: ResMut<Tree>) {
    tree.stale = true;
}

fn lost(_: On<SessionLost>, mut tree: ResMut<Tree>) {
    tree.stale = true;
}

/// An edit can change a name, or a parent.
fn applied(_: On<EditApplied>, mut tree: ResMut<Tree>) {
    tree.stale = true;
}

fn reverted(_: On<EditReverted>, mut tree: ResMut<Tree>) {
    tree.stale = true;
}

fn dropped(_: On<EventsDropped>, mut tree: ResMut<Tree>) {
    tree.stale = true;
}

fn restyle(_: On<ThemeChanged>, mut tree: ResMut<Tree>) {
    tree.stale = true;
}

/// The selection changed (here or anywhere else): the rows show it.
fn selected(_: On<SelectionChanged>, mut tree: ResMut<Tree>) {
    tree.stale = true;
}

/// A row pressed: its entity becomes the selection. (Presses of other
/// buttons, and of other plugins' (out of this plugin's reach), aren't
/// rows.) The call makes `core.selection_changed`, which marks the rows
/// stale; a refusal (the session detached since) is logged.
fn pick(press: On<Activate>, picks: Query<&Pick>) {
    let Ok(pick) = picks.get(press.entity) else {
        return;
    };
    if let Err(e) = editor::selection::set(pick.session, vec![pick.entity]) {
        warn!("hierarchy: can't select: {}: {}", e.code, e.message);
    }
}

/// Makes the panel the first time, and its rows again when they're stale
/// or a second old.
fn refresh(
    mut tree: ResMut<Tree>,
    theme: Res<editor::Theme>,
    time: Res<Time>,
    rows: Query<Entity, With<Rows>>,
    mut commands: Commands,
) {
    if tree.failed {
        return;
    }
    if tree.panel.is_none() {
        match editor::ui::panel(PANEL, "Hierarchy", "left") {
            Ok(panel) => {
                tree.panel = Some(panel.entity);
                tree.stale = true;
            }
            Err(e) => {
                warn!("hierarchy: no panel: {}: {}", e.code, e.message);
                tree.failed = true;
                return;
            }
        }
    }
    let now = time.elapsed_secs();
    if !tree.reading {
        if !tree.stale && now - tree.read_at < EVERY {
            return;
        }
        tree.stale = false;
        tree.read_at = now;
        tree.reading = true;
        tree.entities_done = false;
        tree.pending = Vec::new();
        tree.selection = Vec::new();
        match current() {
            Ok(Some(session)) => tree.session = session,
            Ok(None) => {
                tree.reading = false;
                tree.session = 0;
            }
            Err(e) => {
                tree.reading = false;
                tree.session = 0;
                warn!("hierarchy: {}: {}", e.code, e.message);
            }
        }
    }
    // One page a frame (the last entities' page and the first selection's
    // together). An error is shown in the panel, and the tree read again
    // in a second (a game slow to answer, say), rather than logged every
    // second.
    let lines = if tree.session == 0 {
        tree.reading = false;
        vec![line("No game attached".to_string(), Tone::Muted)]
    } else {
        match step(&mut tree) {
            Ok(false) => return,
            Ok(true) => {
                tree.reading = false;
                let rows = std::mem::take(&mut tree.pending);
                let selected: HashSet<u64> = tree.selection.iter().copied().collect();
                let lines = lines_of(&rows, &selected, tree.session);
                tree.selection = Vec::new();
                lines
            }
            Err(e) => {
                tree.reading = false;
                tree.pending = Vec::new();
                vec![line(format!("{}: {}", e.code, e.message), Tone::Warning)]
            }
        }
    };
    for old in &rows {
        commands.entity(old).despawn();
    }
    let panel = match tree.panel {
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
            Tone::Muted => theme.text_muted,
            Tone::Warning => theme.warning,
        };
        let row = commands
            .spawn((Text::new(l.text), font.clone(), TextColor(color), ChildOf(container)))
            .id();
        if let Some((session, entity)) = l.pick {
            commands.entity(row).insert((Button, Pick { session, entity }));
        }
        if l.selected {
            commands.entity(row).insert(BackgroundColor(theme.selection));
        }
    }
}

/// One page more of the read: true when everything is read.
fn step(tree: &mut Tree) -> Result<bool, editor::Error> {
    if !tree.entities_done {
        let offset = tree.pending.len() as u64;
        let page = editor::world::entities_page(tree.session, offset, PAGE)?;
        let empty = editor::Json::Array(Vec::new());
        let rows = page.get("rows").unwrap_or(&empty);
        for i in 0..rows.len() {
            if let Some(row) = rows.at(i) {
                tree.pending.push(Row {
                    entity: entity(row).unwrap_or(0),
                    parent: row.get("parent").and_then(|p| p.as_u64()).unwrap_or(0),
                    name: row.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(),
                    id: row.get("id").and_then(|n| n.as_str()).unwrap_or("").to_string(),
                    display: row.get("display").and_then(|d| d.as_str()).unwrap_or("?").to_string(),
                });
            }
        }
        let truncated = page.get("truncated").and_then(|t| t.as_u64()).unwrap_or(0);
        if truncated != 0 && rows.len() > 0 {
            return Ok(false);
        }
        tree.entities_done = true;
    }
    let offset = tree.selection.len() as u64;
    let page = editor::selection::get_page(offset, PAGE)?;
    if page.get("session").and_then(|s| s.as_u64()) != Some(tree.session as u64) {
        return Ok(true);
    }
    let empty = editor::Json::Array(Vec::new());
    let list = page.get("entities").unwrap_or(&empty);
    for i in 0..list.len() {
        if let Some(e) = list.at(i).and_then(|e| e.as_u64()) {
            tree.selection.push(e);
        }
    }
    let truncated = page.get("truncated").and_then(|t| t.as_u64()).unwrap_or(0);
    Ok(truncated == 0 || list.len() == 0)
}

/// The panel's lines: a summary, then the tree; the selected entities
/// (of this session) show as such, each line picks its entity.
fn lines_of(rows: &Vec<Row>, selected: &HashSet<u64>, session: u32) -> Vec<Line> {
    let mut lines = tree_lines(rows);
    for l in lines.iter_mut() {
        if let Some((_, entity)) = l.pick {
            l.pick = Some((session, entity));
            l.selected = selected.contains(&entity);
        }
    }
    lines
}

/// The game the command line works on: the newest session still attached.
fn current() -> Result<Option<u32>, editor::Error> {
    let sessions = editor::session::list()?;
    let mut i = sessions.len();
    while i > 0 {
        i -= 1;
        if let Some(session) = sessions.at(i) {
            if session.get("state").and_then(|s| s.as_str()) == Some("attached") {
                return Ok(session.get("id").and_then(|id| id.as_u64()).map(|id| id as u32));
            }
        }
    }
    Ok(None)
}

/// The tree's lines, depth first, each entity under its parent, children
/// in the list's order (by index). An entity whose parent isn't listed is
/// a root.
fn tree_lines(rows: &Vec<Row>) -> Vec<Line> {
    let count = rows.len();
    let mut listed: HashSet<u64> = HashSet::new();
    for row in rows.iter() {
        listed.insert(row.entity);
    }
    let mut children: HashMap<u64, Vec<usize>> = HashMap::new();
    let mut roots: Vec<usize> = Vec::new();
    for i in 0..count {
        let parent = rows[i].parent;
        if parent != 0 && listed.contains(&parent) {
            children.entry(parent).or_insert_with(Vec::new).push(i);
        } else {
            roots.push(i);
        }
    }

    let total = count as u64;
    let mut lines = vec![line(summary(total), Tone::Muted)];
    // A stack of (row, depth), the next to show on top.
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for &i in roots.iter().rev() {
        stack.push((i, 0));
    }
    let mut shown = 0;
    while shown < SHOWN {
        let (i, depth) = match stack.pop() {
            Some(next) => next,
            None => break,
        };
        let row = &rows[i];
        lines.push(describe(row, depth));
        shown += 1;
        if let Some(kids) = children.get(&row.entity) {
            for &kid in kids.iter().rev() {
                stack.push((kid, depth + 1));
            }
        }
    }
    // (Rows that no root leads to, in a cycle of parents a game can't
    // make, are counted here too.)
    if total > shown as u64 {
        lines.push(line(format!("{} more not shown", total - shown as u64), Tone::Muted));
    }
    lines
}

fn entity(row: &editor::Json) -> Option<u64> {
    row.get("entity").and_then(|e| e.as_u64())
}

fn summary(count: u64) -> String {
    match count {
        1 => "1 entity".to_string(),
        n => format!("{} entities", n),
    }
}

/// An entity's line, indented by its depth: its name, then how the
/// command line names it, `#id` or `12v0` (`Score #score`,
/// `Centre mark 5v0`). One with neither name nor stable id is muted.
fn describe(row: &Row, depth: usize) -> Line {
    let mut text = "  ".repeat(depth.min(MAX_INDENT));
    let named = !row.name.is_empty();
    let has_id = !row.id.is_empty();
    if named {
        text.push_str(&row.name);
        text.push(' ');
    }
    if has_id {
        text.push('#');
        text.push_str(&row.id);
    } else {
        text.push_str(&row.display);
    }
    let tone = if !named && !has_id { Tone::Muted } else { Tone::Text };
    let mut l = line(text, tone);
    // The session is filled in by `lines_of`.
    l.pick = Some((0, row.entity));
    l
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Tree>();
    app.add_observer(attached);
    app.add_observer(detached);
    app.add_observer(lost);
    app.add_observer(applied);
    app.add_observer(reverted);
    app.add_observer(dropped);
    app.add_observer(restyle);
    app.add_observer(selected);
    app.add_observer(pick);
    app.add_systems(Update, refresh);
}
