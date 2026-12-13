// A mod depending on `common` (`tests/shared.rs` builds it as a mod and,
// compiled by rustc, as a plugin of the game). `Ticks` is its own: `b.ox`
// has one too, a type of its own.
use crate::common::{Hp, Points};
use crate::{Go, say};
use bevy::prelude::*;

#[derive(Resource, Default)]
struct Ticks(u32);

fn spawn(mut commands: Commands) {
    commands.spawn(Hp(10));
}

fn tick(go: Res<Go>, mut points: ResMut<Points>, mut ticks: ResMut<Ticks>, mut q: Query<&mut Hp>) {
    if !go.0 {
        return;
    }
    points.total += 1;
    ticks.0 += 1;
    for mut hp in &mut q {
        hp.0 -= 1;
    }
}

fn report(go: Res<Go>, points: Res<Points>, ticks: Res<Ticks>, q: Query<&Hp>) {
    if !go.0 {
        return;
    }
    let mut hp = 0;
    let mut n = 0;
    for h in &q {
        hp += h.0;
        n += 1;
    }
    say(format!(
        "a: points {} ticks {} hp {} in {}",
        points.total, ticks.0, hp, n
    ));
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Points>();
    app.init_resource::<Ticks>();
    app.add_systems(Startup, spawn);
    app.add_systems(Update, tick);
    app.add_systems(PostUpdate, report);
}
