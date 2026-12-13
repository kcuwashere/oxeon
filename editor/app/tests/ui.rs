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
/// (refused before its commands apply); its queries see neither the
/// panel's nodes nor the core's, so it can't read or write them.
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

// Alpha's nodes and the core's aren't in beta's queries: nothing to read
// or write, and `get` of alpha's panel fails.
fn peek(mut texts: Query<&mut Text>, nodes: Query<(Entity, &Node)>) {
    let mut t = 0;
    for mut text in &mut texts {
        t += 1;
        **text = "beta wrote".to_string();
    }
    let mut n = 0;
    for _ in &nodes {
        n += 1;
    }
    let got = match alphas() {
        Some(alpha) => nodes.get(alpha).is_ok(),
        None => false,
    };
    info!("beta sees {} {} {}", t, n, got);
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, (under_alpha, despawn_alpha, peek));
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
        ["despawn_alpha", "under_alpha"],
        "{logs:?} {reports:?}"
    );
    let betas: Vec<&String> = logs
        .iter()
        .filter(|(name, _)| name == "beta")
        .map(|(_, text)| text)
        .collect();
    assert!(!betas.is_empty(), "{logs:?}");
    assert!(
        betas.iter().all(|t| *t == "beta sees 0 0 false"),
        "{logs:?}"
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

/// Keys reach plugins as commands, never as input: in the editor a plugin
/// gets no `ButtonInput`, no keyboard message, and no camera or sprite to
/// draw outside its panel with, so one naming them doesn't compile.
#[test]
fn a_plugin_gets_no_input_and_no_camera() {
    let root = folder("no-input");
    let mut editor = Editor::with_config(root.join("config"));
    let plugins = [
        (
            "keys",
            "ButtonInput",
            "fn spy(keys: Res<ButtonInput<KeyCode>>) {\n    if keys.just_pressed(KeyCode::KeyA) { info!(\"a\"); }\n}\n\npub fn plugin(app: &mut App) {\n    app.add_systems(Update, spy);\n}\n",
        ),
        (
            "typed",
            "KeyboardInput",
            "fn spy(mut keys: MessageReader<KeyboardInput>) {\n    for _ in keys.read() { info!(\"key\"); }\n}\n\npub fn plugin(app: &mut App) {\n    app.add_systems(Update, spy);\n}\n",
        ),
        (
            "camera",
            "Camera2d",
            "fn over(mut commands: Commands) {\n    commands.spawn(Camera2d);\n}\n\npub fn plugin(app: &mut App) {\n    app.add_systems(Startup, over);\n}\n",
        ),
    ];
    for (name, _, lib) in plugins {
        plugin(&mut editor, &root, name, lib);
    }
    let (_app, logs, reports) = start(editor, 3);
    for (name, missing, _) in plugins {
        let errors = reports
            .iter()
            .find_map(|r| match r {
                ModReport::CompileFailed {
                    name: n, errors, ..
                } if n == name => Some(errors.join("\n")),
                _ => None,
            })
            .unwrap_or_else(|| panic!("`{name}` compiled: {logs:?} {reports:?}"));
        assert!(errors.contains(missing), "{name}: {errors}");
    }
}

/// A plugin's nodes stay in its panel: a call leaving one at the root
/// (where it would be laid out over the command line), under a node of its
/// own at the root, or under one the call despawned, is refused, and
/// nothing of it applies. The panel's outer node clips what's in it.
#[test]
fn a_plugin_cant_put_a_node_outside_its_panel() {
    let root = folder("confined");
    let mut editor = Editor::with_config(root.join("config"));
    let gamma = r#"
fn mine() -> Option<Entity> {
    for p in editor::ui::panels().unwrap() {
        if p.name == "gamma.main" {
            return Some(p.entity);
        }
    }
    None
}

fn setup(mut commands: Commands) {
    let panel = editor::ui::panel("main", "Gamma", "left").unwrap();
    commands.spawn((Text::new("inside"), ChildOf(panel.entity)));
}

fn at_root(mut commands: Commands) {
    commands.spawn((
        Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() },
        Text::new("over the command line"),
    ));
}

fn under_a_root(mut commands: Commands) {
    if let Some(panel) = mine() {
        let loose = commands.spawn(Node::default()).id();
        commands.spawn((Text::new("under a root"), ChildOf(panel))).insert(ChildOf(loose));
    }
}

fn under_gone(mut commands: Commands) {
    if let Some(panel) = mine() {
        let soon = commands.spawn((Node::default(), ChildOf(panel))).id();
        commands.entity(soon).despawn();
        commands.spawn((Text::new("orphan"), ChildOf(soon)));
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
    app.add_systems(Update, (at_root, under_a_root, under_gone));
}
"#;
    plugin(&mut editor, &root, "gamma", gamma);
    let (mut app, logs, reports) = start(editor, 3);
    let mut refused: Vec<String> = reports
        .iter()
        .filter_map(|r| match r {
            ModReport::Failed(f) if f.name == "gamma" => {
                assert!(f.error.contains("outside this mod's own nodes"), "{f:?}");
                Some(f.system.clone())
            }
            _ => None,
        })
        .collect();
    refused.sort();
    refused.dedup();
    assert_eq!(
        refused,
        ["at_root", "under_a_root", "under_gone"],
        "{logs:?} {reports:?}"
    );
    // A failing plugin loses its panels; what it made inside went with
    // them, and nothing it tried to make is anywhere.
    let texts = app
        .world_mut()
        .query::<&Text>()
        .iter(app.world())
        .map(|t| t.0.clone())
        .collect::<Vec<_>>();
    for t in ["over the command line", "under a root", "orphan"] {
        assert!(!texts.contains(&t.to_owned()), "{texts:?}");
    }
    // The only root node is the frame's.
    let frame_root = app.world().resource::<Frame>().root;
    let roots: Vec<Entity> = app
        .world_mut()
        .query_filtered::<Entity, (With<Node>, Without<ChildOf>)>()
        .iter(app.world())
        .collect();
    assert_eq!(roots, [frame_root]);
}

/// Each panel's outer node clips its content, so a plugin's node placed
/// past the panel's edge isn't drawn (or clicked) outside it.
#[test]
fn a_panels_outer_node_clips() {
    let root = folder("clip");
    let mut editor = Editor::with_config(root.join("config"));
    plugin(&mut editor, &root, "alpha", ALPHA);
    let (mut app, _, reports) = start(editor, 2);
    let entity = panel(&mut app, "alpha.main").unwrap_or_else(|| panic!("{reports:?}"));
    let outer = app.world().get::<ChildOf>(entity).unwrap().parent();
    let node = app.world().get::<Node>(outer).unwrap();
    assert_eq!(node.overflow, bevy_ui::Overflow::clip());
}
