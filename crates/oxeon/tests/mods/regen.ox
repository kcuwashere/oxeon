// `Health`, `Regen` and `Time` come from the game.
fn regen(time: Res<Time>, mut q: Query<(&mut Health, &Regen)>) {
    for (mut hp, regen) in &mut q {
        hp.0 += regen.per_sec * time.delta_secs();
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, regen);
}
