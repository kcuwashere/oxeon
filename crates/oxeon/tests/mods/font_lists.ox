// Font lists (`TextFont`'s font a `FontSource::List`, which holds
// `FontSource`s, lists among them). `tests/ui.rs` runs it as a mod and,
// compiled by rustc, as part of the game, and compares what each built.
use bevy::prelude::*;
use bevy_text::{Font, FontSource, GenericFontFamily, TextFont};
use bevy_ui::widget::Text;

/// The text a system writes what it saw of the fonts in.
#[derive(Component)]
struct Seen;

fn setup(mut commands: Commands, assets: Res<AssetServer>) {
    let bold: Handle<Font> = assets.load("fonts/bold.ttf");
    commands.spawn((
        Text::new("list"),
        TextFont::from(FontSource::List(vec![
            FontSource::Family("Fira Sans".into()),
            FontSource::Generic(GenericFontFamily::Monospace),
        ])),
    ));
    commands.spawn((
        Text::new("nested"),
        TextFont::from(FontSource::List(vec![
            FontSource::List(vec![FontSource::Families("Arial, serif".into())]),
            FontSource::List(Vec::new()),
            FontSource::Handle(bold),
        ]))
        .with_font_size(14.0),
    ));
    commands.spawn((Text::new("wrap"), TextFont::from("Noto Sans")));
    commands.spawn((
        Text::new("generic"),
        TextFont::from(FontSource::list([
            GenericFontFamily::SansSerif,
            GenericFontFamily::Monospace,
        ])),
    ));
    commands.spawn((Text::new("-"), Seen));
}

/// A font as the mod shows it, lists by their elements.
fn describe(font: &FontSource) -> String {
    match font {
        FontSource::Handle(h) if *h == Handle::default() => "default".to_string(),
        FontSource::Handle(_) => "handle".to_string(),
        FontSource::Family(f) => format!("family {f}"),
        FontSource::Families(f) => format!("families {f}"),
        FontSource::Generic(g) => format!("{g:?}"),
        FontSource::List(l) => {
            let all: Vec<String> = l.iter().map(describe).collect();
            format!("[{}]", all.join(", "))
        }
    }
}

/// What each text's font is, written into the `Seen` text; the `wrap`
/// font is put in a list with a fallback, a list's first element changed,
/// and a new text spawned with a list holding a handle the system loads.
#[allow(clippy::type_complexity)]
fn fonts(
    mut q: Query<(&mut TextFont, &Text), Without<Seen>>,
    mut seen: Query<&mut Text, With<Seen>>,
    mut commands: Commands,
    assets: Res<AssetServer>,
    mut done: Local<bool>,
) {
    let mut out = Vec::new();
    for (mut font, text) in &mut q {
        out.push(format!("{}={}", text.0, describe(&font.font)));
        if *done {
            continue;
        }
        if text.0 == "wrap" {
            let old = font.font.clone();
            font.font = FontSource::List(vec![
                old,
                FontSource::List(vec![FontSource::Generic(GenericFontFamily::Serif)]),
            ]);
        } else if text.0 == "list" {
            let FontSource::List(l) = &mut font.font else {
                continue;
            };
            l[0] = FontSource::Family("Changed".into());
            l.push(FontSource::default());
        }
    }
    if !*done {
        let deep = FontSource::Family("Deep".into());
        commands.spawn((
            Text::new("made"),
            TextFont::from(FontSource::List(vec![
                FontSource::Handle(assets.load("fonts/sans.ttf")),
                FontSource::List(vec![FontSource::List(vec![deep])]),
            ])),
        ));
    }
    *done = true;
    out.sort();
    for mut text in &mut seen {
        if text.0 == "-" {
            text.0 = out.join(" ");
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup);
    app.add_systems(Update, fonts);
}
