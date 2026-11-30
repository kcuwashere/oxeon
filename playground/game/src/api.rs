//! What mods build games from: shapes and numbers to draw, outlines drawn
//! each frame, the keyboard and the mouse, the camera, the background, and
//! sound. All of it is general: the game knows nothing about any one game.
//!
//! Mods see these types through Oxeon bindings, plus [`MOD_SOURCE`]: their
//! builders and methods, and the `Key` and `Button` enums.

use bevy::prelude::*;
use oxeon::prelude::*;

/// A shape drawn at the entity's `Transform` (which turns and scales it).
#[derive(Component, Reflect, Clone, Copy, Debug)]
#[reflect(Component)]
pub struct Draw {
    /// 0: an ellipse, 1: a rectangle, 2: a triangle (pointing along y),
    /// 3: a ring.
    pub kind: u32,
    pub width: f32,
    pub height: f32,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    /// Opacity: 1 is solid, 0 invisible.
    pub a: f32,
}

/// A solid drawn in 3D at the entity's `Transform`, lit by the sun. Seen
/// when [`View3d`] is on.
#[derive(Component, Reflect, Clone, Copy, Debug)]
#[reflect(Component)]
pub struct Draw3d {
    /// 0: a box, 1: a sphere (an ellipsoid if the sizes differ), 2: a
    /// cylinder (along y).
    pub kind: u32,
    pub width: f32,
    pub height: f32,
    pub depth: f32,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    /// Opacity: 1 is solid, 0 invisible.
    pub a: f32,
}

/// The 3D camera: where it is, what it looks at, and how wide it sees.
/// While it's on, 3D shapes ([`Draw3d`]) show, with numbers and 2D shapes
/// drawn over them.
#[derive(Resource, Reflect, Debug, Clone, Copy, PartialEq)]
#[reflect(Resource)]
pub struct View3d {
    pub on: bool,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub target_x: f32,
    pub target_y: f32,
    pub target_z: f32,
    /// The vertical field of view, in degrees.
    pub fov: f32,
}

impl Default for View3d {
    fn default() -> Self {
        View3d {
            on: false,
            x: 0.0,
            y: 6.0,
            z: 12.0,
            target_x: 0.0,
            target_y: 0.0,
            target_z: 0.0,
            fov: 45.0,
        }
    }
}

