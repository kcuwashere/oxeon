// Reads the game's `Hit` messages, and tells another system about kills
// with a message type of its own; that one reports back to the game.
use bevy::prelude::*;

use crate::{Health, Hit, Score, Scored};

#[derive(Message)]
struct Killed {
    points: u32,
}

fn take_hits(
    mut hits: MessageReader<Hit>,
    mut q: Query<&mut Health>,
    mut killed: MessageWriter<Killed>,
) {
    for hit in hits.read() {
        for mut hp in &mut q {
            let was_alive = hp.0 > 0.0;
            hp.0 -= hit.damage;
            if was_alive && hp.0 <= 0.0 {
                killed.write(Killed { points: 10 });
            }
        }
    }
}

fn score(
    mut kills: MessageReader<Killed>,
    mut score: ResMut<Score>,
    mut out: MessageWriter<Scored>,
) {
    for kill in kills.read() {
        score.added += kill.points;
        out.write(Scored { total: score.added });
    }
}

pub fn plugin(app: &mut App) {
    app.add_message::<Killed>()
        .add_systems(Update, (take_hits, score).chain());
}
