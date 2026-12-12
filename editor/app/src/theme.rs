//! The current theme as a resource of the editor's world (docs/editor/API.md,
//! "Theme"): [`Theme`], its colours as Bevy's `Color`, which plugins read as
//! `Res<editor::Theme>`. The core keeps the themes; when its current one
//! changes ([`oxeon_editor::Editor::theme_generation`]), [`sync`] writes the
//! resource again and restyles the core's own nodes ([`Styled`]).

use bevy_color::Color;
use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use bevy_text::{FontSize, LineHeight, TextColor, TextFont};
use bevy_ui::BackgroundColor;

use crate::Core;

/// The current theme: its name and tokens. Colours are Bevy's; `space` is
/// four spacing steps, smallest first; sizes are in logical pixels, and
/// `line_height` is a multiple of the font size.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
#[reflect(Resource, Component)]
pub struct Theme {
    pub name: String,
    pub surface: Color,
    pub surface_raised: Color,
    pub text: Color,
    pub text_muted: Color,
    pub accent: Color,
    pub selection: Color,
    pub warning: Color,
    pub error: Color,
    pub border: Color,
    pub space: Vec<f32>,
    pub font_size_small: f32,
    pub font_size: f32,
    pub font_size_large: f32,
    pub line_height: f32,
}

impl From<&oxeon_editor::Theme> for Theme {
    fn from(theme: &oxeon_editor::Theme) -> Theme {
        let t = &theme.tokens;
        let color = |hex: &str| {
            // (The core checked every colour when the theme was defined.)
            let [r, g, b] = oxeon_editor::parse_color(hex).unwrap_or_default();
            Color::srgb_u8(r, g, b)
        };
        Theme {
            name: theme.name.clone(),
            surface: color(&t.surface),
            surface_raised: color(&t.surface_raised),
            text: color(&t.text),
            text_muted: color(&t.text_muted),
            accent: color(&t.accent),
            selection: color(&t.selection),
            warning: color(&t.warning),
            error: color(&t.error),
            border: color(&t.border),
            space: t.space.to_vec(),
            font_size_small: t.font_size_small,
            font_size: t.font_size,
            font_size_large: t.font_size_large,
            line_height: t.line_height,
        }
    }
}

/// How one of the core's nodes is styled from the theme.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Styled {
    /// A background: `surface`.
    Surface,
    /// A title row or the command line: `surface_raised`, and its text in
    /// `text` at `font_size`.
    Raised,
}

/// The core's theme generation [`Theme`] was last written at.
#[derive(Resource)]
struct Seen(u64);

pub(crate) fn build(app: &mut bevy_app::App) {
    let core = app.world().resource::<Core>();
    let theme = Theme::from(core.editor.theme());
    let generation = core.editor.theme_generation();
    app.insert_resource(theme)
        .insert_resource(Seen(generation))
        .add_systems(bevy_app::First, sync.before(crate::events::deliver));
}

/// Styles `entity` as `role` with the current theme.
pub(crate) fn style(world: &mut World, entity: Entity, role: Styled) {
    let theme = world.resource::<Theme>().clone();
    let Ok(mut node) = world.get_entity_mut(entity) else {
        return;
    };
    match role {
        Styled::Surface => {
            node.insert((role, BackgroundColor(theme.surface)));
        }
        Styled::Raised => {
            node.insert((
                role,
                BackgroundColor(theme.surface_raised),
                TextColor(theme.text),
                TextFont {
                    font_size: FontSize::Px(theme.font_size),
                    ..TextFont::default()
                },
                LineHeight::RelativeToFont(theme.line_height),
            ));
        }
    }
}

/// When the core's current theme changed (chosen, or redefined), writes
/// [`Theme`] again and restyles the core's nodes. Runs in `First`, before
/// the events are delivered, so `core.theme_changed`'s observers and the
/// plugins' systems that frame read the new theme.
pub(crate) fn sync(world: &mut World) {
    let core = world.resource::<Core>();
    let generation = core.editor.theme_generation();
    if world.resource::<Seen>().0 == generation {
        return;
    }
    let theme = Theme::from(core.editor.theme());
    world.insert_resource(theme);
    world.resource_mut::<Seen>().0 = generation;
    let styled: Vec<(Entity, Styled)> = world
        .query::<(Entity, &Styled)>()
        .iter(world)
        .map(|(e, s)| (e, *s))
        .collect();
    for (entity, role) in styled {
        style(world, entity, role);
    }
}
