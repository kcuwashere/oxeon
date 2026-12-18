// Read-only queries are `Copy` in Bevy: one used after it's moved into a
// `move` closure, moved into two closures, in a tuple moved twice, and a
// closure holding one copied and cloned. `tests/ui.rs` runs it as a mod
// and, compiled by rustc, as part of the game, and compares the texts.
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

fn count(scores: &Query<&Score>) -> usize {
    let mut n = 0;
    for _ in scores {
        n += 1;
    }
    n
}

fn label(mut labels: Query<&mut Text, With<Label>>, scores: Query<&Score>) {
    let sum = move || {
        let mut n = 0;
        for s in &scores {
            n += s.0;
        }
        n
    };
    let twice = move || count(&scores) * 2;
    let after = count(&scores);
    let copied = sum;
    #[allow(clippy::clone_on_copy)] // `Clone` is what is shown
    let cloned = copied.clone();
    let pair = (scores, 10);
    let first = move || count(&pair.0) + pair.1;
    let second = move || count(&pair.0) + pair.1 * 2;
    let outer = move || {
        let a = move || count(&scores);
        let b = move || count(&scores) + 1;
        a() + b()
    };
    for mut text in &mut labels {
        text.0 = format!(
            "sum {} {} {} twice {} after {} pair {} {} outer {} {}",
            sum(),
            copied(),
            cloned(),
            twice(),
            after,
            first(),
            second(),
            outer(),
            outer()
        );
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup).add_systems(Update, label);
}
