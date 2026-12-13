//! The editor's UI (docs/editor/API.md, "UI"), headless: the core's frame
//! and a panel per `ui.panel`, read from the world as a node tree. A plugin
//! builds its UI under its own panel, and can't reach the core's nodes or
//! another plugin's panel.

use std::path::{Path, PathBuf};

use bevy::input::ButtonState;
use bevy::input::mouse::{MouseButton, MouseButtonInput, MouseScrollUnit, MouseWheel};
use bevy::input::touch::TouchPhase;
use bevy::math::Vec2;
use bevy::window::{CursorLeft, CursorMoved, WindowFocused};
use bevy_app::App;
use bevy_ecs::hierarchy::{ChildOf, Children};
use bevy_ecs::message::{Message, Messages};
use bevy_ecs::prelude::*;
use bevy_ui::widget::Text;
use bevy_ui::{ComputedNode, Display, Node, ScrollPosition, UiGlobalTransform, Val};
use oxeon::{HiddenFromMods, ModLog, ModReport, OwnedByMod};
use oxeon_editor::{ApiError, Editor};
use oxeon_editor_app::{Core, DockSizes, Frame};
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
    // Clipped across, scrolled (so clipped too) down.
    assert_eq!(node.overflow.x, bevy_ui::OverflowAxis::Clip);
    assert_eq!(node.overflow.y, bevy_ui::OverflowAxis::Scroll);
}

/// Gives `entity` the layout Bevy UI would (headless, nothing lays out):
/// its centre and size in the window, and its content's size, at a scale
/// of 1.
fn lay_out(app: &mut App, entity: Entity, centre: Vec2, size: Vec2, content: Vec2) {
    lay_out_at(app, 1.0, entity, centre, size, content);
}

/// As [`lay_out`], in logical pixels, at a scale of `1 / inverse` (the
/// layout itself in physical pixels, as Bevy's).
fn lay_out_at(
    app: &mut App,
    inverse: f32,
    entity: Entity,
    centre: Vec2,
    size: Vec2,
    content: Vec2,
) {
    app.world_mut().entity_mut(entity).insert((
        ComputedNode {
            size: size / inverse,
            content_size: content / inverse,
            inverse_scale_factor: inverse,
            ..ComputedNode::default()
        },
        UiGlobalTransform::from_translation(centre / inverse),
    ));
}

/// An editor with `alpha`'s panel in the left dock, laid out at a scale of
/// `1 / inverse`: the middle row 804 wide (logical), the left dock 300,
/// its splitter 4, the centre 500, all 600 high; the panel's content 1000
/// high. Gives the app, the left dock and the panel's outer node.
fn docked(name: &str, inverse: f32) -> (App, Entity, Entity) {
    let root = folder(name);
    let mut editor = Editor::with_config(root.join("config"));
    plugin(&mut editor, &root, "alpha", ALPHA);
    let (mut app, _, reports) = start(editor, 2);
    let entity = panel(&mut app, "alpha.main").unwrap_or_else(|| panic!("{reports:?}"));
    let outer = app.world().get::<ChildOf>(entity).unwrap().parent();
    let frame = app.world().resource::<Frame>();
    let (middle, left, splitter, view) = (
        frame.middle,
        frame.left,
        frame.left_splitter,
        frame.centre_view,
    );
    let high = |w: f32| Vec2::new(w, 600.0);
    for (entity, x, width, content) in [
        (middle, 402.0, 804.0, high(804.0)),
        (left, 150.0, 300.0, high(300.0)),
        (splitter, 302.0, 4.0, high(4.0)),
        (view, 554.0, 500.0, high(500.0)),
        (outer, 150.0, 300.0, Vec2::new(300.0, 1000.0)),
    ] {
        let centre = Vec2::new(x, 300.0);
        lay_out_at(&mut app, inverse, entity, centre, high(width), content);
    }
    (app, left, outer)
}

fn dock_width(app: &App, dock: Entity) -> Val {
    app.world().get::<Node>(dock).unwrap().width
}

fn mouse(app: &App) -> &oxeon_editor_app::Mouse {
    app.world().resource::<oxeon_editor_app::Mouse>()
}

