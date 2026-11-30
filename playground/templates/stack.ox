// Stack, in 3D: a block slides over the tower; press space (or click) to
// drop it. What hangs over the edge falls off, so the blocks get smaller.
// Drop it right on top for a perfect fit. How high can you build?

/// A block in the tower.
#[derive(Component)]
struct Block;

/// The block that slides, waiting to be dropped.
#[derive(Component)]
struct Slider {
    /// Units per second along the axis it moves on; the sign is the way.
    speed: f32,
}

/// A piece cut off the tower, falling.
#[derive(Component)]
struct Falling {
    vy: f32,
}

#[derive(Component)]
struct Counter;

/// The top of the tower, where the next block has to land.
#[derive(Resource, Default)]
struct Tower {
    x: f32,
    z: f32,
    width: f32,
    depth: f32,
    level: u32,
    /// The slider moves along x, or else along z.
    along_x: bool,
    over: bool,
    /// Where the camera looks, easing up as the tower grows.
    camera_y: f32,
}

const HEIGHT: f32 = 0.5;
const SIZE: f32 = 3.0;
const RANGE: f32 = 4.5;

/// The color of the block at `level`: a slow rainbow up the tower.
fn shade(level: u32) -> Draw3d {
    let h = level as f32 * 0.3;
    Draw3d::cube(1.0).color(
        0.55 + 0.4 * h.cos(),
        0.55 + 0.4 * (h + 2.1).cos(),
        0.55 + 0.4 * (h + 4.2).cos(),
    )
}

fn block(width: f32, depth: f32, level: u32) -> Draw3d {
    let s = shade(level);
    Draw3d::cuboid(width, HEIGHT, depth).color(s.r, s.g, s.b)
}

fn new_slider(commands: &mut Commands, tower: &Tower) {
    let y = tower.level as f32 * HEIGHT;
    let (x, z) = if tower.along_x {
        (-RANGE, tower.z)
    } else {
        (tower.x, -RANGE)
    };
    let speed = 3.0 + tower.level as f32 * 0.12;
    commands.spawn((
        Transform::from_xyz(x, y, z),
        block(tower.width, tower.depth, tower.level),
        Slider { speed },
    ));
}

/// A new game: the base block and the first slider.
fn start(commands: &mut Commands, tower: &mut Tower) {
    tower.x = 0.0;
    tower.z = 0.0;
    tower.width = SIZE;
    tower.depth = SIZE;
    tower.level = 1;
    tower.along_x = true;
    tower.over = false;
    commands.spawn((
        Transform::from_xyz(0.0, 0.0, 0.0),
        block(SIZE, SIZE, 0),
        Block,
    ));
    new_slider(commands, tower);
}

fn setup(
    mut commands: Commands,
    arena: Res<Arena>,
    mut tower: ResMut<Tower>,
    mut background: ResMut<Background>,
) {
    background.r = 0.10;
    background.g = 0.11;
    background.b = 0.18;
    commands.spawn((
        Transform::from_xyz(0.0, arena.height * 0.5 - 60.0, 0.0),
        Number::new(0.0).size(56.0),
        Counter,
    ));
    start(&mut commands, &mut tower);
    println!("Press space or click to drop the block.");
}

