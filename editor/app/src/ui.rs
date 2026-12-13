//! The editor's UI as Bevy UI in its world (docs/editor/API.md, "UI"): the
//! core's frame (a root, the docks, the centre and the command line) and a
//! node per panel, which the plugin fills. The frame, the panels' outer
//! nodes and their title rows are [`HiddenFromMods`]; a panel's own node is
//! [`OwnedByMod`] by its plugin, so no other plugin can reach into it.

use std::collections::HashMap;

use bevy::math::Vec2;
use bevy_app::{App, Last};
use bevy_ecs::prelude::*;
use bevy_text::TextSpan;
use bevy_ui::widget::Text;
use bevy_ui::{Display, FlexDirection, Node, Overflow, OverflowAxis, ScrollPosition, UiRect, Val};
use oxeon::{HiddenFromMods, ModReport, OwnedByMod};
use oxeon_editor::{Dock, UiChange};

use crate::Core;
use crate::mouse::{KeepsEnd, SPLITTER, Scrolls};
use crate::theme::{self, Styled};

/// The core's nodes, and each panel's.
#[derive(Resource, Debug)]
pub struct Frame {
    /// The window's whole: the docks, the centre and the command line
    /// under it.
    pub root: Entity,
    /// The row of the side docks, their splitters and the centre.
    pub middle: Entity,
    pub left: Entity,
    pub right: Entity,
    pub bottom: Entity,
    /// Between the side docks: the command line's lines and answers, a
    /// node each ([`crate::CommandLine`]), the newest at the bottom.
    pub centre: Entity,
    /// The node `centre` scrolls in, the wheel over it: at its end (the
    /// newest line) until the wheel moves it back.
    pub centre_view: Entity,
    /// The splitters between each dock and the centre, dragged to resize
    /// the dock ([`crate::DockSizes`]); shown while their dock is.
    pub left_splitter: Entity,
    pub right_splitter: Entity,
    pub bottom_splitter: Entity,
    /// What's typed, after its `:` (empty while nothing is).
    pub command_line: Entity,
    /// The command line's cursor: a span of its text, the character at
    /// the cursor (a space at the line's end) while a line is typed, empty
    /// otherwise.
    pub cursor: Entity,
    /// The command line's text after the cursor: the span after
    /// `cursor`.
    pub after_cursor: Entity,
    /// Each panel's outer node (with its title row), by the panel's own.
    pub panels: HashMap<Entity, Entity>,
}

impl Frame {
    pub fn dock(&self, dock: Dock) -> Entity {
        match dock {
            Dock::Left => self.left,
            Dock::Right => self.right,
            Dock::Bottom => self.bottom,
        }
    }

    pub fn splitter(&self, dock: Dock) -> Entity {
        match dock {
            Dock::Left => self.left_splitter,
            Dock::Right => self.right_splitter,
            Dock::Bottom => self.bottom_splitter,
        }
    }
}

/// Scrolls vertically, clipped across.
fn scroll_y() -> Overflow {
    Overflow {
        x: OverflowAxis::Clip,
        y: OverflowAxis::Scroll,
    }
}

/// Makes the frame, gives the core the world's entities for panels, and
/// keeps the panels' nodes as the core's panels are.
pub(crate) fn build(app: &mut App) {
    let world = app.world_mut();
    let core = |world: &mut World, node: Node| world.spawn((node, HiddenFromMods)).id();
    let column = |grow: f32| Node {
        flex_direction: FlexDirection::Column,
        flex_grow: grow,
        ..Node::default()
    };
    let hidden = |mut node: Node| {
        // No panel yet: a dock without one takes no space.
        node.display = Display::None;
        node
    };
    let root = core(
        world,
        Node {
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            // The window's size though the centre's lines are taller:
            // they scroll.
            min_height: Val::Px(0.0),
            ..column(0.0)
        },
    );
    let middle = core(
        world,
        Node {
            flex_direction: FlexDirection::Row,
            flex_grow: 1.0,
            min_height: Val::Px(0.0),
            ..Node::default()
        },
    );
    // The side docks a fifth of the width each, the bottom one at most two
    // fifths of the height, until a splitter is dragged.
    let side = || Node {
        width: Val::Percent(20.0),
        // Dragging takes it to `MIN_DOCK`.
        min_width: Val::Px(200.0),
        overflow: Overflow::clip(),
        ..column(0.0)
    };
    let left = core(world, hidden(side()));
    // The newest line at the bottom (the lines' node pushed down by its
    // top margin while they're fewer than fill the view); older ones
    // scroll off the top.
    let centre_view = core(
        world,
        Node {
            overflow: scroll_y(),
            min_height: Val::Px(0.0),
            ..column(1.0)
        },
    );
    world.entity_mut(centre_view).insert((
        Scrolls,
        KeepsEnd,
        ScrollPosition(Vec2::new(0.0, f32::INFINITY)),
    ));
    let centre = core(
        world,
        Node {
            flex_shrink: 0.0,
            margin: UiRect::top(Val::Auto),
            ..column(0.0)
        },
    );
    let splitter = |world: &mut World, across: bool| {
        let node = if across {
            Node {
                height: Val::Px(SPLITTER),
                flex_shrink: 0.0,
                ..Node::default()
            }
        } else {
            Node {
                width: Val::Px(SPLITTER),
                flex_shrink: 0.0,
                ..Node::default()
            }
        };
        let entity = core(world, hidden(node));
        theme::style(world, entity, Styled::Splitter);
        entity
    };
    let left_splitter = splitter(world, false);
    let right_splitter = splitter(world, false);
    let bottom_splitter = splitter(world, true);
    let right = core(world, hidden(side()));
    let bottom = core(
        world,
        hidden(Node {
            max_height: Val::Percent(40.0),
            overflow: Overflow::clip(),
            ..column(0.0)
        }),
    );
    let command_line = world
        .spawn((Node::default(), Text::new(""), HiddenFromMods))
        .id();
    let cursor = world
        .spawn((TextSpan::new(""), HiddenFromMods, ChildOf(command_line)))
        .id();
    let after_cursor = world
        .spawn((TextSpan::new(""), HiddenFromMods, ChildOf(command_line)))
        .id();
    for (child, parent) in [
        (middle, root),
        (left, middle),
        (left_splitter, middle),
        (centre_view, middle),
        (centre, centre_view),
        (right_splitter, middle),
        (right, middle),
        (bottom_splitter, root),
        (bottom, root),
        (command_line, root),
    ] {
        world.entity_mut(child).insert(ChildOf(parent));
    }
    theme::style(world, root, Styled::Surface);
    theme::style(world, command_line, Styled::Raised);
    theme::style(world, cursor, Styled::Cursor);
    theme::style(world, after_cursor, Styled::AfterCursor);
    let allocator = world.entity_allocator().build_remote_allocator();
    app.insert_resource(Frame {
        root,
        middle,
        left,
        right,
        bottom,
        centre,
        centre_view,
        left_splitter,
        right_splitter,
        bottom_splitter,
        command_line,
        cursor,
        after_cursor,
        panels: HashMap::new(),
    });
    app.world_mut()
        .resource_mut::<Core>()
        .editor
        .set_ui_entities(std::sync::Arc::new(move || allocator.alloc().to_bits()));
    app.add_systems(Last, (close_failed, apply).chain());
}

