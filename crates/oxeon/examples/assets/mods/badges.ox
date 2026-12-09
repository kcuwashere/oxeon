// Gives a badge a picture, then swaps it. `Badge` and `Picture` come from the
// game; `AssetServer` and `Handle` from Bevy. `assets.load(..)` of a path
// gives the same handle the game has for that path.
use bevy::prelude::*;

use crate::{Badge, Picture};

fn spawn(mut commands: Commands, assets: Res<AssetServer>) {
    commands.spawn(Badge {
        picture: assets.load("bronze.pic"),
        swaps: 0,
    });
}

fn upgrade(mut q: Query<&mut Badge>, assets: Res<AssetServer>) {
    for mut badge in &mut q {
        if badge.swaps == 0 {
            let silver: Handle<Picture> = assets.load("silver.pic");
            badge.picture = silver;
            badge.swaps += 1;
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, spawn);
    app.add_systems(Update, upgrade);
}