/// A number drawn at the entity's `Transform`, for scores and timers.
#[derive(Component, Reflect, Clone, Copy, Debug)]
#[reflect(Component)]
pub struct Number {
    pub value: f32,
    /// Digits after the point.
    pub decimals: u32,
    /// The text's height.
    pub size: f32,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

/// The keyboard: which keys are held, and which were pressed or released
/// this frame, one bit per `Key` (see `Keyboard::pressed` and friends).
#[derive(Resource, Reflect, Default, Debug)]
#[reflect(Resource)]
pub struct Keyboard {
    pub held: u64,
    pub pressed: u64,
    pub released: u64,
}

/// The mouse, in world units, and its buttons (one bit per `Button`).
#[derive(Resource, Reflect, Default, Debug)]
#[reflect(Resource)]
pub struct Mouse {
    pub x: f32,
    pub y: f32,
    pub held: u32,
    pub pressed: u32,
    pub released: u32,
    /// How far the wheel turned this frame (lines; positive is up).
    pub wheel: f32,
}

/// The camera: what's at the middle of the screen, how big things look,
/// and how the view is turned.
#[derive(Resource, Reflect, Debug, Clone, Copy, PartialEq)]
#[reflect(Resource)]
pub struct View {
    pub x: f32,
    pub y: f32,
    /// 2 shows things twice as big.
    pub zoom: f32,
    /// Radians, counterclockwise.
    pub angle: f32,
}

impl Default for View {
    fn default() -> Self {
        View {
            x: 0.0,
            y: 0.0,
            zoom: 1.0,
            angle: 0.0,
        }
    }
}

/// The color behind everything.
#[derive(Resource, Reflect, Debug, Clone, Copy, PartialEq)]
#[reflect(Resource)]
pub struct Background {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl Default for Background {
    fn default() -> Self {
        Background {
            r: 0.06,
            g: 0.07,
            b: 0.10,
        }
    }
}

/// A line drawn for one frame: send one each frame it should show.
#[derive(Message, Reflect, Clone, Copy, Debug)]
pub struct Line {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

/// A circle's outline, drawn for one frame.
#[derive(Message, Reflect, Clone, Copy, Debug)]
pub struct Circle {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

/// A rectangle's outline, drawn for one frame.
#[derive(Message, Reflect, Clone, Copy, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// Radians, counterclockwise.
    pub angle: f32,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

/// A sound: a tone, or noise.
#[derive(Message, Reflect, Clone, Copy, Debug)]
pub struct Sound {
    /// Hertz (440 is the A above middle C); ignored for noise.
    pub frequency: f32,
    /// Seconds.
    pub duration: f32,
    /// From 0 to 1.
    pub volume: f32,
    /// 0: sine, 1: square, 2: sawtooth, 3: triangle, 4: noise.
    pub wave: u32,
    /// What the frequency ends at, for slides (0: it stays).
    pub slide_to: f32,
}

/// The game's Oxeon code for mods: builders and methods for the types
/// above, and the `Key`, `Button` and `Wave` enums.
pub const MOD_SOURCE: &str = include_str!("api.ox");

/// The keys mods can ask about, in `Key`'s order (its bit is its index).
pub const KEYS: &[(KeyCode, &str)] = &[
    (KeyCode::KeyA, "A"),
    (KeyCode::KeyB, "B"),
    (KeyCode::KeyC, "C"),
    (KeyCode::KeyD, "D"),
    (KeyCode::KeyE, "E"),
    (KeyCode::KeyF, "F"),
    (KeyCode::KeyG, "G"),
    (KeyCode::KeyH, "H"),
    (KeyCode::KeyI, "I"),
    (KeyCode::KeyJ, "J"),
    (KeyCode::KeyK, "K"),
    (KeyCode::KeyL, "L"),
    (KeyCode::KeyM, "M"),
    (KeyCode::KeyN, "N"),
    (KeyCode::KeyO, "O"),
    (KeyCode::KeyP, "P"),
    (KeyCode::KeyQ, "Q"),
    (KeyCode::KeyR, "R"),
    (KeyCode::KeyS, "S"),
    (KeyCode::KeyT, "T"),
    (KeyCode::KeyU, "U"),
    (KeyCode::KeyV, "V"),
    (KeyCode::KeyW, "W"),
    (KeyCode::KeyX, "X"),
    (KeyCode::KeyY, "Y"),
    (KeyCode::KeyZ, "Z"),
    (KeyCode::Digit0, "Digit0"),
    (KeyCode::Digit1, "Digit1"),
    (KeyCode::Digit2, "Digit2"),
    (KeyCode::Digit3, "Digit3"),
    (KeyCode::Digit4, "Digit4"),
    (KeyCode::Digit5, "Digit5"),
    (KeyCode::Digit6, "Digit6"),
    (KeyCode::Digit7, "Digit7"),
    (KeyCode::Digit8, "Digit8"),
    (KeyCode::Digit9, "Digit9"),
    (KeyCode::ArrowLeft, "Left"),
    (KeyCode::ArrowRight, "Right"),
    (KeyCode::ArrowUp, "Up"),
    (KeyCode::ArrowDown, "Down"),
    (KeyCode::Space, "Space"),
    (KeyCode::Enter, "Enter"),
    (KeyCode::Escape, "Escape"),
    (KeyCode::ShiftLeft, "Shift"),
    (KeyCode::ControlLeft, "Control"),
    (KeyCode::Tab, "Tab"),
    (KeyCode::Backspace, "Backspace"),
];

/// Mod-facing input, shapes, numbers, the camera and outlines.
pub struct GameApi;

impl Plugin for GameApi {
    fn build(&self, app: &mut App) {
        app.expose_to_mods::<Draw>()
            .expose_to_mods::<Draw3d>()
            .expose_to_mods::<View3d>()
            .init_resource::<View3d>()
            .expose_to_mods::<Number>()
            .expose_to_mods::<Keyboard>()
            .expose_to_mods::<Mouse>()
            .expose_to_mods::<View>()
            .expose_to_mods::<Background>()
            .init_resource::<Keyboard>()
            .init_resource::<Mouse>()
            .init_resource::<View>()
            .init_resource::<Background>()
            .add_message::<Line>()
            .add_message::<Circle>()
            .add_message::<Rect>()
            .add_message::<Sound>()
            .expose_message_to_mods::<Line>()
            .expose_message_to_mods::<Circle>()
            .expose_message_to_mods::<Rect>()
            .expose_message_to_mods::<Sound>()
            .add_mod_source(KEYS_SOURCE)
            .add_mod_source(MOD_SOURCE);
    }
}

/// `pub enum Key { A, B, .. }` and its bits, from [`KEYS`].
/// `Key`, as Oxeon code: `keys.ox`, which is [`key_enum`]'s output (a test
/// checks), so editors that read the game's source see it too.
pub const KEYS_SOURCE: &str = include_str!("keys.ox");

pub fn key_enum() -> String {
    let names: Vec<&str> = KEYS.iter().map(|(_, n)| *n).collect();
    let arms: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(i, n)| format!("Key::{n} => {i}"))
        .collect();
    format!(
        "/// A key, for `Keyboard::pressed` and friends.\n\
         #[derive(Clone, Copy)]\n\
         pub enum Key {{ {} }}\n\n\
         impl Key {{\n    \
             /// Its bit in `Keyboard`'s fields.\n    \
             pub fn bit(self) -> u64 {{ 1u64 << match self {{ {} }} }}\n\
         }}\n",
        names.join(", "),
        arms.join(", ")
    )
}

/// The shapes' meshes and materials, by shape and color: reused, emptied
/// when there are many.
#[derive(Default)]
pub(crate) struct DrawAssets {
    meshes: std::collections::HashMap<(u32, u32, u32), Handle<Mesh>>,
    materials: std::collections::HashMap<[u32; 4], Handle<ColorMaterial>>,
}

/// Gives each new or changed `Draw` its mesh and color.
pub(crate) fn draw_shapes(
    mut commands: Commands,
    draws: Query<(Entity, &Draw), Changed<Draw>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    mut cache: Local<DrawAssets>,
) {
    if cache.meshes.len() > 2048 {
        cache.meshes.clear();
    }
    if cache.materials.len() > 2048 {
        cache.materials.clear();
    }
    for (entity, d) in &draws {
        let (w, h) = (d.width.max(0.0), d.height.max(0.0));
        let mesh = cache
            .meshes
            .entry((d.kind, w.to_bits(), h.to_bits()))
            .or_insert_with(|| match d.kind {
                1 => meshes.add(Rectangle::new(w, h)),
                2 => meshes.add(Triangle2d::new(
                    Vec2::new(0.0, h * 0.5),
                    Vec2::new(-w * 0.5, -h * 0.5),
                    Vec2::new(w * 0.5, -h * 0.5),
                )),
                3 => {
                    let outer = w.min(h) * 0.5;
                    meshes.add(Annulus::new(outer * 0.8, outer))
                }
                _ => meshes.add(Ellipse::new(w * 0.5, h * 0.5)),
            })
            .clone();
        let key = [d.r.to_bits(), d.g.to_bits(), d.b.to_bits(), d.a.to_bits()];
        let material = cache
            .materials
            .entry(key)
            .or_insert_with(|| {
                materials.add(ColorMaterial::from(Color::srgba(
                    d.r,
                    d.g,
                    d.b,
                    d.a.clamp(0.0, 1.0),
                )))
            })
            .clone();
        commands
            .entity(entity)
            .insert((Mesh2d(mesh), MeshMaterial2d(material)));
    }
}

/// The solids' meshes and materials, by shape and color: reused, emptied
/// when there are many.
#[derive(Default)]
pub(crate) struct Draw3dAssets {
    meshes: std::collections::HashMap<(u32, [u32; 3]), Handle<Mesh>>,
    materials: std::collections::HashMap<[u32; 4], Handle<StandardMaterial>>,
}

/// Gives each new or changed `Draw3d` its mesh and material.
pub(crate) fn draw_solids(
    mut commands: Commands,
    solids: Query<(Entity, &Draw3d), Changed<Draw3d>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut cache: Local<Draw3dAssets>,
) {
    if cache.meshes.len() > 2048 {
        cache.meshes.clear();
    }
    if cache.materials.len() > 2048 {
        cache.materials.clear();
    }
    for (entity, d) in &solids {
        let size = Vec3::new(d.width, d.height, d.depth).max(Vec3::ZERO);
        let mesh = cache
            .meshes
            .entry((
                d.kind,
                [size.x.to_bits(), size.y.to_bits(), size.z.to_bits()],
            ))
            .or_insert_with(|| match d.kind {
                1 => meshes.add(Mesh::from(Sphere::new(0.5)).scaled_by(size)),
                2 => meshes.add(Cylinder::new(size.x.max(size.z) * 0.5, size.y)),
                _ => meshes.add(Cuboid::new(size.x, size.y, size.z)),
            })
            .clone();
        let a = d.a.clamp(0.0, 1.0);
        let material = cache
            .materials
            .entry([d.r.to_bits(), d.g.to_bits(), d.b.to_bits(), a.to_bits()])
            .or_insert_with(|| {
                materials.add(StandardMaterial {
                    base_color: Color::srgba(d.r, d.g, d.b, a),
                    perceptual_roughness: 0.6,
                    alpha_mode: if a < 1.0 {
                        AlphaMode::Blend
                    } else {
                        AlphaMode::Opaque
                    },
                    ..default()
                })
            })
            .clone();
        commands
            .entity(entity)
            .insert((Mesh3d(mesh), MeshMaterial3d(material)));
    }
}

/// What `apply_view_3d` changes on the 3D camera.
type Camera3dParts = (
    &'static mut Camera,
    &'static mut Transform,
    &'static mut Projection,
);

/// Turns the 3D camera on or off and points it where `View3d` says. While
/// it's on, the 2D camera draws over it without clearing.
pub(crate) fn apply_view_3d(
    view: Res<View3d>,
    mut cameras3d: Query<Camera3dParts, (With<Camera3d>, Without<Camera2d>)>,
    mut cameras2d: Query<&mut Camera, (With<Camera2d>, Without<Camera3d>)>,
) {
    if !view.is_changed() {
        return;
    }
    for (mut camera, mut t, mut projection) in &mut cameras3d {
        camera.is_active = view.on;
        let eye = Vec3::new(view.x, view.y, view.z);
        let target = Vec3::new(view.target_x, view.target_y, view.target_z);
        if eye.distance(target) > 1e-4 {
            *t = Transform::from_translation(eye).looking_at(target, Vec3::Y);
        }
        if let Projection::Perspective(p) = &mut *projection {
            p.fov = view.fov.clamp(5.0, 150.0).to_radians();
        }
    }
    for mut camera in &mut cameras2d {
        camera.clear_color = if view.on {
            ClearColorConfig::None
        } else {
            ClearColorConfig::Default
        };
    }
}

/// Shows each new or changed `Number` as text.
pub(crate) fn draw_numbers(
    mut commands: Commands,
    numbers: Query<(Entity, &Number), Changed<Number>>,
) {
    for (entity, n) in &numbers {
        let decimals = n.decimals.min(6) as usize;
        commands.entity(entity).insert((
            Text2d::new(format!("{:.*}", decimals, n.value)),
            TextFont {
                font_size: bevy::text::FontSize::Px(n.size.clamp(4.0, 400.0)),
                ..default()
            },
            TextColor(Color::srgba(n.r, n.g, n.b, n.a.clamp(0.0, 1.0))),
        ));
    }
}

/// Draws this frame's outlines.
pub(crate) fn draw_outlines(
    mut gizmos: Gizmos,
    mut lines: MessageReader<Line>,
    mut circles: MessageReader<Circle>,
    mut rects: MessageReader<Rect>,
) {
    let color = |r: f32, g: f32, b: f32, a: f32| Color::srgba(r, g, b, a.clamp(0.0, 1.0));
    for l in lines.read() {
        gizmos.line_2d(
            Vec2::new(l.x1, l.y1),
            Vec2::new(l.x2, l.y2),
            color(l.r, l.g, l.b, l.a),
        );
    }
    for c in circles.read() {
        gizmos.circle_2d(
            Vec2::new(c.x, c.y),
            c.radius.max(0.0),
            color(c.r, c.g, c.b, c.a),
        );
    }
    for r in rects.read() {
        gizmos.rect_2d(
            Isometry2d::new(Vec2::new(r.x, r.y), Rot2::radians(r.angle)),
            Vec2::new(r.width, r.height),
            color(r.r, r.g, r.b, r.a),
        );
    }
}

/// Points the camera where `View` says, and paints the background.
pub(crate) fn apply_view(
    view: Res<View>,
    background: Res<Background>,
    mut clear: ResMut<ClearColor>,
    mut cameras: Query<(&mut Transform, &mut Projection), With<Camera2d>>,
) {
    if background.is_changed() {
        clear.0 = Color::srgb(background.r, background.g, background.b);
    }
    if !view.is_changed() {
        return;
    }
    for (mut t, mut projection) in &mut cameras {
        t.translation.x = view.x;
        t.translation.y = view.y;
        t.rotation = Quat::from_rotation_z(view.angle);
        if let Projection::Orthographic(o) = &mut *projection {
            o.scale = 1.0 / view.zoom.clamp(0.01, 100.0);
        }
    }
}

/// Reads the keyboard and the mouse into `Keyboard` and `Mouse`.
// A Bevy system: its parameters are what it reads.
#[allow(clippy::too_many_arguments)]
pub(crate) fn read_devices(
    paused: Res<crate::Paused>,
    keys: Res<ButtonInput<KeyCode>>,
    buttons: Res<ButtonInput<MouseButton>>,
    mut wheel: MessageReader<bevy::input::mouse::MouseWheel>,
    windows: Query<&Window>,
    cameras: Query<(&Camera, &GlobalTransform)>,
    mut keyboard: ResMut<Keyboard>,
    mut mouse: ResMut<Mouse>,
) {
    let scrolled: f32 = wheel.read().map(|w| w.y).sum();
    if paused.0 {
        *keyboard = Keyboard::default();
        mouse.held = 0;
        mouse.pressed = 0;
        mouse.released = 0;
        mouse.wheel = 0.0;
        return;
    }
    let bits = |f: &dyn Fn(KeyCode) -> bool| {
        KEYS.iter()
            .enumerate()
            .filter(|(_, (code, _))| f(*code))
            .fold(0u64, |acc, (i, _)| acc | 1 << i)
    };
    keyboard.held = bits(&|c| keys.pressed(c));
    keyboard.pressed = bits(&|c| keys.just_pressed(c));
    keyboard.released = bits(&|c| keys.just_released(c));
    let order = [MouseButton::Left, MouseButton::Right, MouseButton::Middle];
    let mbits = |f: &dyn Fn(MouseButton) -> bool| {
        order
            .iter()
            .enumerate()
            .filter(|(_, b)| f(**b))
            .fold(0u32, |acc, (i, _)| acc | 1 << i)
    };
    mouse.held = mbits(&|b| buttons.pressed(b));
    mouse.pressed = mbits(&|b| buttons.just_pressed(b));
    mouse.released = mbits(&|b| buttons.just_released(b));
    mouse.wheel = scrolled;
    if let (Ok(window), Ok((camera, transform))) = (windows.single(), cameras.single())
        && let Some(cursor) = window.cursor_position()
        && let Ok(at) = camera.viewport_to_world_2d(transform, cursor)
    {
        mouse.x = at.x;
        mouse.y = at.y;
    }
}