/// At a scale of 2 (layout in physical pixels, the cursor in logical
/// ones) the wheel scrolls the panel under the cursor by logical pixels,
/// and a splitter drags its dock to logical sizes.
#[test]
fn the_mouse_hits_the_right_node_at_a_scale_of_2() {
    let (mut app, left, outer) = docked("hidpi", 0.5);
    cursor_to(&mut app, 100.0, 300.0);
    wheel(&mut app, MouseScrollUnit::Line, -30.0);
    app.update();
    assert_eq!(
        scroll(&app, outer),
        400.0,
        "1000 high in 600: 400 to scroll"
    );
    cursor_to(&mut app, 302.0, 300.0);
    app.update();
    assert_eq!(mouse(&app).splitter, Some(oxeon_editor::Dock::Left));
    left_button(&mut app, ButtonState::Pressed);
    app.update();
    cursor_to(&mut app, 352.0, 300.0);
    app.update();
    assert_eq!(dock_width(&app, left), Val::Px(350.0));
    cursor_to(&mut app, 2000.0, 300.0);
    app.update();
    assert_eq!(
        dock_width(&app, left),
        Val::Px(800.0 - oxeon_editor_app::MIN_CENTRE)
    );
}

/// A dock keeps the size the user wanted, shown fitted to the window: a
/// narrower window narrows it (below its minimum, leaving the centre its
/// own, once there's no room for both), a wider one gives it back.
#[test]
fn a_dock_fits_the_window_and_keeps_what_was_wanted() {
    let (mut app, left, _) = docked("fit", 1.0);
    let middle = app.world().resource::<Frame>().middle;
    app.world_mut().resource_mut::<DockSizes>().left = Some(500.0);
    app.update();
    assert_eq!(dock_width(&app, left), Val::Px(500.0));
    let row = |app: &mut App, width: f32| {
        let size = Vec2::new(width, 600.0);
        lay_out(app, middle, size / 2.0, size, size);
        app.update();
    };
    // 504 less the splitter: 300 left after the centre's 200.
    row(&mut app, 504.0);
    assert_eq!(dock_width(&app, left), Val::Px(300.0));
    row(&mut app, 304.0);
    assert_eq!(dock_width(&app, left), Val::Px(100.0));
    row(&mut app, 100.0);
    assert_eq!(dock_width(&app, left), Val::Px(0.0));
    assert_eq!(app.world().resource::<DockSizes>().left, Some(500.0));
    row(&mut app, 2004.0);
    assert_eq!(dock_width(&app, left), Val::Px(500.0));
}

/// A drag ends without a release when the cursor leaves the window, the
/// window loses focus, or the dragged dock is hidden; a cursor out of the
/// window has no position, so the wheel scrolls nothing.
#[test]
fn a_drag_ends_when_the_cursor_or_focus_leaves_or_its_dock_hides() {
    let (mut app, left, outer) = docked("drag-end", 1.0);
    let press = |app: &mut App| {
        cursor_to(app, 302.0, 300.0);
        app.update();
        left_button(app, ButtonState::Pressed);
        app.update();
        assert!(mouse(app).dragging());
    };
    let window = Entity::PLACEHOLDER;
    press(&mut app);
    app.world_mut().write_message(CursorLeft { window });
    app.update();
    assert!(!mouse(&app).dragging());
    assert_eq!(mouse(&app).position, None);
    wheel(&mut app, MouseScrollUnit::Line, -2.0);
    app.update();
    assert_eq!(scroll(&app, outer), 0.0, "no position: nothing scrolls");

    press(&mut app);
    app.world_mut().write_message(WindowFocused {
        window,
        focused: false,
    });
    app.update();
    assert!(!mouse(&app).dragging());

    press(&mut app);
    line(&mut app, ":hide alpha.main").unwrap();
    app.update();
    app.update();
    assert!(!mouse(&app).dragging());
    // Moving no longer resizes it.
    line(&mut app, ":show alpha.main").unwrap();
    cursor_to(&mut app, 352.0, 300.0);
    app.update();
    assert_eq!(dock_width(&app, left), Val::Percent(20.0));
}

fn cursor_to(app: &mut App, x: f32, y: f32) {
    app.world_mut().write_message(CursorMoved {
        window: Entity::PLACEHOLDER,
        position: Vec2::new(x, y),
        delta: None,
    });
}

fn wheel(app: &mut App, unit: MouseScrollUnit, y: f32) {
    app.world_mut().write_message(MouseWheel {
        unit,
        x: 0.0,
        y,
        window: Entity::PLACEHOLDER,
        phase: TouchPhase::Moved,
    });
}

