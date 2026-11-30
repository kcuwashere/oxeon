# Structs

> Grouping values in structs, methods and associated functions with impl, and deriving Debug, Clone, Copy and Default.

## Defining and using a struct

```oxeon,program
struct Player {
    health: i32,
    speed: f32,
    alive: bool,
}

fn main() {
    let mut p = Player { health: 100, speed: 1.5, alive: true };
    p.health -= 30;
    let alive = p.alive;
    let fast = Player { health: 50, speed: 3.0, alive };
    println!("{} {} {}", p.health, fast.speed, fast.alive);
}
```

```text,output
70 3 true
```

When a variable has the same name as a field, it can be written once: `Player { health: 50, speed: 3.0, alive }` uses the variable `alive` for the field `alive`. (Rust's `..other` to take the remaining fields from another value is planned.)

Tuple structs have unnamed fields, and unit structs have none:

```oxeon,program
struct Meters(f32);
struct Marker;

fn main() {
    let d = Meters(12.5);
    let _m = Marker;
    println!("{}", d.0 * 2.0);
}
```

```text,output
25
```

## Methods

`impl` gives a type methods. A method's first parameter is `self`, `&self` or `&mut self`: the value it's called on, taken, borrowed, or borrowed to change.

```oxeon,program
struct Counter {
    count: u32,
}

impl Counter {
    /// A counter at zero (an associated function: no `self`).
    fn new() -> Counter {
        Counter { count: 0 }
    }

    fn tick(&mut self) {
        self.count += 1;
    }

    fn is_even(&self) -> bool {
        self.count % 2 == 0
    }
}

fn main() {
    let mut c = Counter::new();
    c.tick();
    c.tick();
    c.tick();
    println!("{} {}", c.count, c.is_even());
}
```

```text,output
3 false
```

Functions without `self` are called on the type: `Counter::new()`. Inside an `impl`, `Self` is the type itself.

## Derives

`#[derive(..)]` gives a struct standard behavior:

- `Debug` lets `{:?}` print it.
- `Clone` and `Copy` make it copied rather than moved (see [Ownership](/book/ownership/)).
- `Default` lets a mod's resources start at their defaults (`app.init_resource::<T>()`, in [Resources, commands and messages](/book/resources-commands-messages/)).

```oxeon,program
#[derive(Debug, Clone, Copy)]
struct Stats {
    attack: u32,
    defense: u32,
}

fn main() {
    let a = Stats { attack: 5, defense: 2 };
    let b = a;
    println!("{a:?}");
    println!("{:?}", (b.attack, b.defense));
}
```

```text,output
Stats { attack: 5, defense: 2 }
(5, 2)
```

`{:#?}` prints it over several lines, indented.
