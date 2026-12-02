//! A mod's paths into Bevy (`bevy::prelude::Transform`,
//! `bevy::math::Vec3::ZERO`) reach the game's types, as its bare names do.

use std::path::Path;

/// The Bevy prelude and the example game's bindings, as a mod sees them.
fn host() -> String {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../oxeon/examples/assets");
    let bindings = std::fs::read_to_string(assets.join("oxeon-bindings.ox")).unwrap();
    format!("{}{bindings}", oxeon_types::prelude::bevy_prelude())
}

/// Compiles `src` as a mod, and the notes for what isn't compiled.
fn notes(src: &str) -> Vec<String> {
    match oxeon_compiler::compile_with_prelude(src, &host()) {
        Ok(c) => c.warnings.into_iter().map(|w| w.message).collect(),
        Err(e) => panic!("{e:#?}"),
    }
}

#[test]
fn paths_into_bevy_reach_the_games_types() {
    let src = "use bevy::prelude::*;\n\
               use bevy::prelude::{Health, Time};\n\
               use bevy::math::Vec3;\n\
               fn regen(time: Res<Time>, mut q: Query<&mut Health>) {\n\
                   for mut hp in &mut q {\n\
                       hp.current += bevy::math::Vec3::ZERO.x + Vec3::ONE.y * time.delta_secs();\n\
                   }\n\
               }\n\
               pub fn plugin(app: &mut App) { app.add_systems(Update, regen); }\n";
    assert_eq!(notes(src), Vec::<String>::new());
}
