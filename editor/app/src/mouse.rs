//! The mouse on the frame: the wheel scrolls the centre, or the panel,
//! under the cursor, and dragging a splitter (the thin bar between a dock
//! and the centre) with the left button resizes the dock. Both read Bevy's
//! input messages (`CursorMoved`, `MouseWheel`, `MouseButtonInput`) and the
//! nodes' last layout (`ComputedNode`, `UiGlobalTransform`), so a headless
//! test writes the messages and sets the layout itself. Plugins still get
//! no input: these messages aren't exposed to mods. A drag ends when the
//! left button is let go, the cursor leaves the window, the window loses
//! focus, or the dragged dock is hidden.

use bevy::input::mouse::{MouseButton, MouseButtonInput, MouseScrollUnit, MouseWheel};
use bevy::input::{ButtonInput, ButtonState};
use bevy::math::Vec2;
use bevy::window::{CursorLeft, CursorMoved, WindowFocused};
use bevy_app::{App, Update};
use bevy_ecs::prelude::*;
use bevy_ui::{ComputedNode, Display, Node, ScrollPosition, UiGlobalTransform, Val};
use oxeon_editor::Dock;

use crate::Frame;

/// How far one line of the wheel scrolls, in logical pixels.
pub const LINE_HEIGHT: f32 = 20.0;

/// The narrowest (or, the bottom one, lowest) a dock is resized to.
pub const MIN_DOCK: f32 = 120.0;

/// The narrowest (or lowest) resizing a dock leaves the centre.
pub const MIN_CENTRE: f32 = 200.0;

/// A splitter's thickness, in logical pixels.
pub const SPLITTER: f32 = 4.0;

/// A node the wheel scrolls (vertically): the centre and each panel.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct Scrolls;

/// A scrolled node that keeps its end in view while it's scrolled to the
/// end (the centre: new lines come in at the bottom). It's at its end
/// while its `ScrollPosition`'s `y` is infinite, which the layout clamps.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct KeepsEnd;

/// The docks' sizes the user dragged them to, in logical pixels (widths,
/// the bottom one's height); `None` while a dock keeps its first size (the
/// side ones a fifth of the width, the bottom one at most two fifths of
/// the height). Saved in the configuration folder's `docks.toml` when a
/// drag ends, and read back at the next start (`docks.rs`).
/// These are the sizes wanted: a dock is shown at its wanted size fitted to
/// the window ([`fitted`]), so a window made smaller and then larger again
/// gives it back.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct DockSizes {
    pub left: Option<f32>,
    pub right: Option<f32>,
    pub bottom: Option<f32>,
}

impl DockSizes {
    pub fn get(&self, dock: Dock) -> Option<f32> {
        match dock {
            Dock::Left => self.left,
            Dock::Right => self.right,
            Dock::Bottom => self.bottom,
        }
    }

    pub(crate) fn set(&mut self, dock: Dock, size: f32) {
        match dock {
            Dock::Left => self.left = Some(size),
            Dock::Right => self.right = Some(size),
            Dock::Bottom => self.bottom = Some(size),
        }
    }
}

/// Where the cursor is (logical pixels in the window), the splitter it's
/// over, and the drag going on.
#[derive(Resource, Debug, Default)]
pub struct Mouse {
    pub position: Option<Vec2>,
    /// The dock whose splitter the cursor is over, or is dragging.
    pub splitter: Option<Dock>,
    drag: Option<Drag>,
}

impl Mouse {
    /// Whether a splitter is being dragged.
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }
}

#[derive(Debug, Clone, Copy)]
struct Drag {
    dock: Dock,
    from: Vec2,
    /// The dock's size when the drag started.
    start: f32,
    /// The dock's and the centre's sizes together, on the drag's axis.
    shared: f32,
}

/// The wheel's `y` in logical pixels: lines times [`LINE_HEIGHT`], pixels
/// as they are. Positive scrolls up (back), as Bevy gives it.
pub fn wheel_pixels(unit: MouseScrollUnit, y: f32) -> f32 {
    match unit {
        MouseScrollUnit::Line => y * LINE_HEIGHT,
        MouseScrollUnit::Pixel => y,
    }
}

