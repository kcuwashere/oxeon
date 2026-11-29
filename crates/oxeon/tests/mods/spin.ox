// Never returns, so it runs out of fuel.
fn spin(mut q: Query<&mut Health>) {
    loop {
        for mut hp in &mut q {
            hp.0 += 1.0;
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, spin);
}
