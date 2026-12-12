//! The editor's UI (docs/editor/API.md, "UI"), headless: the core's frame
//! and a panel per `ui.panel`, read from the world as a node tree. A plugin
//! builds its UI under its own panel, and can't reach the core's nodes or
//! another plugin's panel.

use std::path::{Path, PathBuf};

use bevy_app::App;
use bevy_ecs::hierarchy::{ChildOf, Children};
use bevy_ecs::message::{Message, Messages};
use bevy_ecs::prelude::*;
use bevy_ui::widget::Text;
use bevy_ui::{Display, Node};
use oxeon::{HiddenFromMods, ModLog, ModReport, OwnedByMod};
use oxeon_editor::{ApiError, Editor};
use oxeon_editor_app::{Core, Frame};
use serde_json::Value;

fn folder(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("ui-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn manifest(name: &str, grants: &str) -> String {
    format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\neditor = [{grants}]\n"
    )
}

/// Writes plugin `name` into `root/name`, with `lib` as its `src/lib.ox`,
/// and installs it.
fn plugin(editor: &mut Editor, root: &Path, name: &str, lib: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("Oxeon.toml"), manifest(name, "")).unwrap();
    std::fs::write(
        dir.join("src/lib.ox"),
        format!("use bevy::prelude::*;\n\n{lib}"),
    )
    .unwrap();
    editor
        .run_line(&format!(":install \"{}\"", dir.display()))
        .unwrap();
    dir
}

fn drain<M: Message + Clone>(app: &mut App) -> Vec<M> {
    app.world_mut()
        .resource_mut::<Messages<M>>()
        .drain()
        .collect()
}

/// The app, started and run `frames` frames: what the plugins logged and
/// the reports.
fn start(editor: Editor, frames: usize) -> (App, Vec<(String, String)>, Vec<ModReport>) {
    let mut app = oxeon_editor_app::app(editor);
    app.finish();
    app.cleanup();
    let (mut logs, mut reports) = (Vec::new(), Vec::new());
    for _ in 0..frames {
        app.update();
        logs.extend(
            drain::<ModLog>(&mut app)
                .into_iter()
                .map(|log| (log.name, log.text)),
        );
        reports.extend(drain::<ModReport>(&mut app));
    }
    (app, logs, reports)
}

fn line(app: &mut App, line: &str) -> Result<Value, ApiError> {
    app.world_mut().resource_mut::<Core>().editor.run_line(line)
}

fn children(app: &App, e: Entity) -> Vec<Entity> {
    app.world()
        .get::<Children>(e)
        .map(|c| c.to_vec())
        .unwrap_or_default()
}

fn text(app: &App, e: Entity) -> Option<String> {
    app.world().get::<Text>(e).map(|t| t.0.clone())
}

fn display(app: &App, e: Entity) -> Display {
    app.world().get::<Node>(e).unwrap().display
}

/// The panel named `name`, as `:panels` lists it: its entity.
fn panel(app: &mut App, name: &str) -> Option<Entity> {
    let panels = line(app, ":panels").unwrap();
    panels
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .map(|p| Entity::from_bits(p["entity"].as_u64().unwrap()))
}

/// A plugin making a panel with a line of text in it, and counting the
/// texts its queries see.
const ALPHA: &str = r#"
fn setup(mut commands: Commands) {
    let panel = editor::ui::panel("main", "Alpha", "left").unwrap();
    commands.entity(panel.entity).with_children(|c| {
        c.spawn(Text::new("hello"));
    });
}

fn texts(q: Query<&Text>) {
    let mut n = 0;
    for _ in &q {
        n += 1;
    }
    info!("texts {}", n);
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
    app.add_systems(Update, texts);
}
"#;

/// A plugin's panel is a node in its dock, under the core's title row,
/// with the plugin's nodes under it; the core's nodes are hidden from the
/// plugin's queries. The user hides and shows it.
#[test]
fn a_plugins_panel_appears_in_its_dock() {
    let root = folder("dock");
    let mut editor = Editor::with_config(root.join("config"));
    plugin(&mut editor, &root, "alpha", ALPHA);
    let (mut app, logs, reports) = start(editor, 3);

    let entity = panel(&mut app, "alpha.main").unwrap_or_else(|| panic!("{logs:?} {reports:?}"));
    let frame = app.world().resource::<Frame>();
    let (left, right, bottom) = (frame.left, frame.right, frame.bottom);
    let outer = app.world().get::<ChildOf>(entity).unwrap().parent();
    assert_eq!(app.world().get::<ChildOf>(outer).unwrap().parent(), left);
    assert_eq!(display(&app, left), Display::Flex);
    assert_eq!(display(&app, right), Display::None);
    assert_eq!(display(&app, bottom), Display::None);
    // The core's title row, then the plugin's node.
    let rows = children(&app, outer);
    assert_eq!(rows.len(), 2);
    assert_eq!(text(&app, rows[0]).as_deref(), Some("Alpha"));
    assert!(app.world().get::<HiddenFromMods>(rows[0]).is_some());
    assert_eq!(rows[1], entity);
    assert_eq!(
        app.world().get::<OwnedByMod>(entity),
        Some(&OwnedByMod("alpha".to_owned()))
    );
    let mine = children(&app, entity);
    assert_eq!(mine.len(), 1);
    assert_eq!(text(&app, mine[0]).as_deref(), Some("hello"));
    // Its own text only: not the title's, nor the command line's.
    assert!(logs.iter().any(|(_, t)| t == "texts 1"), "{logs:?}");
    assert!(logs.iter().all(|(_, t)| t == "texts 1"), "{logs:?}");

    line(&mut app, ":hide alpha.main").unwrap();
    app.update();
    assert_eq!(display(&app, outer), Display::None);
    assert_eq!(display(&app, left), Display::None);
    assert_eq!(children(&app, entity).len(), 1);
    line(&mut app, ":show alpha.main").unwrap();
    app.update();
    assert_eq!(display(&app, outer), Display::Flex);
    assert_eq!(display(&app, left), Display::Flex);
    assert_eq!(
        line(&mut app, ":hide nothing.here").unwrap_err().code,
        "no_panel"
    );
}

