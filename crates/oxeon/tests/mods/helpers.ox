// Systems lending their queries to helper functions (`&Query`,
// `&mut Query`), which call `get`, `get_mut` and iterate them.
// `tests/ui.rs` runs it as a mod and, compiled by rustc, as part of the
// game, and compares the texts.
use bevy::prelude::*;
use bevy_ui::widget::Text;

#[derive(Component)]
struct Label;

#[derive(Component)]
struct Score(u32);

#[derive(Component)]
struct Tally;

fn setup(mut commands: Commands) {
    commands
        .spawn((Text::new("total"), Label))
        .with_children(|p| {
            p.spawn((Text::new("a"), Score(3)));
            p.spawn((Text::new("bb"), Score(4)));
            p.spawn(Text::new("c"));
        });
    commands.spawn((Text::new("tally"), Tally));
}

/// `get` on a query the helper is lent.
fn text_of(texts: &Query<&Text, Without<Label>>, e: Entity) -> String {
    match texts.get(e) {
        Ok(t) => t.0.clone(),
        Err(_) => String::from("?"),
    }
}

/// Iterating a lent query, both ways Bevy allows.
fn sum(scores: &Query<&Score>) -> u32 {
    let mut n = 0;
    for s in scores.iter() {
        n += s.0;
    }
    for s in scores {
        n += s.0;
    }
    n
}

fn score_of(scores: &Query<&Score>, e: Entity) -> Option<u32> {
    scores.get(e).ok().map(|s| s.0)
}

/// Passes the query on to another helper.
fn twice(scores: &Query<&Score>, e: Entity) -> u32 {
    score_of(scores, e).unwrap_or(0) * 2
}

/// A reference into the query's rows, borrowing the query.
fn longest<'a>(texts: &'a Query<&Text, Without<Label>>, children: &Children) -> &'a str {
    let mut best = "";
    for c in children.iter() {
        match texts.get(c) {
            Ok(t) if t.0.len() > best.len() => best = t.0.as_str(),
            _ => {}
        }
    }
    best
}

/// `get_mut` on a query lent mutably, which has `Entity` in it.
fn exclaim(texts: &mut Query<(Entity, &mut Text), Without<Label>>, e: Entity) {
    match texts.get_mut(e) {
        Ok((_, mut t)) if !t.0.ends_with('!') => t.0.push('!'),
        _ => {}
    }
}

fn bump(mut texts: Query<(Entity, &mut Text), Without<Label>>, scores: Query<(Entity, &Score)>) {
    for (e, s) in &scores {
        if s.0 > 3 {
            exclaim(&mut texts, e);
        }
    }
}

fn label(
    mut labels: Query<(&mut Text, &Children), With<Label>>,
    texts: Query<&Text, Without<Label>>,
    scores: Query<&Score>,
) {
    for (mut text, children) in &mut labels {
        let mut out = format!("sum {}", sum(&scores));
        for c in children.iter() {
            out.push_str(&format!(" {}={}", text_of(&texts, c), twice(&scores, c)));
        }
        out.push_str(&format!(" longest {}", longest(&texts, children)));
        text.0 = out;
    }
}

/// Writes to a query lent mutably.
fn append(tallies: &mut Query<&mut Text, With<Tally>>, s: &str) {
    for mut t in tallies.iter_mut() {
        t.0.push_str(s);
    }
}

/// Lends a `&mut` query it's lent on, twice in a row.
fn append_twice(tallies: &mut Query<&mut Text, With<Tally>>, s: &str) {
    append(tallies, s);
    append(tallies, s);
}

/// Queries with `Added` and `Changed` filters, lent.
fn fresh(added: &Query<&Score, Added<Score>>, changed: &Query<&Score, Changed<Score>>) -> String {
    let mut a = 0;
    for _ in added.iter() {
        a += 1;
    }
    let mut c = 0;
    for _ in changed {
        c += 1;
    }
    format!(" added {} changed {}", a, c)
}

/// A second system lending its queries to `sum`, as `label` does.
fn tally(
    mut tallies: Query<&mut Text, With<Tally>>,
    scores: Query<&Score>,
    added: Query<&Score, Added<Score>>,
    changed: Query<&Score, Changed<Score>>,
) {
    let line = format!(" |sum {}{}", sum(&scores), fresh(&added, &changed));
    append(&mut tallies, &line);
    append(&mut tallies, ";");
    append_twice(&mut tallies, ".");
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup)
        .add_systems(Update, (bump, label, tally).chain());
}