/// The scroll position after the wheel moved `wheel` pixels (positive up),
/// from `current`, in a node whose content is `room` taller than it:
/// between the top (0) and the end (`room`).
pub fn scrolled(current: f32, wheel: f32, room: f32) -> f32 {
    let room = room.max(0.0);
    (current.clamp(0.0, room) - wheel).clamp(0.0, room)
}

/// A dock's size after its splitter moved `moved` pixels towards the
/// centre, from `start`, with `shared` the dock's and the centre's sizes
/// together: at least [`MIN_DOCK`], and leaving the centre [`MIN_CENTRE`]
/// where there's room for both.
pub fn resized(start: f32, moved: f32, shared: f32) -> f32 {
    let most = (shared - MIN_CENTRE).max(MIN_DOCK);
    (start + moved).clamp(MIN_DOCK, most)
}

/// The sizes docks wanted at `wanted` get in `room` (the length they and
/// the centre share): each at least [`MIN_DOCK`], together leaving the
/// centre [`MIN_CENTRE`]; past their minimums they give up room in
/// proportion to what they have past them. Where `room` can't give each
/// its minimum and the centre its own, the docks share what's left
/// equally (none below 0).
pub fn fitted(wanted: &[f32], room: f32) -> Vec<f32> {
    let free = (room - MIN_CENTRE).max(0.0);
    let floor = wanted.len() as f32 * MIN_DOCK;
    let sizes: Vec<f32> = wanted.iter().map(|w| w.max(MIN_DOCK)).collect();
    let total: f32 = sizes.iter().sum();
    if total <= free {
        sizes
    } else if free <= floor {
        sizes.iter().map(|_| free / wanted.len() as f32).collect()
    } else {
        let scale = (free - floor) / (total - floor);
        sizes
            .iter()
            .map(|s| MIN_DOCK + (s - MIN_DOCK) * scale)
            .collect()
    }
}

pub(crate) fn build(app: &mut App) {
    // (Bevy's input and window add them too, in a window.)
    app.add_message::<CursorMoved>()
        .add_message::<CursorLeft>()
        .add_message::<WindowFocused>()
        .add_message::<MouseWheel>()
        .add_message::<MouseButtonInput>()
        .init_resource::<Mouse>()
        .init_resource::<DockSizes>()
        .add_systems(
            Update,
            (pointer, wheel, size_docks, crate::docks::save).chain(),
        );
}

/// A node's rectangle in logical pixels contains `point`, and it's shown.
fn under(
    point: Vec2,
    entity: Entity,
    nodes: &Query<(&Node, &ComputedNode, &UiGlobalTransform)>,
) -> bool {
    nodes.get(entity).is_ok_and(|(node, computed, transform)| {
        let scale = computed.inverse_scale_factor();
        node.display != Display::None
            && scale > 0.0
            && computed.contains_point(*transform, point / scale)
    })
}

/// A node's laid out size in logical pixels.
fn size(entity: Entity, nodes: &Query<(&Node, &ComputedNode, &UiGlobalTransform)>) -> Vec2 {
    nodes
        .get(entity)
        .map(|(_, c, _)| c.size() * c.inverse_scale_factor())
        .unwrap_or_default()
}

