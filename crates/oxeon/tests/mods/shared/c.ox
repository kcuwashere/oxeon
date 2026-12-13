// A mod depending on another version of `common` (`common@0.2`, in
// rustc's build the module `common_v2`): its `Points` and `Hp` aren't
// `a.ox`'s and `b.ox`'s, as two versions of a crate in one Rust app.
use crate::common_v2::{Hp, Points};
use crate::{Go, say};
use bevy::prelude::*;

#[derive(Resource, Default)]
struct Ticks(u32);

fn spawn(mut commands: Commands) {
    commands.spawn(Hp(20));
}

fn tick(go: Res<Go>, mut points: ResMut<Points>, mut ticks: ResMut<Ticks>, mut q: Query<&mut Hp>) {
    if !go.0 {
        return;
    }
    points.total += 100;
    ticks.0 += 1000;
    for mut hp in &mut q {
        hp.0 -= 3;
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
        "c: points {} ticks {} hp {} in {}",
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
