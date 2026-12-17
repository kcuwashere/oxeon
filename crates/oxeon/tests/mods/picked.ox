// Lent queries returned from functions (`-> &Query`, `-> &mut Query`,
// `-> Option<&Query>`, unwrapped), a lent query's variable assigned
// again (in a loop, an `if`'s arms), and a helper returning a closure
// that captures one. `tests/ui.rs` runs it as a mod and, compiled by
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

/// One of two lent queries, returned.
fn pick<'a, 'w, 's, 'x>(
    a: &'a Query<'w, 's, &'x Score>,
    b: &'a Query<'w, 's, &'x Score>,
    first: bool,
) -> &'a Query<'w, 's, &'x Score> {
    if first { a } else { b }
}

/// A lent query in an `Option`.
fn some<'a, 'w, 's, 'x>(
    q: &'a Query<'w, 's, &'x Score>,
    has: bool,
) -> Option<&'a Query<'w, 's, &'x Score>> {
    if has { Some(q) } else { None }
}

/// A lent `&mut Query`, returned and written through.
fn first_mut<'a, 'w, 's, 'x>(
    q: &'a mut Query<'w, 's, &'x mut Text, Without<Label>>,
) -> &'a mut Query<'w, 's, &'x mut Text, Without<Label>> {
    q
}

/// A closure capturing the lent query, returned.
fn summer<'a, 'w, 's, 'x>(q: &'a Query<'w, 's, &'x Score>) -> impl Fn() -> u32 + 'a {
    move || sum(q) + 1
}

/// The lent query's variable assigned again: in a loop, and by an `if`.
fn walk<'w, 's, 'x>(a: &Query<'w, 's, &'x Score>, b: &Query<'w, 's, &'x Score>) -> u32 {
    let mut cur = a;
    let mut n = 0;
    for i in 0..3 {
        if i == 1 {
            cur = b;
        }
        n += sum(cur);
    }
    let other = if n > 100 { a } else { b };
    n + sum(other)
}

fn shout(mut texts: Query<&mut Text, Without<Label>>, scores: Query<(Entity, &Score)>) {
    let mut ids = Vec::new();
    for (e, s) in &scores {
        if s.0 > 3 {
            ids.push(e);
        }
    }
    let lent = first_mut(&mut texts);
    for e in ids {
        let Ok(mut t) = lent.get_mut(e) else {
            continue;
        };
        t.0.push('!');
    }
}

fn label(
    mut labels: Query<&mut Text, With<Label>>,
    a: Query<&'static Score>,
    b: Query<&'static Score>,
) {
    let picked = sum(pick(&a, &b, false)) + sum(pick(&a, &b, true));
    let unwrapped = sum(some(&a, true).unwrap());
    let missing = some(&b, false).is_none();
    let walked = walk(&a, &b);
    let f = summer(&b);
    let Some(q) = some(&a, true) else {
        return;
    };
    for mut text in &mut labels {
        text.0 = format!(
            "picked {picked} unwrapped {unwrapped} missing {missing} walked {walked} summer {} let {}",
            f(),
            sum(q)
        );
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup)
        .add_systems(Update, (shout, label).chain());
}
