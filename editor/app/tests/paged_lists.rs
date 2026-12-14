//! Long lists in pages (docs/editor/API.md, "Listing entities"): a plugin
//! reads a game of 1,200 entities a page of `MAX_PAGE` a call, each page
//! within one call's fuel, where the whole list in one call would not fit.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use bevy_app::{App, ScheduleRunnerPlugin, TaskPoolPlugin};
use bevy_ecs::entity::Entity;
use bevy_ecs::hierarchy::{ChildOf, Children};
use bevy_ecs::message::{Message, Messages};
use bevy_ecs::name::Name;
use oxeon::{ModLog, ModReport};
use oxeon_editor::Editor;
use oxeon_editor_companion::{CompanionAddress, OxeonEditorCompanion, StableId};

const TOKEN: &str = "paged-lists-test-token";
const ENTITIES: usize = 1_200;
/// The index of a child of the first entity, past the first page.
const LATE_CHILD: usize = 800;

/// A headless game with the companion and `ENTITIES` entities, as a
/// hierarchy has them: each named, every third with a stable id, four of
/// each five the child of the first: its address, and the entities' bits.
fn start_game() -> (SocketAddr, Vec<u64>) {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            ScheduleRunnerPlugin::run_loop(Duration::from_millis(2)),
            OxeonEditorCompanion::default()
                .with_port(0)
                .with_token(TOKEN),
        ));
        app.register_type::<Name>();
        app.register_type::<ChildOf>();
        let mut spawned = Vec::new();
        let mut parent = None;
        for i in 0..ENTITIES {
            let mut entity = app
                .world_mut()
                .spawn(Name::new(format!("Entity number {i}")));
            if i % 3 == 0 {
                entity.insert(StableId(format!("ent-{i:05}")));
            }
            match parent {
                // One child of the very first, past the first page.
                _ if i == LATE_CHILD => {
                    entity.insert(ChildOf(Entity::from_bits(spawned[0])));
                }
                Some(parent) if i % 5 != 0 => {
                    entity.insert(ChildOf(parent));
                }
                _ => parent = Some(entity.id()),
            }
            spawned.push(entity.id().to_bits());
        }
        app.finish();
        app.cleanup();
        tx.send((app.world().resource::<CompanionAddress>().0, spawned))
            .unwrap();
        app.run();
    });
    rx.recv_timeout(Duration::from_secs(30)).unwrap()
}

fn drain<M: Message + Clone>(app: &mut App) -> Vec<M> {
    app.world_mut()
        .resource_mut::<Messages<M>>()
        .drain()
        .collect()
}

/// The plugin: attaches, then reads one page a frame (a call that timed
/// out is made again the next frame), logging each; past the last, the
/// count of entities read, of distinct ones, and their sum.
const PLUGIN: &str = r#"use bevy::prelude::*;

#[derive(Resource, Default)]
struct Pages {
    session: u32,
    attached: bool,
    done: bool,
    said: bool,
    /// Entities read, their sum and the sum of their squares (wrapping):
    /// with the count, the same as the game's only for the same entities.
    read: u64,
    sum: u64,
    squares: u64,
}

fn tick(mut pages: ResMut<Pages>) {
    if pages.done {
        return;
    }
    if !pages.attached {
        match editor::session::attach("ADDRESS", "TOKEN") {
            Ok(session) => {
                pages.session = session.get("id").and_then(|id| id.as_u64()).unwrap_or(0) as u32;
                pages.attached = true;
            }
            // (A slow CI machine can leave the game's first answer past
            // the plugin's 100 ms: tried again next frame, as a page that
            // timed out is.)
            Err(e) if e.code == "unreachable" => {}
            Err(e) => info!("attach: {} ({})", e.message, e.code),
        }
        return;
    }
    let offset = pages.read;
    let page = match editor::world::entities_page(pages.session, offset, 500) {
        Ok(page) => page,
        Err(e) => {
            if e.code != "timed_out" {
                info!("page {}: {} ({})", offset, e.message, e.code);
                pages.done = true;
            }
            return;
        }
    };
    let rows = page.get("rows").unwrap();
    let truncated = page.get("truncated").and_then(|t| t.as_u64()).unwrap_or(0);
    let mut i = 0;
    while i < rows.len() {
        let entity = rows.at(i).and_then(|row| row.get("entity")).and_then(|e| e.as_u64()).unwrap_or(0);
        pages.read += 1;
        pages.sum = pages.sum.wrapping_add(entity);
        pages.squares = pages.squares.wrapping_add(entity.wrapping_mul(entity));
        i += 1;
    }
    info!("page {} {} {}", offset, rows.len(), truncated);
    if truncated == 0 {
        pages.done = true;
    }
}

