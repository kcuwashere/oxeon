//! Text fields (docs/editor/API.md, "UI", "Text fields"): a plugin puts
//! [`TextField`] on a node of its panel, and the core does the rest. A
//! left click on the field focuses it; while it's focused the keys go to
//! it, not to the command line, and the core edits a copy of its value
//! with the command line's editing ([`crate::command_line::edit`]: the
//! cursor, Backspace and Delete, Home and End, the paste). Enter writes
//! the copy into `value` and triggers [`TextSubmitted`] for the field's
//! entity; Escape drops the copy. Either unfocuses it, as do a click
//! elsewhere and the field going (its node despawned, `TextField` taken
//! off, its plugin unloaded or reloaded, which closes its panels).
//!
//! Plugins still get no keys (API.md, "Input"): what's typed stays in
//! [`Focus`], a resource of the core's, until Enter, and the core draws it
//! in a node of its own under the field ([`HiddenFromMods`], so no
//! plugin's query reads its `Text`). The plugin reads `value` once it's
//! submitted.

use bevy::input::ButtonState;
use bevy::input::keyboard::KeyboardInput;
use bevy::input::mouse::{MouseButton, MouseButtonInput};
use bevy_app::{App, Update};
use bevy_ecs::message::{MessageCursor, Messages};
use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use bevy_reflect::std_traits::ReflectDefault;
use bevy_text::TextSpan;
use bevy_ui::widget::Text;
use bevy_ui::{CalculatedClip, ComputedNode, Display, Node, UiGlobalTransform};
use oxeon::{HiddenFromMods, OxeonAppExt};

use crate::command_line::{self, Clipboard, Held};
use crate::mouse::{self, Mouse};
use crate::theme::{self, Styled};

/// The longest value a field takes as it's typed or pasted, in bytes.
pub const MAX_FIELD: usize = 4096;

/// A text field: a plugin's node the user types into. `value` is the
/// text, which the plugin sets and reads; the core writes it on Enter.
/// `focused` says whether the keys go to it now (the core keeps it so: a
/// plugin's write to it changes nothing), so a plugin can leave a
/// focused field in place rather than make its rows again.
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Component, Default)]
pub struct TextField {
    pub value: String,
    pub focused: bool,
}

/// Enter in a field: its `value` holds what was typed. Triggered for the
/// field's entity, so a plugin observes it globally
/// (`app.add_observer`) or on the field (`.observe(..)`); only the editor
/// triggers it. It carries the entity alone: a plugin reads the value
/// from its own field (other plugins' queries don't reach it).
#[derive(EntityEvent, Reflect, Clone, Copy, Debug, PartialEq)]
pub struct TextSubmitted {
    pub entity: Entity,
}

/// The field being typed into, if any: its entity, the text as typed so
/// far, and the cursor (a character index into it).
#[derive(Resource, Default, Debug)]
pub struct Focus(Option<Editing>);

#[derive(Debug)]
struct Editing {
    field: Entity,
    text: String,
    cursor: usize,
}

/// The core's node drawing a field's text: a `Text` (before the cursor)
/// with two spans (the character at the cursor, and the rest).
#[derive(Component, Debug, Clone, Copy)]
struct Drawn(Entity);

pub(crate) fn build(app: &mut App) {
    app.register_type::<TextField>()
        .expose_to_mods::<TextField>()
        .expose_host_event_to_mods::<TextSubmitted>()
        .init_resource::<Focus>()
        .add_systems(
            Update,
            (
                press.after(mouse::pointer).before(command_line::keys),
                draw.after(command_line::keys),
            ),
        );
}

/// The field the keys go to, if any.
pub fn focused(world: &World) -> Option<Entity> {
    world
        .get_resource::<Focus>()
        .and_then(|focus| focus.0.as_ref())
        .map(|editing| editing.field)
}

/// Focuses `field` (as a click on it does), dropping what was typed in
/// another; its value is typed on from the end. False, and nothing
/// focused, if it isn't a text field.
pub fn focus(world: &mut World, field: Entity) -> bool {
    // What the field may hold as typed: one line, within the bound (read
    // no further, however long the plugin made it).
    let Some(text) = world
        .get::<TextField>(field)
        .map(|f| command_line::pasted(&f.value, MAX_FIELD))
    else {
        world.resource_mut::<Focus>().0 = None;
        return false;
    };
    let cursor = text.chars().count();
    let before = world.resource_mut::<Focus>().0.replace(Editing {
        field,
        text,
        cursor,
    });
    // Said at once, so the plugin's systems this frame leave it be.
    mark(world, before.map(|e| e.field), field);
    true
}

