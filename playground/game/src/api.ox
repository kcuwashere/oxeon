// The playground game's Oxeon code for mods: builders and methods for its
// types. Mods are compiled with it (see `api.rs`); `Key` is generated
// there from the keys the game reads.

/// A mouse button, for `Mouse::pressed` and friends.
#[derive(Clone, Copy)]
pub enum MouseButton { Left, Right, Middle }

impl MouseButton {
    /// Its bit in `Mouse`'s fields.
    pub fn bit(self) -> u32 {
        match self {
            MouseButton::Left => 1,
            MouseButton::Right => 2,
            MouseButton::Middle => 4,
        }
    }
}

impl Keyboard {
    /// Whether `key` is held down.
    pub fn pressed(&self, key: Key) -> bool { (self.held & key.bit()) != 0 }
    /// Whether `key` went down this frame.
    pub fn just_pressed(&self, key: Key) -> bool { (self.pressed & key.bit()) != 0 }
    /// Whether `key` came up this frame.
    pub fn just_released(&self, key: Key) -> bool { (self.released & key.bit()) != 0 }
    /// -1, 0 or 1: left/right with the arrow keys or A/D.
    pub fn horizontal(&self) -> f32 {
        let mut x = 0.0;
        if self.pressed(Key::Left) || self.pressed(Key::A) { x -= 1.0; }
        if self.pressed(Key::Right) || self.pressed(Key::D) { x += 1.0; }
        x
    }
    /// -1, 0 or 1: down/up with the arrow keys or S/W.
    pub fn vertical(&self) -> f32 {
        let mut y = 0.0;
        if self.pressed(Key::Down) || self.pressed(Key::S) { y -= 1.0; }
        if self.pressed(Key::Up) || self.pressed(Key::W) { y += 1.0; }
        y
    }
}

impl Mouse {
    /// Whether `button` is held down.
    pub fn pressed(&self, button: MouseButton) -> bool { (self.held & button.bit()) != 0 }
    /// Whether `button` went down this frame.
    pub fn just_pressed(&self, button: MouseButton) -> bool { (self.pressed & button.bit()) != 0 }
    /// Whether `button` came up this frame.
    pub fn just_released(&self, button: MouseButton) -> bool { (self.released & button.bit()) != 0 }
    /// Where the mouse is, in world units.
    pub fn position(&self) -> Vec2 { Vec2::new(self.x, self.y) }
}

impl Draw {
    /// A white circle `diameter` across.
    pub fn circle(diameter: f32) -> Draw { Draw::shape(0, diameter, diameter) }
    /// A white ellipse.
    pub fn ellipse(width: f32, height: f32) -> Draw { Draw::shape(0, width, height) }
    /// A white rectangle.
    pub fn rect(width: f32, height: f32) -> Draw { Draw::shape(1, width, height) }
    /// A white square.
    pub fn square(side: f32) -> Draw { Draw::shape(1, side, side) }
    /// A white triangle, pointing along y (a `Transform`'s `up()`).
    pub fn triangle(width: f32, height: f32) -> Draw { Draw::shape(2, width, height) }
    /// A white ring `diameter` across.
    pub fn ring(diameter: f32) -> Draw { Draw::shape(3, diameter, diameter) }
    fn shape(kind: u32, width: f32, height: f32) -> Draw {
        Draw { kind, width, height, r: 1.0, g: 1.0, b: 1.0, a: 1.0 }
    }
    /// The same shape in another color (each part from 0 to 1).
    pub fn color(self, r: f32, g: f32, b: f32) -> Draw {
        Draw { kind: self.kind, width: self.width, height: self.height, r, g, b, a: self.a }
    }
    /// The same shape, see-through (`a` from 0 to 1).
    pub fn alpha(self, a: f32) -> Draw {
        Draw { kind: self.kind, width: self.width, height: self.height, r: self.r, g: self.g, b: self.b, a }
    }
}

impl Number {
    /// `value`, white, 32 high, without decimals.
    pub fn new(value: f32) -> Number {
        Number { value, decimals: 0, size: 32.0, r: 1.0, g: 1.0, b: 1.0, a: 1.0 }
    }
    /// The same number, `size` high.
    pub fn size(self, size: f32) -> Number {
        Number { value: self.value, decimals: self.decimals, size, r: self.r, g: self.g, b: self.b, a: self.a }
    }
    /// The same number with `decimals` digits after the point.
    pub fn decimals(self, decimals: u32) -> Number {
        Number { value: self.value, decimals, size: self.size, r: self.r, g: self.g, b: self.b, a: self.a }
    }
    /// The same number in another color.
    pub fn color(self, r: f32, g: f32, b: f32) -> Number {
        Number { value: self.value, decimals: self.decimals, size: self.size, r, g, b, a: self.a }
    }
}