/// Another plugin can't put nodes under a plugin's panel, nor despawn it
/// or its nodes; no plugin can put nodes under the core's own, nor
/// despawn them. Each call is refused before its commands apply.
#[test]
fn a_plugin_cant_reach_the_cores_nodes_or_another_plugins() {
    let root = folder("reach");
    let mut editor = Editor::with_config(root.join("config"));
    plugin(&mut editor, &root, "alpha", ALPHA);
    let beta = r#"
fn alphas() -> Option<Entity> {
    for p in editor::ui::panels().unwrap() {
        if p.name == "alpha.main" {
            return Some(p.entity);
        }
    }
    None
}

fn under_alpha(mut commands: Commands) {
    if let Some(alpha) = alphas() {
        commands.spawn((Text::new("beta's"), ChildOf(alpha)));
    }
}

fn despawn_alpha(mut commands: Commands) {
    if let Some(alpha) = alphas() {
        commands.entity(alpha).despawn();
    }
}

fn despawn_alphas_text(q: Query<(Entity, &ChildOf), With<Text>>, mut commands: Commands) {
    if let Some(alpha) = alphas() {
        for (e, parent) in &q {
            if parent.parent() == alpha {
                commands.entity(e).despawn();
            }
        }
    }
}

fn under_core(q: Query<(Entity, &ChildOf)>, mut commands: Commands) {
    if let Some(alpha) = alphas() {
        if let Ok((_, outer)) = q.get(alpha) {
            commands.spawn((Text::new("beta's"), ChildOf(outer.parent())));
        }
    }
}

fn despawn_core(q: Query<(Entity, &ChildOf)>, mut commands: Commands) {
    if let Some(alpha) = alphas() {
        if let Ok((_, outer)) = q.get(alpha) {
            commands.entity(outer.parent()).despawn();
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, (under_alpha, despawn_alpha, despawn_alphas_text, under_core, despawn_core));
}
"#;
    plugin(&mut editor, &root, "beta", beta);
    let (mut app, logs, reports) = start(editor, 4);

    let mut refused: Vec<String> = reports
        .iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) if f.name == "beta" => {
                assert!(f.error.contains("out of this mod's reach"), "{f:?}");
                Some(f.system.clone())
            }
            _ => None,
        })
        .collect();
    refused.sort();
    assert_eq!(
        refused,
        [
            "despawn_alpha",
            "despawn_alphas_text",
            "despawn_core",
            "under_alpha",
            "under_core"
        ],
        "{logs:?} {reports:?}"
    );
    // Nothing changed.
    let entity = panel(&mut app, "alpha.main").unwrap();
    let mine = children(&app, entity);
    assert_eq!(mine.len(), 1);
    assert_eq!(text(&app, mine[0]).as_deref(), Some("hello"));
    let outer = app.world().get::<ChildOf>(entity).unwrap().parent();
    assert_eq!(children(&app, outer).len(), 2);
    // Alpha's panel stays: only beta failed.
    assert!(
        reports
            .iter()
            .all(|r| !matches!(r, ModReport::Failed(f) if f.name == "alpha")),
        "{reports:?}"
    );
}

/// A plugin's panel goes when the plugin fails; a refused plugin has none.
#[test]
fn a_panel_goes_when_its_plugin_fails_or_is_refused() {
    let root = folder("fails");
    let mut editor = Editor::with_config(root.join("config"));
    let failing = r#"
fn setup(mut commands: Commands) {
    let panel = editor::ui::panel("main", "Doomed", "right").unwrap();
    commands.spawn((Text::new("soon gone"), ChildOf(panel.entity)));
}

fn fail(q: Query<&Text>) {
    for t in &q {
        if t.as_str() == "soon gone" {
            panic!("broken");
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
    app.add_systems(Update, fail);
}
"#;
    plugin(&mut editor, &root, "doomed", failing);
    let refused = plugin(
        &mut editor,
        &root,
        "refused",
        ALPHA.replace("main", "other").as_str(),
    );
    // It asks for more than was approved: refused at start.
    std::fs::write(refused.join("Oxeon.toml"), manifest("refused", "\"read\"")).unwrap();
    let (mut app, logs, reports) = start(editor, 4);

    assert!(
        reports
            .iter()
            .any(|r| matches!(r, ModReport::Failed(f) if f.name == "doomed" && f.error.contains("broken"))),
        "{logs:?} {reports:?}"
    );
    assert_eq!(line(&mut app, ":panels").unwrap(), Value::Array(Vec::new()));
    let frame = app.world().resource::<Frame>();
    let (left, right) = (frame.left, frame.right);
    assert!(children(&app, right).is_empty());
    assert!(children(&app, left).is_empty());
    assert_eq!(display(&app, right), Display::None);
    let texts = app
        .world_mut()
        .query::<&Text>()
        .iter(app.world())
        .map(|t| t.0.clone())
        .collect::<Vec<_>>();
    assert!(!texts.contains(&"soon gone".to_owned()), "{texts:?}");
}