fn total(mut pages: ResMut<Pages>) {
    if !pages.done || pages.said || pages.read == 0 {
        return;
    }
    pages.said = true;
    info!("done {} {} {}", pages.read, pages.sum, pages.squares);
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Pages>();
    app.add_systems(Update, (tick, total).chain());
}
"#;

/// A report other than a load: a call out of fuel is one.
fn failed(report: &ModReport) -> bool {
    !matches!(report, ModReport::Loaded { .. })
}

/// A plugin pages through 1,200 entities, 500 at a time: three pages,
/// each read within one call's fuel (a call out of fuel is a report), and
/// together every entity once.
#[test]
fn a_plugin_reads_a_long_list_in_pages() {
    let (game, spawned) = start_game();
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("paged-lists");
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("pages");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Oxeon.toml"),
        "[package]\nname = \"pages\"\nversion = \"0.1.0\"\nkind = \"mod\"\n\n[editor]\napi = 0\n\n[sandbox]\neditor = [\"read\", \"sessions\"]\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/lib.ox"),
        PLUGIN
            .replace("ADDRESS", &game.to_string())
            .replace("TOKEN", TOKEN),
    )
    .unwrap();
    let mut editor = Editor::with_config(root.join("config"));
    editor
        .run_line(&format!(":install \"{}\" read sessions", dir.display()))
        .unwrap();

    let mut app = oxeon_editor_app::app(editor);
    app.finish();
    app.cleanup();
    let (mut logs, mut reports) = (Vec::new(), Vec::new());
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    while std::time::Instant::now() < deadline {
        app.update();
        logs.extend(drain::<ModLog>(&mut app).into_iter().map(|l| l.text));
        reports.extend(drain::<ModReport>(&mut app));
        if reports.iter().any(failed)
            || logs
                .iter()
                .any(|l| l.starts_with("done ") || l.contains('('))
        {
            break;
        }
    }
    let sum = spawned.iter().fold(0u64, |a, e| a.wrapping_add(*e));
    let squares = spawned
        .iter()
        .fold(0u64, |a, e| a.wrapping_add(e.wrapping_mul(*e)));
    assert_eq!(
        logs,
        [
            "page 0 500 700".to_string(),
            "page 500 500 200".to_string(),
            "page 1000 200 0".to_string(),
            format!("done {ENTITIES} {sum} {squares}"),
        ],
        "{reports:?}"
    );
    assert!(!reports.iter().any(failed), "{reports:?}");
}

/// The hierarchy example reads a game of 1,200 entities across frames, a
/// page each, and shows the count of all of them and a child from past
/// the first page under its parent, with no call out of fuel.
#[test]
fn the_hierarchy_pages_through_a_long_game() {
    use bevy_ui::widget::Text;
    let (game, spawned) = start_game();
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("paged-hierarchy");
    let _ = std::fs::remove_dir_all(&root);
    let mut editor = Editor::with_config(root.join("config"));
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../examples/hierarchy");
    editor
        .run_line(&format!(":install \"{}\" read", folder.display()))
        .unwrap();
    let mut app = oxeon_editor_app::app(editor);
    app.finish();
    app.cleanup();
    app.update();
    app.update();
    let line = format!("attach {game} {TOKEN}");
    app.world_mut()
        .resource_mut::<oxeon_editor_app::Core>()
        .editor
        .run_line(&line)
        .unwrap();
    let mut reports = Vec::new();
    let mut lines = Vec::new();
    // Bounded by time, not frames: a page the game is slow to answer
    // (`timed_out` on a loaded machine) shows as an error in the panel and
    // is read again a second later.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while std::time::Instant::now() < deadline {
        app.update();
        reports.extend(drain::<ModReport>(&mut app));
        let panels = app
            .world_mut()
            .resource_mut::<oxeon_editor_app::Core>()
            .editor
            .run_line(":panels")
            .unwrap();
        let panel = panels
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "hierarchy.tree")
            .map(|p| Entity::from_bits(p["entity"].as_u64().unwrap()));
        lines.clear();
        let world = app.world();
        if let Some(rows) = panel.and_then(|p| world.get::<Children>(p))
            && let Some(items) = world.get::<Children>(rows[0])
        {
            for e in items.iter() {
                if let Some(t) = world.get::<Text>(*e) {
                    lines.push(t.0.clone());
                }
            }
        }
        if lines
            .first()
            .is_some_and(|l| l == &format!("{ENTITIES} entities"))
        {
            break;
        }
    }
    assert!(!reports.iter().any(failed), "{reports:?}");
    assert_eq!(lines[0], format!("{} entities", spawned.len()), "{lines:?}");
    // The child past the first page is under the first entity: after its
    // four earlier children.
    assert_eq!(lines[1], "Entity number 0 #ent-00000", "{lines:?}");
    assert_eq!(lines[6], "  Entity number 800 839v0", "{lines:?}");
}
