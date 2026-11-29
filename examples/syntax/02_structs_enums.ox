// Structs, enums and impl blocks.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

impl Vec2 {
    pub const ZERO: Vec2 = Vec2 { x: 0.0, y: 0.0 };

    pub fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub fn length(&self) -> f32 {
        (self.x * self.x + self.y * self.y).sqrt()
    }

    pub fn scale(&mut self, factor: f32) {
        self.x *= factor;
        self.y *= factor;
    }
}

// Tuple and unit structs.
pub struct Meters(pub f32);
pub struct Marker;

// Enums carry data, like Rust's.
#[derive(Debug, Clone)]
pub enum Shape {
    Circle { radius: f32 },
    Rect { size: Vec2 },
    Polygon(Vec<Vec2>),
    Empty,
}

impl Shape {
    pub fn area(&self) -> f32 {
        match self {
            Shape::Circle { radius } => 3.14159 * radius * radius,
            Shape::Rect { size } => size.x * size.y,
            Shape::Polygon(_) | Shape::Empty => 0.0,
        }
    }
}

fn update_syntax() {
    let a = Vec2::new(1.0, 2.0);
    let b = Vec2 { y: 5.0, ..a };
}
