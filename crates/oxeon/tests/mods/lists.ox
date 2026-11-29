// Builds a big list every frame; the arena is reset between calls, so the
// memory doesn't add up.
fn tally(mut score: ResMut<Score>, q: Query<&Health>) {
    let mut healths = Vec::new();
    for hp in &q {
        healths.push(hp.0);
    }
    let mut filler: Vec<u32> = Vec::new();
    let mut i = 0;
    while i < 100000 {
        filler.push(i);
        i += 1;
    }
    let mut best = 0.0;
    for h in &healths {
        if *h > best {
            best = *h;
        }
    }
    score.changed = best as u32 + filler.len() as u32;
    // Frames run: a mod disabled by running out of memory would stop here.
    score.added += 1;
}

pub fn plugin(app: &mut App) {
    app.add_systems(Update, tally);
}
