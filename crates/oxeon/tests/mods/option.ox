// Tops health up to 10 using `Option`, which comes with the language.
fn missing(hp: f32) -> Option<f32> {
    if hp < 10.0 { Some(10.0 - hp) } else { None }
}

fn top_up(mut q: Query<&mut Health>) {
    for mut hp in &mut q {
        if let Some(amount) = missing(hp.0) {
            hp.0 += amount;
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, top_up);
}
