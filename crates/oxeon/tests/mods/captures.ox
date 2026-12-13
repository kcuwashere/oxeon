// Closure observers owning memory: each button's observer captures a
// `String`, `Vec`s and `Box`es by move, changes them on each press, and
// drops them once when it goes. `tests/ui.rs` runs it as a mod and,
// compiled by rustc, as part of the game, and compares what they say.
use super::say;
use bevy::prelude::*;
use bevy_ui::widget::Text;
use bevy_ui_widgets::{Activate, Button};

/// Says when it's dropped.
struct Noisy(String);

impl Drop for Noisy {
    fn drop(&mut self) {
        say(format!("drop {}", self.0));
    }
}

/// What a button's observer owns.
struct Kept {
    name: String,
    seen: Vec<u32>,
    step: Box<u32>,
    presses: Vec<Noisy>,
    last: Option<Box<Noisy>>,
}

impl Drop for Kept {
    fn drop(&mut self) {
        say(format!("drop {} after {:?}", self.name, self.seen));
    }
}

fn setup(mut commands: Commands) {
    for i in 0..3u32 {
        let name = format!("button {i}");
        let mut kept = Kept {
            name: name.clone(),
            seen: Vec::new(),
            step: Box::new(i * 10 + 1),
            presses: Vec::new(),
            last: None,
        };
        commands.spawn((Button, Text::new(name))).observe(
            move |press: On<Activate>, mut commands: Commands| {
                let n = kept.seen.len() as u32;
                kept.seen.push(*kept.step + n);
                *kept.step += 1;
                kept.presses.push(Noisy(format!("{} press {n}", kept.name)));
                // The last one before it is dropped here.
                kept.last = Some(Box::new(Noisy(format!("{} last {n}", kept.name))));
                say(format!("{} pressed: {:?}", kept.name, kept.seen));
                if kept.seen.len() == 3 {
                    commands.entity(press.entity).despawn();
                }
            },
        );
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
}
