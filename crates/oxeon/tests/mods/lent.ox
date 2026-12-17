// Queries lent other than straight to a helper: captured by closures
// (`Fn` reading with `get`, `FnMut` writing with `get_mut`), and passed
// through a function pointer and a `dyn Fn`. `tests/ui.rs` runs it as a
// mod and, compiled by rustc, as part of the game, and compares the texts.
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

/// A boxed function of a lent query.
/// A function of a lent filtered query, as a `dyn Fn`.
type Counter = dyn Fn(&Query<&Text, Without<Label>>) -> usize;

type Scorer = Box<dyn Fn(&Query<&Score>) -> u32>;

fn sum(scores: &Query<&Score>) -> u32 {
    let mut n = 0;
    for s in scores {
        n += s.0;
    }
    n
}

fn count(texts: &Query<&Text, Without<Label>>) -> usize {
    let mut n = 0;
    for _ in texts.iter() {
        n += 1;
    }
    n
}

/// Closures in a helper capturing the `&Query` it's lent: moved in, and
/// borrowed.
fn doubled(scores: &Query<&Score>) -> u32 {
    let moved = move || sum(scores) * 2;
    let borrowed = || sum(scores);
    moved() + borrowed()
}

/// A query captured by closures: one reading it, one writing through it.
fn exclaim(mut texts: Query<&mut Text, Without<Label>>, scores: Query<(Entity, &Score)>) {
    let score = |e: Entity| scores.get(e).ok().map(|(_, s)| s.0);
    let mut shout = |e: Entity| match texts.get_mut(e) {
        Ok(mut t) if !t.0.ends_with('!') => t.0.push('!'),
        _ => {}
    };
    for (e, _) in &scores {
        if score(e).unwrap_or(0) > 3 {
            shout(e);
        }
    }
    let total = || {
        let mut n = 0;
        for (_, s) in &scores {
            n += s.0;
        }
        n
    };
    let n = total();
    for mut t in &mut texts {
        if t.0 == "c" {
            t.0 = format!("c{}", n);
        }
    }
}

/// Queries lent through a function pointer and a `dyn Fn`, and a
/// closure capturing one lending it on.
fn label(
    mut labels: Query<(&mut Text, &Children), With<Label>>,
    texts: Query<&Text, Without<Label>>,
    scores: Query<&Score>,
    kids: Query<&Children>,
) {
    let by_pointer: fn(&Query<&Score>) -> u32 = sum;
    let by_dyn: &Counter = &count;
    let boxed: Scorer = Box::new(|q: &Query<&Score>| sum(q) * 10);
    let name = |e: Entity| texts.get(e).map(|t| t.0.clone()).unwrap_or_default();
    let summed = || sum(&scores) + 1;
    // A query only a closure iterates, and one a closure in a closure gets.
    let kid_count = || {
        let mut n = 0;
        for c in &kids {
            n += c.len();
        }
        n
    };
    let has_text = |e: Entity| {
        let inner = || texts.get(e).is_ok();
        inner()
    };
    for (mut text, children) in &mut labels {
        let mut out = format!(
            "sum {} count {} boxed {} summed {} doubled {} kids {}",
            by_pointer(&scores),
            by_dyn(&texts),
            boxed(&scores),
            summed(),
            doubled(&scores),
            kid_count()
        );
        for c in children.iter() {
            out.push_str(&format!(" {}{}", name(c), has_text(c)));
        }
        text.0 = out;
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup)
        .add_systems(Update, (exclaim, label).chain());
}