/// `focused` moved from `before` to `field`, on the components.
fn mark(world: &mut World, before: Option<Entity>, field: Entity) {
    if let Some(before) = before.filter(|b| *b != field)
        && let Some(mut f) = world.get_mut::<TextField>(before)
    {
        f.focused = false;
    }
    if let Some(mut f) = world.get_mut::<TextField>(field) {
        f.focused = true;
    }
}

/// Drops the focus if its field went (despawned, or `TextField` taken
/// off) or is no longer shown (its panel hidden): the keys go to the
/// command line again, never to a field the user can't see.
pub(crate) fn keep(world: &mut World) {
    let Some(field) = focused(world) else {
        return;
    };
    if world.get::<TextField>(field).is_none() {
        world.resource_mut::<Focus>().0 = None;
    } else if !shown(world, field) {
        world.resource_mut::<Focus>().0 = None;
        if let Some(mut f) = world.get_mut::<TextField>(field) {
            f.focused = false;
        }
    }
}

/// A key for the focused field (`held` the modifiers): edits it, or on
/// Enter writes its value, unfocuses it and triggers [`TextSubmitted`],
/// on Escape unfocuses it.
pub(crate) fn key(
    world: &mut World,
    key: &KeyboardInput,
    held: Held,
    clipboard: &mut dyn Clipboard,
) {
    use bevy::input::keyboard::Key;
    if key.state != ButtonState::Pressed {
        return;
    }
    let mut focus = world.resource_mut::<Focus>();
    let Some(editing) = focus.0.as_mut() else {
        return;
    };
    match &key.logical_key {
        Key::Enter => {
            let Some(Editing { field, text, .. }) = focus.0.take() else {
                return;
            };
            let Some(mut value) = world.get_mut::<TextField>(field) else {
                return;
            };
            value.value = text;
            value.focused = false;
            world.trigger(TextSubmitted { entity: field });
        }
        Key::Escape => {
            let field = editing.field;
            focus.0 = None;
            if let Some(mut f) = world.get_mut::<TextField>(field) {
                f.focused = false;
            }
        }
        _ => {
            command_line::edit(
                &mut editing.text,
                &mut editing.cursor,
                key,
                held,
                clipboard,
                MAX_FIELD,
            );
        }
    }
}

/// A left press focuses the field under the cursor, or unfocuses.
fn press(world: &mut World, mut buttons: Local<MessageCursor<MouseButtonInput>>) {
    let pressed = buttons
        .read(world.resource::<Messages<MouseButtonInput>>())
        .filter(|b| b.button == MouseButton::Left && b.state == ButtonState::Pressed)
        .count();
    if pressed == 0 {
        return;
    }
    let point = world.resource::<Mouse>().position;
    let hit = point.and_then(|point| {
        let mut fields = world.query_filtered::<(
            Entity,
            &Node,
            &ComputedNode,
            &UiGlobalTransform,
            Option<&CalculatedClip>,
        ), With<TextField>>();
        fields
            .iter(world)
            .find(|(entity, node, computed, transform, clip)| {
                let scale = computed.inverse_scale_factor();
                let physical = point / scale;
                node.display != Display::None
                    && scale > 0.0
                    && computed.contains_point(**transform, physical)
                    // Where it's drawn: not clipped away, nor in a hidden
                    // panel.
                    && clip.is_none_or(|c| c.contains_point(physical))
                    && shown(world, *entity)
            })
            .map(|(entity, ..)| entity)
    });
    match hit {
        Some(field) if focused(world) != Some(field) => {
            focus(world, field);
        }
        Some(_) => {}
        None => {
            if let Some(editing) = world.resource_mut::<Focus>().0.take()
                && let Some(mut f) = world.get_mut::<TextField>(editing.field)
            {
                f.focused = false;
            }
        }
    }
}

/// No ancestor of `entity` is `Display::None`.
fn shown(world: &World, mut entity: Entity) -> bool {
    // (Bounded, as a cycle can't hang it.)
    for _ in 0..4096 {
        let Some(parent) = world.get::<ChildOf>(entity) else {
            return true;
        };
        entity = parent.parent();
        if world
            .get::<Node>(entity)
            .is_some_and(|n| n.display == Display::None)
        {
            return false;
        }
    }
    false
}

