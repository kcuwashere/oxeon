//! Every Oxeon code block in the documentation (website/content/docs/*.md)
//! compiles against the example game the docs describe, with no errors and
//! no function left uncompiled. ```oxeon blocks are whole files;
//! ```oxeon,fragment blocks are function bodies; ```oxeon,ignore blocks show
//! planned features and aren't compiled.

use std::time::Duration;

use bevy_app::{App, TaskPoolPlugin};
use bevy_asset::{AssetApp, AssetPlugin};
use bevy_camera::Camera2d;
use bevy_input::ButtonInput;
use bevy_input::keyboard::KeyCode;
use bevy_sprite::{Sprite, Text2d};
use bevy_text::TextColor;
use bevy_time::{TimePlugin, TimeUpdateStrategy};
use bevy_transform::components::Transform;
use oxeon::prelude::*;

/// The docs' example game: the same code the docs show.
#[allow(dead_code)]
#[path = "../examples/docs_game.rs"]
mod docs_game;
// The docs' mods are modules of the game too, and import its types from
// `crate`.
#[allow(unused_imports)]
use docs_game::{Health, Hit, Regen, Score};

fn game() -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        TimePlugin,
        AssetPlugin {
            file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/examples/assets").into(),
            ..Default::default()
        },
        docs_game::ModApi,
    ))
    .expose_to_mods::<Transform>()
    .init_asset::<docs_game::Picture>()
    .expose_to_mods::<docs_game::Badge>()
    // The keyboard's methods, as the docs show a game giving them.
    .register_type::<KeyCode>()
    .init_resource::<ButtonInput<KeyCode>>()
    .expose_method_to_mods(
        "pressed",
        &["input"],
        |keys: &ButtonInput<KeyCode>, input: KeyCode| keys.pressed(input),
    )
    .expose_method_to_mods(
        "just_pressed",
        &["input"],
        |keys: &ButtonInput<KeyCode>, input: KeyCode| keys.just_pressed(input),
    )
    // Bevy's 2D built-ins, as the docs show a game giving them (with Bevy's
    // plugins registering them).
    .register_type::<Sprite>()
    .register_type::<Camera2d>()
    .register_type::<Text2d>()
    .register_type::<TextColor>()
    .register_type::<bevy_text::TextFont>()
    // And Bevy UI's, as its plugin registers them.
    .register_type::<bevy_ui::Node>()
    .register_type::<bevy_ui::widget::Text>()
    .register_type::<bevy_ui::BackgroundColor>()
    .register_type::<bevy_ui::BorderColor>()
    .expose_bevy_to_mods()
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        16,
    )));
    app.finish();
    app.cleanup();
    app
}

/// The bindings of the docs' game.
fn game_prelude() -> String {
    game()
        .world()
        .resource::<oxeon::OxeonBindings>()
        .prelude
        .clone()
}

/// (page, line, kind, code) for each code block.
fn blocks() -> Vec<(String, usize, String, String)> {
    // The docs, and the book's mod examples.
    let dirs = [
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../website/content/docs"),
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../website/content/book"),
    ];
    let mut out = Vec::new();
    let mut pages: Vec<_> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flat_map(|d| d.flatten().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .collect();
    pages.sort();
    for path in pages {
        let text = std::fs::read_to_string(&path).unwrap();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let mut lines = text.lines().enumerate();
        while let Some((i, line)) = lines.next() {
            let Some(kind) = line.strip_prefix("```") else {
                continue;
            };
            let mut code = String::new();
            for (_, l) in lines.by_ref() {
                if l.starts_with("```") {
                    break;
                }
                code.push_str(l);
                code.push('\n');
            }
            // ```oxeon file=path: the code is that file.
            let mut words = kind.split_whitespace();
            let kind = words.next().unwrap_or("").to_owned();
            if let Some(file) = words.find_map(|w| w.strip_prefix("file=")) {
                let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../").to_owned() + file;
                code = std::fs::read_to_string(path).unwrap();
            }
            out.push((name.clone(), i + 1, kind, code));
        }
    }
    out
}

#[test]
fn every_oxeon_example_in_the_docs_compiles() {
    let prelude = game_prelude();
    let mut failures = Vec::new();
    let mut compiled = 0;
    for (page, line, kind, code) in blocks() {
        let source = match kind.as_str() {
            "rust" => continue,
            "oxeon" => code,
            "oxeon,fragment" => format!("#[allow(unused)]\nfn example() {{\n{code}}}\n"),
            _ => continue,
        };
        compiled += 1;
        match oxeon_compiler::compile_with_prelude(&source, &prelude) {
            Ok(c) => {
                let notes: Vec<String> = c
                    .warnings
                    .iter()
                    .filter(|w| w.severity == oxeon_diagnostics::Severity::Note)
                    .map(|w| w.render_plain(&page, &source))
                    .collect();
                if !notes.is_empty() {
                    failures.push(format!(
                        "{page}:{line}: not everything compiles:\n{}",
                        notes.join("\n")
                    ));
                }
            }
            Err(errors) => failures.push(format!(
                "{page}:{line}:\n{}",
                errors
                    .iter()
                    .map(|e| e.render_plain(&page, &source))
                    .collect::<Vec<_>>()
                    .join("\n")
            )),
        }
    }
    assert!(compiled > 0);
    assert!(
        failures.is_empty(),
        "{} of {compiled} examples fail:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

/// The practical examples' mods run in the docs' game for a few seconds of
/// game time, without failing.
#[test]
fn the_docs_mods_run() {
    let mut app = game();
    for path in docs_game::DOCS_MODS {
        let handle = app
            .world()
            .resource::<bevy_asset::AssetServer>()
            .load::<oxeon::OxeonSource>(path.to_string());
        app.world_mut().spawn(OxeonMod(handle));
    }
    app.world_mut().spawn((
        docs_game::Health {
            current: 10.0,
            max: 100.0,
        },
        docs_game::Regen { per_sec: 5.0 },
    ));
    let mut loaded = 0;
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let mut frames = 0;
    while frames < 300 && std::time::Instant::now() < deadline {
        app.update();
        if loaded == docs_game::DOCS_MODS.len() {
            frames += 1;
        }
        for report in app
            .world_mut()
            .resource_mut::<bevy_ecs::message::Messages<ModReport>>()
            .drain()
        {
            match report {
                ModReport::Loaded { notes, name, .. } => {
                    assert!(notes.is_empty(), "{name}: {notes:?}");
                    loaded += 1;
                }
                other => panic!("{other:?}"),
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(loaded, docs_game::DOCS_MODS.len());
    // The poison mod scored the damage it did.
    assert!(app.world().resource::<docs_game::Score>().points > 0);
}