fn left_button(app: &mut App, state: ButtonState) {
    app.world_mut().write_message(MouseButtonInput {
        button: MouseButton::Left,
        state,
        window: Entity::PLACEHOLDER,
    });
}

fn scroll(app: &App, entity: Entity) -> f32 {
    app.world().get::<ScrollPosition>(entity).unwrap().y
}

/// The wheel over the centre scrolls it back from its end (the newest
/// line) and forth, by lines or pixels, no further than its content; back
/// at the end it keeps the end in view. Elsewhere it scrolls nothing.
#[test]
fn the_wheel_scrolls_the_centre() {
    let root = folder("wheel");
    let (mut app, _, _) = start(Editor::with_config(root.join("config")), 1);
    let view = app.world().resource::<Frame>().centre_view;
    assert_eq!(scroll(&app, view), f32::INFINITY, "at the end");
    // 600 high, its lines 1600: 1000 to scroll.
    let (centre, size) = (Vec2::new(400.0, 300.0), Vec2::new(400.0, 600.0));
    lay_out(&mut app, view, centre, size, Vec2::new(400.0, 1600.0));
    cursor_to(&mut app, 400.0, 300.0);
    wheel(&mut app, MouseScrollUnit::Line, 3.0);
    app.update();
    assert_eq!(
        scroll(&app, view),
        1000.0 - 3.0 * oxeon_editor_app::LINE_HEIGHT
    );
    wheel(&mut app, MouseScrollUnit::Pixel, 2000.0);
    app.update();
    assert_eq!(scroll(&app, view), 0.0, "no further than the top");
    wheel(&mut app, MouseScrollUnit::Pixel, -25.0);
    app.update();
    assert_eq!(scroll(&app, view), 25.0);
    wheel(&mut app, MouseScrollUnit::Line, -100.0);
    app.update();
    assert_eq!(scroll(&app, view), f32::INFINITY, "back at the end");
    // Outside the centre: nothing scrolls.
    cursor_to(&mut app, 700.0, 300.0);
    wheel(&mut app, MouseScrollUnit::Line, 3.0);
    app.update();
    assert_eq!(scroll(&app, view), f32::INFINITY);
}

/// Dragging the splitter between a dock and the centre resizes the dock:
/// no narrower than `MIN_DOCK`, leaving the centre `MIN_CENTRE`. A dock's
/// panel scrolls under the wheel too.
#[test]
fn dragging_a_splitter_resizes_its_dock() {
    let root = folder("splitter");
    let mut editor = Editor::with_config(root.join("config"));
    plugin(&mut editor, &root, "alpha", ALPHA);
    let (mut app, _, reports) = start(editor, 2);
    let entity = panel(&mut app, "alpha.main").unwrap_or_else(|| panic!("{reports:?}"));
    let outer = app.world().get::<ChildOf>(entity).unwrap().parent();
    let (left, splitter, view) = {
        let frame = app.world().resource::<Frame>();
        (frame.left, frame.left_splitter, frame.centre_view)
    };
    let shown = |app: &App, e: Entity| app.world().get::<Node>(e).unwrap().display;
    assert_eq!(shown(&app, splitter), Display::Flex, "shown with its dock");
    assert_eq!(
        shown(&app, app.world().resource::<Frame>().right_splitter),
        Display::None,
        "hidden with its dock"
    );
    // The left dock 300 wide, the splitter, then the centre 500 wide.
    let high = |w: f32| Vec2::new(w, 600.0);
    lay_out(
        &mut app,
        left,
        Vec2::new(150.0, 300.0),
        high(300.0),
        high(300.0),
    );
    lay_out(
        &mut app,
        splitter,
        Vec2::new(302.0, 300.0),
        high(4.0),
        high(4.0),
    );
    lay_out(
        &mut app,
        view,
        Vec2::new(554.0, 300.0),
        high(500.0),
        high(500.0),
    );
    // The panel: 1000 high in its 600.
    lay_out(
        &mut app,
        outer,
        Vec2::new(150.0, 300.0),
        high(300.0),
        Vec2::new(300.0, 1000.0),
    );

    cursor_to(&mut app, 302.0, 300.0);
    app.update();
    let mouse = |app: &App| app.world().resource::<oxeon_editor_app::Mouse>().splitter;
    assert_eq!(mouse(&app), Some(oxeon_editor::Dock::Left));
    left_button(&mut app, ButtonState::Pressed);
    app.update();
    cursor_to(&mut app, 352.0, 300.0);
    app.update();
    let width = |app: &App| app.world().get::<Node>(left).unwrap().width;
    let sizes = |app: &App| *app.world().resource::<DockSizes>();
    assert_eq!(sizes(&app).left, Some(350.0));
    assert_eq!(width(&app), Val::Px(350.0));
    cursor_to(&mut app, 2000.0, 300.0);
    app.update();
    assert_eq!(width(&app), Val::Px(800.0 - oxeon_editor_app::MIN_CENTRE));
    cursor_to(&mut app, 0.0, 300.0);
    app.update();
    assert_eq!(width(&app), Val::Px(oxeon_editor_app::MIN_DOCK));
    // Let go: moving no longer resizes.
    left_button(&mut app, ButtonState::Released);
    app.update();
    cursor_to(&mut app, 200.0, 300.0);
    app.update();
    assert_eq!(width(&app), Val::Px(oxeon_editor_app::MIN_DOCK));
    assert_eq!(mouse(&app), None);
    assert_eq!(sizes(&app).right, None, "the other docks keep theirs");

    // The wheel over the panel scrolls it (the layout above is stale, as
    // it would be until Bevy lays out again).
    cursor_to(&mut app, 100.0, 300.0);
    wheel(&mut app, MouseScrollUnit::Line, -2.0);
    app.update();
    assert_eq!(scroll(&app, outer), 40.0);
    assert_eq!(scroll(&app, view), f32::INFINITY);
}

