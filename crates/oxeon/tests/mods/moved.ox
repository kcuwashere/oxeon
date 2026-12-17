// A system's own queries moved into `move` closures: read with `iter`
// and `get`, written with `get_mut` (the closure's copy is `mut`), lent
// on to a helper inside the closure, and moved into a closure that
// moves it into another. `tests/ui.rs` runs it as a mod and, compiled by
// rustc, as part of the game, and compares the texts.
use bevy::prelude::*;
use bevy_ui::widget::Text;

#[derive(Component)]
struct Label;

#[derive(Component)]
struct Score(u32);

fn setup(mut commands: Commands) {
    commands
        .spawn((Text::new("total"), Label))
        .with_children(|p| {
            p.spawn((Text::new("a"), Score(3)));
            p.spawn((Text::new("bb"), Score(4)));
            p.spawn(Text::new("c"));
        });
}

fn sum(scores: &Query<&Score>) -> u32 {
    let mut n = 0;
    for s in scores {
        n += s.0;
    }
    n
}

/// A query moved into an `FnMut` that writes through it.
fn shout(mut texts: Query<&mut Text, Without<Label>>, scores: Query<(Entity, &Score)>) {
    let mut ids = Vec::new();
    for (e, s) in &scores {
        if s.0 > 3 {
            ids.push(e);
        }
    }
    let mut loud = move |e: Entity| {
        let Ok(mut t) = texts.get_mut(e) else {
            return;
        };
        if !t.0.ends_with('!') {
            t.0.push('!');
        }
    };
    for e in ids {
        loud(e);
    }
}

/// Queries moved into closures that read them, lend them on, and move
/// them on into a closure of their own.
fn label(
    mut labels: Query<&mut Text, With<Label>>,
    texts: Query<&Text, Without<Label>>,
    scores: Query<&Score>,
    kids: Query<&Children>,
) {
    let count = move || {
        let mut n = 0;
        for _ in texts.iter() {
            n += 1;
        }
        n
    };
    let summed = move || sum(&scores) * 2;
    let nested = move || {
        let inner = move || {
            let mut n = 0;
            for c in &kids {
                n += c.len();
            }
            n
        };
        inner() + 1
    };
    for mut text in &mut labels {
        text.0 = format!("count {} summed {} kids {}", count(), summed(), nested());
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup)
        .add_systems(Update, (shout, label).chain());
}
