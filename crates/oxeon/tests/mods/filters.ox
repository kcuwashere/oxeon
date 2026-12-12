// Query filters and data written as type aliases: a tuple of filters, an
// alias of an alias, a generic alias, an alias from another module, an
// aliased tuple of items.
// `tests/ui.rs` runs it as a mod and, compiled by rustc, as part of the
// game, and compares the texts. Without their filters the `&mut Text`
// queries would conflict (Bevy's B0001) and the game would panic.
use bevy::prelude::*;
use bevy_ui::widget::Text;

#[derive(Component)]
struct Boss;

#[derive(Component)]
struct Shield;

type Not<T> = Without<T>;
mod kinds {
    use super::{Boss, Not, Shield};
    use bevy::prelude::*;
    pub(super) type Minion = (Not<Boss>, Without<Shield>);
}
type Plain = kinds::Minion;
type Guard<'a> = (&'a mut Text, &'a Shield);

fn setup(mut commands: Commands) {
    commands.spawn((Text::new("boss"), Boss));
    commands.spawn((Text::new("guard"), Shield));
    commands.spawn(Text::new("minion"));
    commands.spawn((Text::new("shielded boss"), Boss, Shield));
}

fn mark(
    mut bosses: Query<&mut Text, With<Boss>>,
    mut minions: Query<&mut Text, Plain>,
    mut guards: Query<Guard, Not<Boss>>,
) {
    for mut t in &mut bosses {
        t.0.push('!');
    }
    for mut t in &mut minions {
        t.0.push('.');
    }
    for (mut t, _) in &mut guards {
        t.0.push('+');
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup).add_systems(Update, mark);
}