impl Line {
    /// A white line from `from` to `to`.
    pub fn new(from: Vec2, to: Vec2) -> Line {
        Line { x1: from.x, y1: from.y, x2: to.x, y2: to.y, r: 1.0, g: 1.0, b: 1.0, a: 1.0 }
    }
    /// The same line in another color.
    pub fn color(self, r: f32, g: f32, b: f32) -> Line {
        Line { x1: self.x1, y1: self.y1, x2: self.x2, y2: self.y2, r, g, b, a: self.a }
    }
    /// The same line, see-through.
    pub fn alpha(self, a: f32) -> Line {
        Line { x1: self.x1, y1: self.y1, x2: self.x2, y2: self.y2, r: self.r, g: self.g, b: self.b, a }
    }
}

impl Circle {
    /// A white circle's outline.
    pub fn new(center: Vec2, radius: f32) -> Circle {
        Circle { x: center.x, y: center.y, radius, r: 1.0, g: 1.0, b: 1.0, a: 1.0 }
    }
    /// The same outline in another color.
    pub fn color(self, r: f32, g: f32, b: f32) -> Circle {
        Circle { x: self.x, y: self.y, radius: self.radius, r, g, b, a: self.a }
    }
}

impl Rect {
    /// A white rectangle's outline, centered on `center`.
    pub fn new(center: Vec2, width: f32, height: f32) -> Rect {
        Rect { x: center.x, y: center.y, width, height, angle: 0.0, r: 1.0, g: 1.0, b: 1.0, a: 1.0 }
    }
    /// The same outline, turned (radians, counterclockwise).
    pub fn rotated(self, angle: f32) -> Rect {
        Rect { x: self.x, y: self.y, width: self.width, height: self.height, angle, r: self.r, g: self.g, b: self.b, a: self.a }
    }
    /// The same outline in another color.
    pub fn color(self, r: f32, g: f32, b: f32) -> Rect {
        Rect { x: self.x, y: self.y, width: self.width, height: self.height, angle: self.angle, r, g, b, a: self.a }
    }
}

/// The shape of a sound's wave.
#[derive(Clone, Copy)]
pub enum Wave { Sine, Square, Sawtooth, Triangle, Noise }

impl Sound {
    /// A soft sine tone: `frequency` hertz for `duration` seconds.
    pub fn tone(frequency: f32, duration: f32) -> Sound {
        Sound { frequency, duration, volume: 0.3, wave: 0, slide_to: 0.0 }
    }
    /// A burst of noise, for hits and explosions.
    pub fn noise(duration: f32) -> Sound {
        Sound { frequency: 0.0, duration, volume: 0.3, wave: 4, slide_to: 0.0 }
    }
    /// The same sound with another wave.
    pub fn wave(self, wave: Wave) -> Sound {
        let index = match wave {
            Wave::Sine => 0,
            Wave::Square => 1,
            Wave::Sawtooth => 2,
            Wave::Triangle => 3,
            Wave::Noise => 4,
        };
        Sound { frequency: self.frequency, duration: self.duration, volume: self.volume, wave: index, slide_to: self.slide_to }
    }
    /// The same sound, louder or softer (0 to 1).
    pub fn volume(self, volume: f32) -> Sound {
        Sound { frequency: self.frequency, duration: self.duration, volume, wave: self.wave, slide_to: self.slide_to }
    }
    /// The same sound, sliding to `frequency` as it plays.
    pub fn slide_to(self, frequency: f32) -> Sound {
        Sound { frequency: self.frequency, duration: self.duration, volume: self.volume, wave: self.wave, slide_to: frequency }
    }
}

impl Draw3d {
    /// A white box.
    pub fn cuboid(width: f32, height: f32, depth: f32) -> Draw3d { Draw3d::solid(0, width, height, depth) }
    /// A white cube.
    pub fn cube(side: f32) -> Draw3d { Draw3d::solid(0, side, side, side) }
    /// A white sphere `diameter` across.
    pub fn sphere(diameter: f32) -> Draw3d { Draw3d::solid(1, diameter, diameter, diameter) }
    /// A white cylinder standing along y.
    pub fn cylinder(diameter: f32, height: f32) -> Draw3d { Draw3d::solid(2, diameter, height, diameter) }
    fn solid(kind: u32, width: f32, height: f32, depth: f32) -> Draw3d {
        Draw3d { kind, width, height, depth, r: 1.0, g: 1.0, b: 1.0, a: 1.0 }
    }
    /// The same solid in another color (each part from 0 to 1).
    pub fn color(self, r: f32, g: f32, b: f32) -> Draw3d {
        Draw3d { kind: self.kind, width: self.width, height: self.height, depth: self.depth, r, g, b, a: self.a }
    }
    /// The same solid, see-through (`a` from 0 to 1).
    pub fn alpha(self, a: f32) -> Draw3d {
        Draw3d { kind: self.kind, width: self.width, height: self.height, depth: self.depth, r: self.r, g: self.g, b: self.b, a }
    }
}

impl View3d {
    /// Turns the 3D view on, with the camera at `eye` looking at `target`.
    pub fn look(&mut self, eye: Vec3, target: Vec3) {
        self.on = true;
        self.x = eye.x;
        self.y = eye.y;
        self.z = eye.z;
        self.target_x = target.x;
        self.target_y = target.y;
        self.target_z = target.z;
    }
}
