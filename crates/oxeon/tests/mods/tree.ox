// A tree of UI nodes, built with `with_children`, `with_child` and
// `children!`, with `TextFont`s. `tests/ui.rs` runs it as a mod and,
// compiled by rustc, as part of the game, and compares the trees.
use bevy::prelude::*;
use bevy_text::{FontSize, FontWeight, TextFont};
use bevy_ui::widget::Text;
use bevy_ui::{Node, px};

#[derive(Component)]
struct Grow;

/// A text that says how many children it has.
#[derive(Component)]
struct Counted;

fn setup(mut commands: Commands) {
    let panel = commands
        .spawn((
            Node {
                width: px(200),
                ..default()
            },
            Text::new("panel"),
        ))
        .with_children(|parent| {
            parent.spawn((Text::new("title"), TextFont::from_font_size(24.0)));
            let row = parent
                .spawn((
                    Node {
                        width: px(50),
                        ..default()
                    },
                    Text::new("row"),
                ))
                .with_children(|row| {
                    row.spawn(Text::new("a"));
                    row.spawn((Grow, Text::new("b"), TextFont::default()));
                })
                .id();
            let target = parent.target_entity();
            parent.spawn((
                Text::new("tail"),
                TextFont {
                    font_size: FontSize::Px(10.0),
                    weight: FontWeight::BOLD,
                    ..default()
                },
            ));
            // The ids are the ones `with_children` and `spawn` gave.
            commands_note(target, row);
        })
        .with_child(Text::new("last"))
        .id();
    commands.spawn((
        Counted,
        Text::new("list"),
        children![
            Text::new("one"),
            (
                Text::new("two"),
                TextFont::from_font_size(12.0).with_font_size(14.0)
            ),
            (
                Text::new("three"),
                children![Text::new("nested"), (Text::new("deeper"), children![])]
            ),
        ],
    ));
    let _ = panel;
    // Inserting `children!` replaces the entity's `Children`: the child it
    // had loses its `ChildOf`, as in Bevy.
    let swap = commands
        .spawn((Text::new("swap"), children![Text::new("old")]))
        .id();
    commands.entity(swap).insert(children![Text::new("new")]);
    // An empty bundle, as Bevy's `()`.
    commands.spawn(()).with_children(|empty| {
        empty.spawn(Text::new("orphan's child"));
    });
}

/// Nothing to do with the ids, but they must be entities.
fn commands_note(target: Entity, row: Entity) {
    let _ = (target, row);
}

/// Gives the `Grow` text, of Bevy's default size (`Rem(1.0)`), a size in
/// pixels.
fn grow(mut fonts: Query<&mut TextFont, With<Grow>>) {
    for mut font in &mut fonts {
        if let FontSize::Rem(r) = font.font_size {
            font.font_size = FontSize::Px(r * 16.0 + 1.0);
        }
    }
}

/// Writes the number of children, and the first one's text, in each
/// `Counted` text.
fn count(
    mut counted: Query<(&mut Text, &Children), With<Counted>>,
    texts: Query<&Text, Without<Counted>>,
) {
    for (mut text, children) in &mut counted {
        let first = match children.iter().next() {
            Some(child) => match texts.get(child) {
                Ok(t) => t.0.clone(),
                Err(_) => String::from("?"),
            },
            None => String::from("none"),
        };
        **text = format!("list of {}, first {}", children.len(), first);
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup)
        .add_systems(Update, (grow, count));
}