/// A plugin that fails loses its panels (it may make them again).
fn close_failed(mut reports: MessageReader<ModReport>, mut core: ResMut<Core>) {
    for report in reports.read() {
        match report {
            ModReport::Failed(failure) => core.editor.close_panels_of(&failure.name),
            ModReport::CompileFailed {
                name,
                kept_previous: false,
                ..
            } => core.editor.close_panels_of(name),
            _ => {}
        }
    }
}

/// Makes in the world what changed in the core's panels.
pub(crate) fn apply(world: &mut World) {
    let changes = world.resource_mut::<Core>().editor.take_ui_changes();
    for change in changes {
        match change {
            UiChange::Opened { panel, owner } => {
                let Some(entity) = Entity::try_from_bits(panel.entity) else {
                    continue;
                };
                let dock = world.resource::<Frame>().dock(panel.dock);
                // Clipped: nothing of the plugin's (an absolute node, a
                // negative margin) is drawn or clicked outside the panel.
                // It scrolls (the wheel over it) when its content is
                // taller.
                let outer = world
                    .spawn((
                        Node {
                            flex_direction: FlexDirection::Column,
                            flex_grow: 1.0,
                            min_height: Val::Px(0.0),
                            overflow: scroll_y(),
                            ..Node::default()
                        },
                        Scrolls,
                        ScrollPosition::default(),
                        HiddenFromMods,
                        ChildOf(dock),
                    ))
                    .id();
                let title = world
                    .spawn((
                        Node::default(),
                        Text::new(panel.title),
                        HiddenFromMods,
                        ChildOf(outer),
                    ))
                    .id();
                theme::style(world, outer, Styled::Surface);
                theme::style(world, title, Styled::Raised);
                let own = (
                    Node {
                        flex_direction: FlexDirection::Column,
                        flex_grow: 1.0,
                        ..Node::default()
                    },
                    ChildOf(outer),
                );
                // (The entity was allocated for this world by the core's
                // call: it's free until now.)
                let spawned = match owner {
                    // Owned first (marked at the spawn's flush), so other
                    // plugins' observers of the node never see it unmarked.
                    Some(owner) => world
                        .spawn_at(entity, OwnedByMod(owner))
                        .map(|mut e| {
                            e.insert(own);
                        })
                        .is_ok(),
                    // The user's: drawn by the editor's own code.
                    None => world.spawn_at(entity, (own, HiddenFromMods)).is_ok(),
                };
                if spawned {
                    world.resource_mut::<Frame>().panels.insert(entity, outer);
                } else {
                    world.despawn(outer);
                }
            }
            UiChange::Closed { entity } => {
                let Some(entity) = Entity::try_from_bits(entity) else {
                    continue;
                };
                if let Some(outer) = world.resource_mut::<Frame>().panels.remove(&entity) {
                    world.despawn(outer);
                }
            }
            UiChange::Shown { entity, shown } => {
                let Some(entity) = Entity::try_from_bits(entity) else {
                    continue;
                };
                let outer = world.resource::<Frame>().panels.get(&entity).copied();
                if let Some(mut node) = outer.and_then(|o| world.get_mut::<Node>(o)) {
                    node.display = if shown { Display::Flex } else { Display::None };
                }
            }
        }
    }
    // A dock with no panel shown takes no space, nor its splitter.
    let frame = world.resource::<Frame>();
    let docks = [
        (frame.left, frame.left_splitter),
        (frame.right, frame.right_splitter),
        (frame.bottom, frame.bottom_splitter),
    ];
    let outers: Vec<Entity> = frame.panels.values().copied().collect();
    for (dock, splitter) in docks {
        let shown = outers.iter().any(|&o| {
            world.get::<ChildOf>(o).is_some_and(|c| c.parent() == dock)
                && world
                    .get::<Node>(o)
                    .is_some_and(|n| n.display != Display::None)
        });
        let display = if shown { Display::Flex } else { Display::None };
        for entity in [dock, splitter] {
            if let Some(mut node) = world.get_mut::<Node>(entity)
                && node.display != display
            {
                node.display = display;
            }
        }
    }
}
