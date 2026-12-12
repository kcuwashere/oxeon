// Images in UI nodes (`ImageNode`) and fonts (`TextFont`'s `font`, a
// `FontSource`). `tests/ui.rs` runs it as a mod and, compiled by rustc, as
// part of the game, and compares what each built.
use bevy::prelude::*;
use bevy_color::Color;
use bevy_image::Image;
use bevy_math::{Rect, Vec2};
use bevy_text::{Font, FontSource, FontWeight, GenericFontFamily, TextFont};
use bevy_ui::Node;
use bevy_ui::widget::{ImageNode, NodeImageMode, Text};

/// A node whose image a system looks at and changes.
#[derive(Component)]
struct Look;

/// The text a system writes what it saw of the fonts in.
#[derive(Component)]
struct Seen;

fn setup(mut commands: Commands, assets: Res<AssetServer>) {
    let icon: Handle<Image> = assets.load("icon.png");
    commands.spawn((
        Node::default(),
        ImageNode::new(icon.clone()),
        Text::new("icon"),
    ));
    commands.spawn((ImageNode::default(), Text::new("default"), Look));
    commands.spawn((
        ImageNode::solid_color(Color::srgb(1.0, 0.0, 0.0)).with_flip_x(),
        Text::new("red"),
    ));
    commands.spawn((
        ImageNode::from(icon)
            .with_mode(NodeImageMode::Tiled {
                tile_x: true,
                tile_y: false,
                stretch_value: 2.0,
            })
            .with_rect(Rect {
                min: Vec2::new(0.0, 0.0),
                max: Vec2::new(8.0, 4.0),
            })
            .with_flip_y(),
        Text::new("tiled"),
    ));
    let bold: Handle<Font> = assets.load("fonts/bold.ttf");
    commands.spawn((
        Text::new("bold"),
        TextFont::from(bold.clone()).with_font_size(20.0),
    ));
    commands.spawn((
        Text::new("sans"),
        TextFont {
            font: FontSource::Family("Fira Sans".into()),
            ..default()
        },
    ));
    commands.spawn((
        Text::new("mono"),
        TextFont::from(GenericFontFamily::Monospace),
    ));
    commands.spawn((
        Text::new("named"),
        TextFont::default().with_family("Noto Sans"),
    ));
    commands.spawn((Text::new("css"), TextFont::from("Arial, sans-serif")));
    commands.spawn((
        Text::new("borrowed"),
        TextFont::from(&bold).with_font_size(12.0),
    ));
    commands.spawn((
        Text::new("bold too"),
        TextFont::default()
            .with_font(bold)
            .with_font_weight(FontWeight::BOLD),
    ));
    commands.spawn((Text::new("-"), Seen));
}

/// The default node's image is Bevy's transparent one, not
/// `Handle::default()`: it compares so, and is tinted and flipped.
fn look(mut q: Query<(&mut ImageNode, &mut Text), With<Look>>) {
    for (mut node, mut text) in &mut q {
        if text.0 != "default" {
            continue;
        }
        let transparent = node.image == ImageNode::default().image;
        let plain = node.image == Handle::default();
        text.0 = format!("default transparent={transparent} plain={plain}");
        node.color = Color::srgb(0.0, 0.0, 1.0);
        node.flip_x = true;
    }
}

/// What each text's font is (texts without images), written into the
/// `Seen` text; the generic one is
/// changed to a family, the family to a handle the system loads.
#[allow(clippy::type_complexity)]
fn fonts(
    mut q: Query<(&mut TextFont, &Text), (Without<Seen>, Without<ImageNode>)>,
    mut seen: Query<&mut Text, With<Seen>>,
    assets: Res<AssetServer>,
) {
    let mut out = Vec::new();
    for (mut font, text) in &mut q {
        let what = match &font.font {
            FontSource::Handle(h) if *h == Handle::default() => "default".to_string(),
            FontSource::Handle(_) => "handle".to_string(),
            FontSource::Family(f) => format!("family {f}"),
            FontSource::Families(f) => format!("families {f}"),
            FontSource::Generic(g) => format!("{g:?}"),
            // (`List`, which mods don't see.)
            _ => "other".to_string(),
        };
        out.push(format!("{}={what}", text.0));
        if text.0 == "mono" {
            font.font = FontSource::Family("Mono X".into());
        } else if text.0 == "sans" {
            font.font = FontSource::Handle(assets.load("fonts/sans.ttf"));
        }
    }
    out.sort();
    for mut text in &mut seen {
        if text.0 == "-" {
            text.0 = out.join(" ");
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
    app.add_systems(Update, (look, fonts));
}