/// Draws each field's text in the core's node under it, (re)made when
/// missing: its value, or while focused what's typed with the cursor (the
/// character at it inverted, a space at the end). Keeps `focused` true on
/// the focused field alone.
fn draw(world: &mut World) {
    let focus = world
        .resource::<Focus>()
        .0
        .as_ref()
        .map(|e| (e.field, e.text.clone(), e.cursor));
    let fields: Vec<(Entity, String, bool, Option<Entity>)> = world
        .query::<(Entity, &TextField, Option<&Drawn>)>()
        .iter(world)
        .map(|(e, f, d)| (e, shown_value(&f.value), f.focused, d.map(|d| d.0)))
        .collect();
    for (field, value, focused, drawn) in fields {
        let shown = match &focus {
            Some((at, text, cursor)) if *at == field => {
                let (before, after) = text.split_at(command_line::byte(text, *cursor));
                let mut after = after.chars();
                let block = after.next().map_or(" ".to_owned(), String::from);
                (before.to_owned(), block, after.as_str().to_owned())
            }
            _ => (value, String::new(), String::new()),
        };
        let wanted = focus.as_ref().is_some_and(|(at, ..)| *at == field);
        if focused != wanted
            && let Some(mut f) = world.get_mut::<TextField>(field)
        {
            f.focused = wanted;
        }
        let drawn = match drawn.filter(|d| is_drawn(world, field, *d)) {
            Some(drawn) => drawn,
            None => make(world, field),
        };
        let spans: Vec<Entity> = world
            .get::<Children>(drawn)
            .map(|c| c.to_vec())
            .unwrap_or_default();
        if let Some(mut text) = world.get_mut::<Text>(drawn)
            && text.0 != shown.0
        {
            text.0 = shown.0;
        }
        for (span, text) in spans.into_iter().zip([shown.1, shown.2]) {
            if let Some(mut span) = world.get_mut::<TextSpan>(span)
                && span.0 != text
            {
                span.0 = text;
            }
        }
    }
    // A node whose `TextField` was taken off keeps no text of the core's.
    let gone: Vec<(Entity, Entity)> = world
        .query_filtered::<(Entity, &Drawn), Without<TextField>>()
        .iter(world)
        .map(|(e, d)| (e, d.0))
        .collect();
    for (field, drawn) in gone {
        world.entity_mut(field).remove::<Drawn>();
        if is_drawn(world, field, drawn) {
            world.despawn(drawn);
        }
    }
}

/// A value as an unfocused field shows it: within
/// [`command_line::MAX_LINE_WIDTH`] bytes, cut at a character and ending
/// in `…` when longer. Copied no further, so a plugin's long value costs
/// the frame nothing past it.
fn shown_value(value: &str) -> String {
    if value.len() <= command_line::MAX_LINE_WIDTH {
        return value.to_owned();
    }
    let mut end = command_line::MAX_LINE_WIDTH - '…'.len_utf8();
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &value[..end])
}

/// `drawn` is still the core's text node under `field`, with its spans.
fn is_drawn(world: &World, field: Entity, drawn: Entity) -> bool {
    world
        .get::<ChildOf>(drawn)
        .is_some_and(|p| p.parent() == field)
        && world.get::<HiddenFromMods>(drawn).is_some()
        && world.get::<Children>(drawn).is_some_and(|c| c.len() == 2)
}

/// Makes the core's text node under `field`, styled as the command line's
/// text is.
fn make(world: &mut World, field: Entity) -> Entity {
    let drawn = world
        .spawn((
            Node::default(),
            Text::new(""),
            HiddenFromMods,
            ChildOf(field),
        ))
        .id();
    let cursor = world
        .spawn((TextSpan::new(""), HiddenFromMods, ChildOf(drawn)))
        .id();
    let after = world
        .spawn((TextSpan::new(""), HiddenFromMods, ChildOf(drawn)))
        .id();
    theme::style(world, drawn, Styled::AfterCursor);
    theme::style(world, cursor, Styled::Cursor);
    theme::style(world, after, Styled::AfterCursor);
    world.entity_mut(field).insert(Drawn(drawn));
    drawn
}