/// The cursor's moves and the left button: starts, moves and ends a drag
/// of a splitter.
#[allow(clippy::too_many_arguments)]
pub(crate) fn pointer(
    mut moved: MessageReader<CursorMoved>,
    mut left: MessageReader<CursorLeft>,
    mut focused: MessageReader<WindowFocused>,
    mut buttons: MessageReader<MouseButtonInput>,
    held: Option<Res<ButtonInput<MouseButton>>>,
    mut mouse: ResMut<Mouse>,
    mut sizes: ResMut<DockSizes>,
    frame: Res<Frame>,
    nodes: Query<(&Node, &ComputedNode, &UiGlobalTransform)>,
) {
    for cursor in moved.read() {
        mouse.position = Some(cursor.position);
        if let Some(drag) = mouse.drag {
            let delta = cursor.position - drag.from;
            let towards_centre = match drag.dock {
                Dock::Left => delta.x,
                Dock::Right => -delta.x,
                Dock::Bottom => -delta.y,
            };
            let size = resized(drag.start, towards_centre, drag.shared);
            if sizes.get(drag.dock) != Some(size) {
                sizes.set(drag.dock, size);
            }
        }
    }
    // Out of the window: no position for the wheel or a splitter, and no
    // release to come (read after the moves: a cursor that left and came
    // back has a position again at its next move).
    if left.read().count() > 0 {
        mouse.position = None;
        mouse.drag = None;
    }
    if focused.read().any(|f| !f.focused) {
        mouse.drag = None;
    }
    let hovered = mouse.position.and_then(|point| {
        [Dock::Left, Dock::Right, Dock::Bottom]
            .into_iter()
            .find(|&dock| under(point, frame.splitter(dock), &nodes))
    });
    for button in buttons.read() {
        if button.button != MouseButton::Left {
            continue;
        }
        match button.state {
            ButtonState::Pressed => {
                if let (Some(dock), Some(from)) = (hovered, mouse.position) {
                    let axis = |v: Vec2| if dock == Dock::Bottom { v.y } else { v.x };
                    let start = axis(size(frame.dock(dock), &nodes));
                    let shared = start + axis(size(frame.centre_view, &nodes));
                    mouse.drag = Some(Drag {
                        dock,
                        from,
                        start,
                        shared,
                    });
                }
            }
            ButtonState::Released => mouse.drag = None,
        }
    }
    // A release the window never saw (Bevy's own button state, in a
    // window), or the dock hidden under the drag.
    if let Some(drag) = mouse.drag {
        let released = held.is_some_and(|held| !held.pressed(MouseButton::Left));
        let hidden = nodes
            .get(frame.dock(drag.dock))
            .is_ok_and(|(node, _, _)| node.display == Display::None);
        if released || hidden {
            mouse.drag = None;
        }
    }
    let splitter = mouse.drag.map(|d| d.dock).or(hovered);
    if mouse.splitter != splitter {
        mouse.splitter = splitter;
    }
}

/// The wheel scrolls the node under the cursor (not while dragging).
fn wheel(
    mut wheels: MessageReader<MouseWheel>,
    mouse: Res<Mouse>,
    nodes: Query<(&Node, &ComputedNode, &UiGlobalTransform)>,
    mut scrolled_nodes: Query<(Entity, &mut ScrollPosition, Has<KeepsEnd>), With<Scrolls>>,
) {
    let pixels: f32 = wheels.read().map(|w| wheel_pixels(w.unit, w.y)).sum();
    let Some(point) = mouse.position else {
        return;
    };
    if pixels == 0.0 || mouse.dragging() {
        return;
    }
    for (entity, mut position, keeps_end) in &mut scrolled_nodes {
        if !under(point, entity, &nodes) {
            continue;
        }
        let Ok((_, computed, _)) = nodes.get(entity) else {
            continue;
        };
        let room =
            (computed.content_size().y - computed.size().y) * computed.inverse_scale_factor();
        let y = scrolled(position.y, pixels, room);
        position.y = if keeps_end && y >= room.max(0.0) {
            f32::INFINITY
        } else {
            y
        };
        return;
    }
}

