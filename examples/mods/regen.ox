// A minimal Oxeon mod: regenerates health over time.
// `Health` and `Time` come from the host game via Bevy's type registry.

#[derive(Component, Reflect)]
struct Regen {
    per_sec: f32,
}

fn regen(time: Res<Time>, mut q: Query<(&mut Health, &Regen)>) {
    for (mut hp, regen) in &mut q {
        hp.0 += regen.per_sec * time.delta_secs();
    }
}
