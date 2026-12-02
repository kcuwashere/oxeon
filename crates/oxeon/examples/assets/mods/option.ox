// Tops health up to 10 using `Option`, its methods and a closure, which come
// with the language.
use bevy::prelude::*;

use crate::Health;

fn missing(hp: f32) -> Option<f32> {
    if hp < 10.0 { Some(10.0 - hp) } else { None }
}

fn top_up(mut q: Query<&mut Health>) {
    for mut hp in &mut q {
        let scale = 1.0;
        hp.0 += missing(hp.0).map(|amount| amount * scale).unwrap_or(0.0);
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, top_up);
}
