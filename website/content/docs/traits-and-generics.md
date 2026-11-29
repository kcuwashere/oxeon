# Traits and generics

> Traits with default methods, generic functions and types with bounds, associated functions through bounds, trait objects, and operators through std::ops.

## Traits

A trait declares methods a type can implement; methods can have default bodies.

```oxeon
trait Shape {
    fn area(&self) -> f32;
    fn describe(&self) -> f32 {
        self.area() * 2.0
    }
}

struct Square {
    side: f32,
}

struct Circle {
    r: f32,
}

impl Shape for Square {
    fn area(&self) -> f32 {
        self.side * self.side
    }
}

impl Shape for Circle {
    fn area(&self) -> f32 {
        3.14159 * self.r * self.r
    }
}

// Generics: compiled once for each type used (monomorphization).
fn largest<T: Shape>(a: T, b: T) -> f32 {
    a.area().max(b.area())
}

// Trait objects: one function for any `Shape`, through a method table.
fn total(shapes: &Vec<Box<dyn Shape>>) -> f32 {
    let mut sum = 0.0;
    for s in shapes {
        sum += s.area();
    }
    sum
}

pub fn shapes() -> f32 {
    let list: Vec<Box<dyn Shape>> = vec![Box::new(Square { side: 2.0 }), Box::new(Circle { r: 1.0 })];
    largest(Square { side: 1.0 }, Square { side: 3.0 }) + total(&list)
}
```

Bounds can be combined (`T: A + B`). Traits can be implemented for the primitive types too (`impl Shape for u32`).

## Associated functions through bounds

A trait's functions without `self` are called on the type parameter, as in Rust:

```oxeon
trait Zero {
    fn zero() -> Self;
}

impl Zero for f32 {
    fn zero() -> f32 {
        0.0
    }
}

fn reset<T: Zero>() -> T {
    T::zero()
}

pub fn zeroed() -> f32 {
    reset::<f32>()
}
```

## Operators

Operators on your own types come from the `std::ops` traits: `Add`, `Sub`, `Mul`, `Div`, `Rem`, `Neg`, `Not`, the bit operators and the `*Assign` forms. The impl is chosen by both operand types, so `Mul<f32>` and `Mul<Vec2>` can live side by side.

```oxeon
#[derive(Clone, Copy)]
struct V2 {
    x: f32,
    y: f32,
}

impl Add for V2 {
    type Output = V2;
    fn add(self, o: V2) -> V2 {
        V2 { x: self.x + o.x, y: self.y + o.y }
    }
}

impl Mul<f32> for V2 {
    type Output = V2;
    fn mul(self, k: f32) -> V2 {
        V2 { x: self.x * k, y: self.y * k }
    }
}

pub fn ops() -> f32 {
    let a = V2 { x: 1.0, y: 2.0 };
    let b = (a + a) * 3.0;
    b.x + b.y
}
```

Bevy's math types (`Vec2`, `Vec3`, `Vec4`, `Quat`) come with their operators in every mod.

## Not yet

Associated types beyond operators' `Output`, supertraits, blanket implementations (`impl<T: A> B for T`), `impl Trait` and `where` clauses with complex bounds are planned.