fn play(
    time: Res<Time>,
    keyboard: Res<Keyboard>,
    mouse: Res<Mouse>,
    mut tower: ResMut<Tower>,
    mut commands: Commands,
    mut sounds: MessageWriter<Sound>,
    mut sliders: Query<(Entity, &mut Transform, &mut Slider)>,
    blocks: Query<Entity, With<Block>>,
) {
    let dt = time.delta_secs();
    let drop = keyboard.just_pressed(Key::Space) || mouse.just_pressed(MouseButton::Left);
    if tower.over {
        if drop {
            for e in &blocks {
                commands.entity(e).despawn();
            }
            start(&mut commands, &mut tower);
        }
        return;
    }
    for (e, mut t, mut slider) in &mut sliders {
        // Back and forth along its axis.
        let pos = if tower.along_x {
            t.translation.x
        } else {
            t.translation.z
        };
        let mut next = pos + slider.speed * dt;
        if next > RANGE || next < -RANGE {
            slider.speed = -slider.speed;
            next = next.clamp(-RANGE, RANGE);
        }
        if tower.along_x {
            t.translation.x = next;
        } else {
            t.translation.z = next;
        }
        if !drop {
            continue;
        }

        // Dropped: how much of it is over the tower?
        let center = if tower.along_x { tower.x } else { tower.z };
        let size = if tower.along_x {
            tower.width
        } else {
            tower.depth
        };
        let mut offset = next - center;
        let y = tower.level as f32 * HEIGHT;
        commands.entity(e).despawn();
        if offset.abs() < 0.08 {
            // A perfect fit: it snaps on top.
            offset = 0.0;
            sounds.write(Sound::tone(880.0 + tower.level as f32 * 20.0, 0.15).wave(Wave::Triangle));
        }
        let kept = size - offset.abs();
        if kept <= 0.0 {
            // Missed the tower completely: it falls, and the game is over.
            let (w, d) = (tower.width, tower.depth);
            commands.spawn((
                Transform::from_translation(t.translation),
                block(w, d, tower.level),
                Falling { vy: 0.0 },
            ));
            tower.over = true;
            sounds.write(Sound::tone(300.0, 0.6).wave(Wave::Sawtooth).slide_to(60.0));
            info!(
                "Game over at {} blocks. Press space to play again.",
                tower.level - 1
            );
            continue;
        }
        // The part over the tower stays; the overhang falls.
        let kept_center = center + offset * 0.5;
        let cut = size - kept;
        let cut_center = kept_center + offset.signum() * (kept + cut) * 0.5;
        if tower.along_x {
            tower.x = kept_center;
            tower.width = kept;
        } else {
            tower.z = kept_center;
            tower.depth = kept;
        }
        commands.spawn((
            Transform::from_xyz(tower.x, y, tower.z),
            block(tower.width, tower.depth, tower.level),
            Block,
        ));
        if cut > 0.0 {
            let (x, z, w, d) = if tower.along_x {
                (cut_center, tower.z, cut, tower.depth)
            } else {
                (tower.x, cut_center, tower.width, cut)
            };
            commands.spawn((
                Transform::from_xyz(x, y, z),
                block(w, d, tower.level),
                Falling { vy: 0.0 },
            ));
            sounds.write(Sound::tone(440.0, 0.08).wave(Wave::Square).volume(0.15));
        }
        tower.level += 1;
        tower.along_x = !tower.along_x;
        new_slider(&mut commands, &tower);
    }
}

/// Cut-off pieces fall and go.
fn fall(
    time: Res<Time>,
    tower: Res<Tower>,
    mut commands: Commands,
    mut pieces: Query<(Entity, &mut Transform, &mut Falling)>,
) {
    let dt = time.delta_secs();
    for (e, mut t, mut f) in &mut pieces {
        f.vy -= 9.8 * dt;
        t.translation.y += f.vy * dt;
        t.rotate_x(0.8 * dt);
        if t.translation.y < tower.camera_y - 20.0 {
            commands.entity(e).despawn();
        }
    }
}

/// The camera rises with the tower; the score shows the blocks placed.
fn camera(
    time: Res<Time>,
    mut tower: ResMut<Tower>,
    mut view: ResMut<View3d>,
    mut counters: Query<&mut Number, With<Counter>>,
) {
    let goal = tower.level as f32 * HEIGHT;
    tower.camera_y += (goal - tower.camera_y) * (2.0 * time.delta_secs()).min(1.0);
    let y = tower.camera_y;
    view.look(Vec3::new(8.0, y + 6.5, 8.0), Vec3::new(0.0, y - 1.0, 0.0));
    for mut n in &mut counters {
        n.value = (tower.level - 1) as f32;
    }
}

pub fn plugin(app: &mut App) {
    app.init_resource::<Tower>();
    app.add_systems(Startup, setup);
    app.add_systems(Update, (play, fall, camera).chain());
}
