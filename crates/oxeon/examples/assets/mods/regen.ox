// Regenerates health over time. `Health`, `Regen` and `Time` come from the
// game; edit the rate and run the demo again (or use `--features hot-reload`
// and edit it while the demo runs).
fn regen(time: Res<Time>, mut q: Query<(&mut Health, &Regen)>) {
    for (mut hp, regen) in &mut q {
        if hp.current < hp.max {
            hp.current += regen.per_sec * time.delta_secs();
            if hp.current > hp.max {
                hp.current = hp.max;
            }
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, regen);
}
