//! Dodge with the editor's companion: the game's own source
//! (`examples/programs/dodge`, unchanged), plus what a game's developer
//! adds to a build for development: the companion, and stable ids for the
//! entities they want to find in the editor. Its port and token come from
//! `OXEON_EDITOR_PORT` and `OXEON_EDITOR_TOKEN`; the rest of the
//! environment is the harness's (`OXEON_GAME_HEADLESS`, ...).

use bevy::prelude::*;
use oxeon_editor_companion::{OxeonEditorCompanion, StableId};

/// The game, as its Rust build compiles it (its `main` is that build's).
#[allow(dead_code)]
#[path = "../../../examples/programs/dodge/src/main.ox"]
mod dodge;

fn main() -> AppExit {
    oxeon_game::harness::run(
        "Dodge",
        480,
        640,
        (dodge::plugin, OxeonEditorCompanion::default(), stable_ids),
    )
}

/// Stable ids and names for dodge's camera and score text, by their Bevy
/// components (dodge's own markers are private to it), and a mark at the
/// camera's centre, its child, so the editor's hierarchy has a parent and
/// child to show. Until the editor's scene file gives entities their ids,
/// a game gives them itself.
fn stable_ids(app: &mut App) {
    app.add_systems(PostStartup, name_entities);
}

fn name_entities(
    mut commands: Commands,
    cameras: Query<Entity, With<Camera2d>>,
    texts: Query<Entity, With<Text2d>>,
) {
    for camera in &cameras {
        commands
            .entity(camera)
            .insert((StableId("camera".into()), Name::new("Camera")));
        commands.spawn((
            Name::new("Centre mark"),
            Transform::default(),
            ChildOf(camera),
        ));
    }
    for text in &texts {
        commands
            .entity(text)
            .insert((StableId("score".into()), Name::new("Score")));
    }
}
