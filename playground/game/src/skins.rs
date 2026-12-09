//! Skins: the game's one asset type, a [`Tint`] (a color in a small text
//! file), and [`Skin`], the component that holds a handle to one. Mods
//! load tints by name (`assets.load("red.tint")`) and swap them between
//! entities; the game paints each [`api::Draw`](crate::api::Draw) with its
//! skin's color. It shows handles and `Res<AssetServer>` working in a game
//! with no asset folder: the tints are in the game ([`add_assets`]).

use std::path::Path;

use bevy::asset::io::AssetSourceBuilder;
use bevy::asset::io::AssetSourceId;
use bevy::asset::io::memory::{Dir, MemoryAssetReader};
use bevy::asset::{AssetLoader, LoadContext, io::Reader};
use bevy::prelude::*;
use oxeon::OxeonAppExt;

use crate::api::Draw;

/// A color: the asset behind `red.tint` and its kin.
#[derive(Asset, TypePath, Debug, Clone, Copy, PartialEq)]
pub struct Tint {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

/// What a mod gives an entity to color its `Draw` with a loaded [`Tint`].
/// Until the tint has loaded (or with `Handle::default()`), the `Draw`
/// keeps its own color.
#[derive(Component, Reflect, Clone, Debug, Default)]
#[reflect(Component)]
pub struct Skin {
    pub tint: Handle<Tint>,
}

/// The game's tints: name and "r g b" text.
pub const TINTS: &[(&str, &str)] = &[
    ("red.tint", "0.95 0.3 0.3"),
    ("gold.tint", "1.0 0.8 0.25"),
    ("green.tint", "0.35 0.85 0.45"),
    ("blue.tint", "0.3 0.55 0.95"),
    ("violet.tint", "0.7 0.4 0.9"),
];

/// Reads `r g b` as three numbers.
#[derive(TypePath, Default)]
struct TintLoader;

impl AssetLoader for TintLoader {
    type Asset = Tint;
    type Settings = ();
    type Error = BevyError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &(),
        _: &mut LoadContext<'_>,
    ) -> Result<Tint, BevyError> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = String::from_utf8(bytes)?;
        let mut numbers = text.split_whitespace().map(str::parse::<f32>);
        let mut next = || -> Result<f32, BevyError> {
            Ok(numbers.next().ok_or("a tint is three numbers: r g b")??)
        };
        Ok(Tint {
            r: next()?,
            g: next()?,
            b: next()?,
        })
    }

    fn extensions(&self) -> &[&str] {
        &["tint"]
    }
}

/// Makes the game's tints the default asset source, in memory (so it works
/// on the web too). Call it before adding the asset plugin.
pub fn add_assets(app: &mut App) {
    let root = Dir::default();
    for (name, text) in TINTS {
        root.insert_asset_text(Path::new(name), text);
    }
    app.register_asset_source(
        AssetSourceId::Default,
        AssetSourceBuilder::new(move || Box::new(MemoryAssetReader { root: root.clone() })),
    );
}

/// Paints each skinned `Draw` with its tint, once the tint has loaded.
pub(crate) fn apply_skins(tints: Res<Assets<Tint>>, mut skinned: Query<(&Skin, &mut Draw)>) {
    for (skin, mut draw) in &mut skinned {
        if let Some(t) = tints.get(&skin.tint)
            && (draw.r, draw.g, draw.b) != (t.r, t.g, t.b)
        {
            (draw.r, draw.g, draw.b) = (t.r, t.g, t.b);
        }
    }
}

/// Teaches the app tints.
pub(crate) struct SkinPlugin;

impl Plugin for SkinPlugin {
    fn build(&self, app: &mut App) {
        app.init_asset::<Tint>()
            .init_asset_loader::<TintLoader>()
            .expose_to_mods::<Skin>()
            .add_systems(PostUpdate, apply_skins.before(crate::api::draw_shapes));
    }
}