/// Gives the docks the sizes they were dragged to, fitted to the frame's
/// last layout each frame ([`fitted`]): the side docks across the middle
/// row, the bottom one down the middle row and itself. `DockSizes` keeps
/// what was wanted.
fn size_docks(
    sizes: Res<DockSizes>,
    frame: Res<Frame>,
    laid_out: Query<&ComputedNode>,
    mut nodes: Query<&mut Node>,
) {
    let length = |entity: Entity, down: bool| {
        laid_out.get(entity).map_or(0.0, |c| {
            let size = c.size() * c.inverse_scale_factor();
            if down { size.y } else { size.x }
        })
    };
    let shown = |nodes: &Query<&mut Node>, entity: Entity| {
        nodes
            .get(entity)
            .is_ok_and(|node| node.display != Display::None)
    };
    // The side docks: the row less its shown splitters and the docks at
    // their first sizes.
    let mut room = length(frame.middle, false);
    let laid = room > 0.0;
    let mut wanted = Vec::new();
    for dock in [Dock::Left, Dock::Right] {
        if !shown(&nodes, frame.dock(dock)) {
            continue;
        }
        room -= SPLITTER;
        match sizes.get(dock) {
            Some(size) => wanted.push((dock, size)),
            None => room -= length(frame.dock(dock), false),
        }
    }
    let mut given: Vec<(Dock, f32)> = if laid {
        let fit = fitted(&wanted.iter().map(|w| w.1).collect::<Vec<_>>(), room);
        wanted.iter().map(|w| w.0).zip(fit).collect()
    } else {
        wanted
    };
    if let Some(size) = sizes.bottom {
        let room = length(frame.middle, true) + length(frame.bottom, true);
        let fit = if room > 0.0 && shown(&nodes, frame.bottom) {
            fitted(&[size], room)[0]
        } else {
            size
        };
        given.push((Dock::Bottom, fit));
    }
    // Hidden side docks keep what they wanted, fitted once shown.
    for dock in [Dock::Left, Dock::Right] {
        if let Some(size) = sizes.get(dock)
            && !given.iter().any(|g| g.0 == dock)
        {
            given.push((dock, size));
        }
    }
    for (dock, size) in given {
        let Ok(mut node) = nodes.get_mut(frame.dock(dock)) else {
            continue;
        };
        if dock == Dock::Bottom {
            if node.height != Val::Px(size) || node.max_height != Val::Auto {
                node.height = Val::Px(size);
                node.max_height = Val::Auto;
            }
        } else if node.width != Val::Px(size) || node.min_width != Val::Px(0.0) {
            // The first layout's minimum gives way to the fitted size.
            node.width = Val::Px(size);
            node.min_width = Val::Px(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wheel_counts_lines_and_pixels() {
        assert_eq!(wheel_pixels(MouseScrollUnit::Line, 3.0), 60.0);
        assert_eq!(wheel_pixels(MouseScrollUnit::Pixel, -7.5), -7.5);
    }

    #[test]
    fn scrolling_stays_between_the_top_and_the_end() {
        // Down (negative) from the top.
        assert_eq!(scrolled(0.0, -60.0, 500.0), 60.0);
        assert_eq!(scrolled(480.0, -60.0, 500.0), 500.0);
        assert_eq!(scrolled(30.0, 60.0, 500.0), 0.0);
        // At the end (infinite): up from the end.
        assert_eq!(scrolled(f32::INFINITY, 60.0, 500.0), 440.0);
        // Content shorter than the node: nothing to scroll.
        assert_eq!(scrolled(0.0, -60.0, -100.0), 0.0);
        assert_eq!(scrolled(f32::INFINITY, 60.0, -100.0), 0.0);
    }

    #[test]
    fn a_dock_keeps_its_minimum_and_leaves_the_centre_its() {
        assert_eq!(resized(300.0, 50.0, 1000.0), 350.0);
        assert_eq!(resized(300.0, -250.0, 1000.0), MIN_DOCK);
        assert_eq!(resized(300.0, 900.0, 1000.0), 1000.0 - MIN_CENTRE);
        // No room for both: the dock keeps its minimum.
        assert_eq!(resized(150.0, 100.0, 250.0), MIN_DOCK);
    }

    #[test]
    fn docks_fit_the_window_they_are_in() {
        // Room for what they want.
        assert_eq!(fitted(&[300.0, 200.0], 1000.0), vec![300.0, 200.0]);
        assert_eq!(fitted(&[50.0], 1000.0), vec![MIN_DOCK]);
        // A smaller window: each keeps half of what it had past its minimum.
        assert_eq!(fitted(&[600.0, 360.0], 800.0), vec![360.0, 240.0]);
        assert_eq!(fitted(&[600.0], 500.0), vec![300.0]);
        // Too small for both minimums and the centre: equal shares.
        assert_eq!(fitted(&[600.0, 300.0], 400.0), vec![100.0, 100.0]);
        assert_eq!(fitted(&[600.0, 300.0], 100.0), vec![0.0, 0.0]);
        assert_eq!(fitted(&[], 100.0), Vec::<f32>::new());
    }
}