/// The size a splitter is dragged to is saved in the configuration
/// folder's `docks.toml` when the drag ends (not while it goes on), and
/// an editor started again with that folder starts with it.
#[test]
fn a_docks_size_is_kept_for_the_next_start() {
    let (mut app, left, _) = docked("saved", 1.0);
    let config = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("ui-saved/config");
    let file = config.join(oxeon_editor_app::docks::DOCKS_FILE);
    assert!(!file.exists(), "nothing dragged, nothing saved");
    cursor_to(&mut app, 302.0, 300.0);
    app.update();
    left_button(&mut app, ButtonState::Pressed);
    app.update();
    cursor_to(&mut app, 362.0, 300.0);
    app.update();
    assert_eq!(dock_width(&app, left), Val::Px(360.0));
    assert!(!file.exists(), "not saved while dragging");
    left_button(&mut app, ButtonState::Released);
    app.update();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("left = 360\n"), "{text}");
    assert!(!text.contains("right"), "{text}");
    drop(app);

    let (again, _, _) = start(Editor::with_config(&config), 1);
    let sizes = *again.world().resource::<DockSizes>();
    assert_eq!(
        sizes,
        DockSizes {
            left: Some(360.0),
            right: None,
            bottom: None
        }
    );
}

/// A `docks.toml` that's wrong never stops the editor: the docks keep
/// their first sizes, and the file is left as it is until a drag.
#[test]
fn a_wrong_docks_file_starts_with_the_first_sizes() {
    let root = folder("bad-docks");
    let config = root.join("config");
    std::fs::create_dir_all(&config).unwrap();
    let file = config.join(oxeon_editor_app::docks::DOCKS_FILE);
    std::fs::write(&file, "left = [\n").unwrap();
    let (app, _, _) = start(Editor::with_config(&config), 2);
    assert_eq!(*app.world().resource::<DockSizes>(), DockSizes::default());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "left = [\n");
}

/// A `docks.toml` that's a folder: the editor starts with the first
/// sizes, and saving after a drag fails with a warning, not a panic.
#[test]
fn a_docks_file_thats_a_folder_starts_and_runs() {
    let root = folder("docks-folder");
    let config = root.join("config");
    let file = config.join(oxeon_editor_app::docks::DOCKS_FILE);
    std::fs::create_dir_all(&file).unwrap();
    let (mut app, _, _) = start(Editor::with_config(&config), 2);
    assert_eq!(*app.world().resource::<DockSizes>(), DockSizes::default());
    for size in [300.0, 400.0] {
        app.world_mut().resource_mut::<DockSizes>().left = Some(size);
        app.update();
    }
    assert_eq!(app.world().resource::<DockSizes>().left, Some(400.0));
    assert!(file.is_dir());
}
