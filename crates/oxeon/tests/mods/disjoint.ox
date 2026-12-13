// Parameters of one system that Bevy lets meet: `&mut Text` queries kept
// apart by `With<Hot>` and `Without<Hot>`, two
// read-only queries of one component, two readers of one resource.
// `tests/ui.rs` runs it as a mod and, compiled by rustc, as part of the
// game, and compares the texts.
use bevy::prelude::*;
use bevy_ui::widget::Text;

#[derive(Component)]
struct Hot {
    heat: u32,
}

#[derive(Resource)]
struct Step(u32);

fn setup(mut commands: Commands) {
    commands.spawn((Text::new("hot"), Hot { heat: 2 }));
    commands.spawn(Text::new("cold"));
}

fn mark(
    mut hot: Query<&mut Text, With<Hot>>,
    mut cold: Query<&mut Text, Without<Hot>>,
    heat: Query<&Hot>,
    again: Query<(Entity, &Hot)>,
    step: Res<Step>,
    more: Res<Step>,
) {
    let mut n = step.0 + more.0;
    for h in &heat {
        n += h.heat;
    }
    for (_, h) in &again {
        n += h.heat;
    }
    for mut t in &mut hot {
        t.0.push_str(&n.to_string());
    }
    for mut t in &mut cold {
        t.0.push('.');
    }
}

pub fn plugin(app: &mut App) {
    app.insert_resource(Step(1))
        .add_systems(Startup, setup)
        .add_systems(Update, mark);
}
