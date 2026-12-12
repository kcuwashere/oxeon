//! A mod's own items shadow the game's names, as a module's own items
//! shadow what a glob import (`use bevy::prelude::*;`) brings in Rust: a
//! mod may declare its own `Health` at its root beside the game's. The
//! game's own code (its fields, its impls) keeps meaning the game's type,
//! and `bevy::prelude::Health` still names it. What rustc refuses stays
//! refused: two items of one name in one module (E0428), and an import
//! beside an item of its name (E0255).

use oxeon_codegen::SystemParam;
use oxeon_compiler::Compiled;
use oxeon_compiler::Diagnostic;

/// The game's API: a `Health` with a method, and a `Player` holding one.
const GAME: &str = "
pub struct Health {
    pub current: f32,
    pub max: f32,
}
impl Health {
    pub fn ratio(&self) -> f32 { self.current / self.max }
}
pub struct Player {
    pub health: Health,
}
";

fn compile(src: &str) -> Result<Compiled, Vec<Diagnostic>> {
    let host = format!("{}{GAME}", oxeon_types::prelude::bevy_prelude());
    oxeon_compiler::compile_with_prelude(src, &host)
}

/// Compiles `src`, panicking on an error or a function left out.
fn compiled(src: &str) -> Compiled {
    let c = compile(src).unwrap_or_else(|e| panic!("{e:#?}"));
    let notes: Vec<&str> = c.warnings.iter().map(|w| w.message.as_str()).collect();
    assert!(notes.is_empty(), "{notes:#?}");
    c
}

/// The resources each system takes, by the names the host gets.
fn resources(c: &Compiled) -> Vec<(String, Vec<String>)> {
    c.systems
        .iter()
        .map(|s| {
            let tys = s.params.iter().filter_map(|p| match p {
                SystemParam::Res { ty, .. } => Some(ty.clone()),
                _ => None,
            });
            (s.name.clone(), tys.collect())
        })
        .collect()
}

/// The errors compiling `src` gives: code and message.
fn errors(src: &str) -> Vec<(String, String)> {
    match compile(src) {
        Ok(_) => panic!("compiled"),
        Err(e) => e
            .into_iter()
            .map(|d| (d.code.unwrap_or_default().to_owned(), d.message))
            .collect(),
    }
}

const OWN_HEALTH: &str = "
#[derive(Resource)]
struct Health {
    n: u32,
}
fn own(mut h: ResMut<Health>) {
    h.n += 1;
}
fn game(h: Res<bevy::prelude::Health>, p: Res<Player>) {
    let _ = h.current + p.health.ratio();
}
pub fn plugin(app: &mut App) {
    app.add_systems(Update, own);
    app.add_systems(Update, game);
}
";

#[test]
fn a_mods_own_root_type_shadows_the_games() {
    let c = compiled(OWN_HEALTH);
    assert_eq!(
        resources(&c),
        [
            ("own".to_owned(), vec!["crate::Health".to_owned()]),
            (
                "game".to_owned(),
                vec!["Health".to_owned(), "Player".to_owned()]
            ),
        ]
    );
}

#[test]
fn a_mods_own_root_type_shadows_the_games_glob_import() {
    let c = compiled(&format!("use bevy::prelude::*;\n{OWN_HEALTH}"));
    assert_eq!(resources(&c)[0].1, ["crate::Health"]);
}

#[test]
fn a_mods_import_beats_the_games_names() {
    let c = compiled(
        "mod mine {
             #[derive(Resource)]
             pub struct Health { pub n: u32 }
         }
         use mine::Health;
         fn own(mut h: ResMut<Health>) { h.n += 1; }
         pub fn plugin(app: &mut App) { app.add_systems(Update, own); }",
    );
    assert_eq!(resources(&c)[0].1, ["crate::mine::Health"]);
}

#[test]
fn submodules_see_the_root_or_the_game_by_their_imports() {
    let c = compiled(
        "#[derive(Resource)]
         struct Health { n: u32 }
         mod a {
             use super::*;
             pub fn own(mut h: ResMut<Health>) { h.n += 1; }
         }
         mod b {
             use bevy::prelude::*;
             pub fn game(h: Res<Health>) { let _ = h.current; }
         }
         pub fn plugin(app: &mut App) {
             app.add_systems(Update, a::own);
             app.add_systems(Update, b::game);
         }",
    );
    let names: Vec<Vec<String>> = resources(&c).into_iter().map(|(_, r)| r).collect();
    assert_eq!(names, [vec!["crate::Health"], vec!["Health"]]);
}

#[test]
fn two_own_items_of_one_name_are_e0428() {
    assert_eq!(
        errors("struct Health;\nstruct Health;\npub fn plugin(app: &mut App) {}"),
        [(
            "E0428".to_owned(),
            "the name `Health` is defined multiple times".to_owned()
        )]
    );
}

#[test]
fn importing_the_games_type_beside_an_own_one_is_e0255() {
    assert_eq!(
        errors("use crate::Health;\nstruct Health;\npub fn plugin(app: &mut App) {}"),
        [(
            "E0255".to_owned(),
            "the name `Health` is defined multiple times".to_owned()
        )]
    );
}

#[test]
fn an_import_from_a_crate_the_mod_lacks_names_the_games_type() {
    // rustc builds this against Bevy's crates; here the game has `Health`.
    let c = compiled(
        "use bevy_health::Health;
         fn game(h: Res<Health>) { let _ = h.ratio(); }
         pub fn plugin(app: &mut App) { app.add_systems(Update, game); }",
    );
    assert_eq!(resources(&c)[0].1, ["Health"]);
}

#[test]
fn a_bare_name_in_a_submodule_without_imports_is_neither_the_roots_nor_the_games() {
    // rustc: E0412 in `m`. The game's names, like the root's, need an
    // import there; here the function is left out with a note.
    let c = compile(
        "#[derive(Resource)]
         struct Health { n: u32 }
         mod m {
             use bevy::prelude::Res;
             pub fn game(h: Res<Health>) { let _ = h.current; }
         }
         fn own(mut h: ResMut<Health>) { h.n += 1; }
         pub fn plugin(app: &mut App) {
             app.add_systems(Update, m::game);
             app.add_systems(Update, own);
         }",
    )
    .unwrap_or_else(|e| panic!("{e:#?}"));
    assert_eq!(
        resources(&c),
        [("own".to_owned(), vec!["crate::Health".to_owned()])]
    );
    assert!(
        c.warnings[0]
            .message
            .starts_with("`game` isn't compiled to WebAssembly yet"),
        "{:?}",
        c.warnings
    );
}

#[test]
fn crate_and_self_paths_reach_the_games_type_without_an_own_one() {
    let c = compiled(
        "fn a(h: Res<crate::Health>) { let _ = h.current; }
         fn b(h: Res<self::Health>) { let _ = h.ratio(); }
         mod m {
             pub fn c(h: Res<crate::Health>) { let _ = h.current; }
         }
         pub fn plugin(app: &mut App) {
             app.add_systems(Update, a);
             app.add_systems(Update, b);
             app.add_systems(Update, m::c);
         }",
    );
    let names: Vec<Vec<String>> = resources(&c).into_iter().map(|(_, r)| r).collect();
    assert_eq!(names, [vec!["Health"], vec!["Health"], vec!["Health"]]);
}
