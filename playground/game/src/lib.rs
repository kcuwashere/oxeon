//! The game behind oxeon.dev/play/: a 2D sandbox that mods fill in.
//!
//! The game draws nothing of its own and has no rules: mods make the game.
//! They spawn entities with a [`Transform`] and an [`api::Draw`] shape or an
//! [`api::Number`], draw outlines for a frame ([`api::Line`] and friends),
//! read [`api::Keyboard`] and [`api::Mouse`], move the camera with
//! [`api::View`], color the [`api::Background`], and play [`api::Sound`]s.
//! The first API ([`Shape`], [`Keys`], [`Hud`]) still works. On the web,
//! the page sends mods' source text with [`web::load_mod`] and hears back
//! what happened to them (see `web.rs`).

use bevy::prelude::*;
use oxeon::prelude::*;

pub mod api;
pub mod skins;
#[cfg(target_arch = "wasm32")]
pub mod web;

/// What mods draw: a shape at the entity's `Transform`.
#[derive(Component, Reflect, Clone, Copy, Debug)]
#[reflect(Component)]
pub struct Shape {
    /// 0: a circle, 1: a square, 2: a triangle (pointing along y).
    pub kind: u32,
    /// The diameter, or the side.
    pub size: f32,
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

/// The keyboard and the mouse, this frame. Arrow keys and WASD both count.
#[derive(Resource, Reflect, Default, Debug)]
#[reflect(Resource)]
pub struct Keys {
    pub left: bool,
    pub right: bool,
    pub up: bool,
    pub down: bool,
    pub space: bool,
    /// Where the mouse is, in the same units as `Transform`s.
    pub mouse_x: f32,
    pub mouse_y: f32,
    pub mouse_down: bool,
}

/// The visible area, in world units, centered on the camera ([`api::View`]).
#[derive(Resource, Reflect, Debug)]
#[reflect(Resource)]
pub struct Arena {
    pub width: f32,
    pub height: f32,
}

impl Default for Arena {
    fn default() -> Self {
        Arena {
            width: 800.0,
            height: 600.0,
        }
    }
}

/// A score and lives, shown at the top left when either isn't 0.
#[derive(Resource, Reflect, Default, Debug)]
#[reflect(Resource)]
pub struct Hud {
    pub score: i32,
    pub lives: i32,
}

/// A new random number each frame. Mods can use `rand::random()` and
/// `rand::random_range(..)` instead.
#[derive(Resource, Reflect, Default, Debug)]
#[reflect(Resource)]
pub struct Random {
    pub seed: u32,
}

/// The land the `hills.ox` template reads. Mods can't see inside it: they
/// call the methods the game lends them (`expose_method_to_mods`), which run
/// on a copy of it.
#[derive(Resource, Reflect, Clone, Debug)]
pub struct Hills {
    /// How far apart the hills are, in world units.
    pub spread: f32,
}

impl Default for Hills {
    fn default() -> Self {
        Hills { spread: 90.0 }
    }
}

impl Hills {
    /// The height at (x, y), between 0 and 1.
    pub fn height(&self, x: f32, y: f32) -> f32 {
        let (u, v) = (x / self.spread, y / self.spread);
        let h = (u * 1.3).sin() + (v * 1.1 + 1.0).cos() + ((u + v) * 0.7).sin() * 0.8;
        (h / 5.2 + 0.5).clamp(0.0, 1.0)
    }
}

/// The game, ready to run. `canvas` is the CSS selector of the canvas to
/// draw in, on the web.
pub fn app(canvas: Option<String>) -> App {
    let mut app = App::new();
    skins::add_assets(&mut app);
    app.add_plugins(DefaultPlugins.set(WindowPlugin {
        primary_window: Some(Window {
            title: "Oxeon playground".into(),
            canvas,
            fit_canvas_to_parent: true,
            prevent_default_event_handling: true,
            ..default()
        }),
        ..default()
    }))
    .insert_resource(ClearColor(Color::srgb(0.06, 0.07, 0.10)))
    .add_plugins(ModApi)
    .add_systems(Startup, setup)
    .add_systems(PreUpdate, (read_input, api::read_devices, measure_arena))
    .add_systems(
        PostUpdate,
        (
            draw_shapes,
            show_hud,
            api::draw_shapes,
            api::draw_numbers,
            api::draw_outlines,
            api::apply_view,
            api::draw_solids,
            api::apply_view_3d,
        ),
    );
    app
}

/// What mods see: Oxeon, the types the game exposes, and their resources.
/// Without a window or rendering, so it also runs headless (in tests).
pub struct ModApi;

impl Plugin for ModApi {
    fn build(&self, app: &mut App) {
        // Each edit restarts the mod: what the old version spawned goes.
        // A mod that fails stops, with the reason in the console, but the
        // page goes on: it's an editor.
        app.add_plugins(OxeonPlugin {
            restart_on_reload: true,
            failure_policy: oxeon::ModFailurePolicy::Always(oxeon::FailureAction::DisableMod),
            ..default()
        })
        .expose_to_mods::<Transform>()
        .expose_to_mods::<Shape>()
        .expose_to_mods::<Keys>()
        .expose_to_mods::<Arena>()
        .expose_to_mods::<Hud>()
        .expose_to_mods::<Random>()
        .init_resource::<Keys>()
        .init_resource::<Arena>()
        .init_resource::<Hud>()
        .init_resource::<Random>()
        .init_resource::<Paused>()
        .init_resource::<Hills>()
        .expose_method_to_mods("height", &["x", "y"], |h: &Hills, x: f32, y: f32| {
            h.height(x, y)
        })
        .add_plugins((api::GameApi, skins::SkinPlugin))
        .add_systems(PreUpdate, reseed);
    }
}

#[derive(Component)]
struct HudText;

fn setup(mut commands: Commands) {
    // The 3D camera draws first, when a mod turns it on (`View3d`); the 2D
    // camera draws over it (numbers, 2D shapes and outlines).
    commands.spawn((
        Camera3d::default(),
        Camera {
            order: 0,
            is_active: false,
            ..default()
        },
        // No lookup tables needed (the 3D feature set without them is smaller).
        bevy::render::view::Tonemapping::Reinhard,
        Transform::from_xyz(0.0, 6.0, 12.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn((
        Camera2d,
        Camera {
            order: 1,
            ..default()
        },
    ));
    commands.spawn((
        DirectionalLight {
            illuminance: 9_000.0,
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_xyz(4.0, 10.0, 6.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.insert_resource(GlobalAmbientLight {
        color: Color::WHITE,
        brightness: 400.0,
        ..default()
    });
    commands.spawn((
        HudText,
        Text::new(""),
        TextFont {
            font_size: bevy::text::FontSize::Px(20.0),
            ..default()
        },
        TextColor(Color::srgb(0.85, 0.88, 0.95)),
        Node {
            position_type: PositionType::Absolute,
            top: Val::Px(12.0),
            left: Val::Px(14.0),
            ..default()
        },
    ));
}

/// The page paused the game: time stands still and mods see no input.
#[derive(Resource, Default)]
pub struct Paused(pub bool);

fn read_input(
    paused: Res<Paused>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window>,
    cameras: Query<(&Camera, &GlobalTransform)>,
    mut state: ResMut<Keys>,
) {
    if paused.0 {
        let (x, y) = (state.mouse_x, state.mouse_y);
        *state = Keys {
            mouse_x: x,
            mouse_y: y,
            ..default()
        };
        return;
    }
    let any = |codes: &[KeyCode]| codes.iter().any(|c| keys.pressed(*c));
    state.left = any(&[KeyCode::ArrowLeft, KeyCode::KeyA]);
    state.right = any(&[KeyCode::ArrowRight, KeyCode::KeyD]);
    state.up = any(&[KeyCode::ArrowUp, KeyCode::KeyW]);
    state.down = any(&[KeyCode::ArrowDown, KeyCode::KeyS]);
    state.space = keys.pressed(KeyCode::Space);
    state.mouse_down = mouse.pressed(MouseButton::Left);
    if let (Ok(window), Ok((camera, transform))) = (windows.single(), cameras.single())
        && let Some(cursor) = window.cursor_position()
        && let Ok(at) = camera.viewport_to_world_2d(transform, cursor)
    {
        state.mouse_x = at.x;
        state.mouse_y = at.y;
    }
}

/// The visible area, in world units: the window, over the camera's zoom.
fn measure_arena(windows: Query<&Window>, view: Res<api::View>, mut arena: ResMut<Arena>) {
    if let Ok(window) = windows.single() {
        let zoom = view.zoom.clamp(0.01, 100.0);
        let (width, height) = (window.width() / zoom, window.height() / zoom);
        if arena.width != width || arena.height != height {
            arena.width = width;
            arena.height = height;
        }
    }
}

/// xorshift32: enough randomness for mods' games.
fn reseed(mut random: ResMut<Random>, time: Res<Time>) {
    let mut x = random.seed ^ (time.elapsed().subsec_nanos() | 1);
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    random.seed = x;
}

/// Meshes and materials made for shapes, by shape and by color: mods that
/// change a shape every frame reuse them. Emptied when it gets big.
#[derive(Default)]
struct ShapeAssets {
    meshes: std::collections::HashMap<(u32, u32), Handle<Mesh>>,
    materials: std::collections::HashMap<[u32; 3], Handle<ColorMaterial>>,
}

/// Gives each new or changed `Shape` its mesh and color.
fn draw_shapes(
    mut commands: Commands,
    shapes: Query<(Entity, &Shape), Changed<Shape>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    mut cache: Local<ShapeAssets>,
) {
    if cache.meshes.len() > 1024 {
        cache.meshes.clear();
    }
    if cache.materials.len() > 1024 {
        cache.materials.clear();
    }
    for (entity, shape) in &shapes {
        let size = shape.size.max(0.0);
        let mesh = cache
            .meshes
            .entry((shape.kind, size.to_bits()))
            .or_insert_with(|| match shape.kind {
                1 => meshes.add(Rectangle::new(size, size)),
                2 => meshes.add(Triangle2d::new(
                    Vec2::new(0.0, size * 0.6),
                    Vec2::new(-size * 0.45, -size * 0.4),
                    Vec2::new(size * 0.45, -size * 0.4),
                )),
                _ => meshes.add(Circle::new(size * 0.5)),
            })
            .clone();
        let key = [shape.r.to_bits(), shape.g.to_bits(), shape.b.to_bits()];
        let material = cache
            .materials
            .entry(key)
            .or_insert_with(|| {
                materials.add(ColorMaterial::from(Color::srgb(shape.r, shape.g, shape.b)))
            })
            .clone();
        commands
            .entity(entity)
            .insert((Mesh2d(mesh), MeshMaterial2d(material)));
    }
}

fn show_hud(hud: Res<Hud>, mut text: Query<&mut Text, With<HudText>>) {
    if !hud.is_changed() {
        return;
    }
    if let Ok(mut text) = text.single_mut() {
        let mut parts = Vec::new();
        if hud.score != 0 {
            parts.push(format!("Score {}", hud.score));
        }
        if hud.lives != 0 {
            parts.push(format!("Lives {}", hud.lives));
        }
        text.0 = parts.join("   ");
    }
}
