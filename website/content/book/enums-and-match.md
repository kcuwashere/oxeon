# Enums and match

> Enums with data, match and its patterns, if let, while let and let else.

## Enums

An enum is a type whose value is one of several variants. Variants can hold data:

```oxeon,program
enum Shape {
    Circle(f32),
    Rect { w: f32, h: f32 },
    Point,
}

fn area(s: &Shape) -> f32 {
    match s {
        Shape::Circle(r) => 3.14 * r * r,
        Shape::Rect { w, h } => w * h,
        Shape::Point => 0.0,
    }
}

fn main() {
    let shapes = vec![Shape::Circle(1.0), Shape::Rect { w: 2.0, h: 3.0 }, Shape::Point];
    for s in &shapes {
        println!("{}", area(s));
    }
}
```

```text,output
3.14
6
0
```

With `#[derive(Debug)]`, `{:?}` prints an enum as it's written, with its variant's data. `Option` and `Result` print the same way:

```oxeon,program
#[derive(Debug)]
enum Command {
    Wait,
    Move { x: i32, y: i32 },
    Say(char),
}

fn main() {
    let plan = vec![Command::Move { x: 2, y: -1 }, Command::Wait, Command::Say('!')];
    for c in &plan {
        println!("{c:?}");
    }
    let found: Option<u32> = Some(4);
    println!("{:?} {:?}", found, None::<u32>);
}
```

```text,output
Move { x: 2, y: -1 }
Wait
Say('!')
Some(4) None
```

An enum whose variants hold no data converts to a number with `as`: its variant's position, counting from 0, or the number the enum gives it (`Push = 0x10`, with each variant after one more). It's handy as an index, or for a byte format:

```oxeon,program
#[derive(Clone, Copy)]
enum Suit { Clubs, Diamonds, Hearts, Spades }

#[derive(Debug, Clone, Copy)]
enum Op { Push = 0x10, Pop, Add = 0x20 }

fn main() {
    let hand = [Suit::Hearts, Suit::Spades, Suit::Hearts];
    let mut counts = [0; 4];
    for s in hand {
        counts[s as usize] += 1;
    }
    println!("{counts:?}");
    println!("{} {} {}", Op::Push as u8, Op::Pop as u8, Op::Add as u8);
}
```

```text,output
[0, 0, 2, 1]
16 17 32
```

## match

`match` compares a value against patterns, top to bottom, and runs the first arm that fits. Patterns can be literals, ranges, `|` alternatives, `_` (anything), bindings with `@`, and guards with `if`:

```oxeon,program
fn describe(n: i32) -> u32 {
    match n {
        0 => 0,
        1 | 2 | 3 => 1,
        4..=9 => 2,
        x if x < 0 => 3,
        big @ 10..=99 => 4 + big as u32 % 2,
        _ => 9,
    }
}

fn main() {
    println!(
        "{} {} {} {} {} {}",
        describe(0),
        describe(2),
        describe(7),
        describe(-4),
        describe(15),
        describe(500)
    );
}
```

```text,output
0 1 2 3 5 9
```

Every `match` is an expression, so its arms have the same type. Tuples and structs can be matched by shape:

```oxeon,program
fn side(point: (i32, i32)) -> u32 {
    match point {
        (0, 0) => 0,
        (x, y) if x > 0 && y > 0 => 1,
        (x, _) if x > 0 => 2,
        _ => 3,
    }
}

fn main() {
    println!("{} {} {}", side((0, 0)), side((3, -2)), side((-1, 4)));
}
```

```text,output
0 2 3
```

A `match` must handle every possible value. One that leaves a case out doesn't compile, and the error names what's missing:

```oxeon,fail
enum Shape {
    Circle(f32),
    Rect { w: f32, h: f32 },
    Point,
}

fn corners(s: Shape) -> u32 {
    match s {
        Shape::Rect { .. } => 4,
        Shape::Point => 0,
    }
}
```

```text,error
error[E0004]: non-exhaustive patterns: `Shape::Circle(_)` not covered
```

Add the missing arm, or end with `_ => ..` to handle everything else at once. Arms with a guard don't count toward this, because the guard might be false. In VS Code, the quick fix **Add missing match arms** adds an arm for each variant that's missing.

## if let, while let and let else

When only one pattern matters, `if let` is shorter than `match`:

```oxeon,program
enum Event {
    Key(char),
    Click(i32, i32),
}

fn main() {
    let events = vec![Event::Click(1, 2), Event::Key('q'), Event::Click(5, 5)];
    for e in &events {
        if let Event::Click(x, y) = e {
            println!("click at {x},{y}");
        }
    }
}
```

```text,output
click at 1,2
click at 5,5
```

`while let` loops as long as the pattern matches, and `let .. else` binds a pattern or leaves the function:

```oxeon,program
fn half(n: i32) -> Option<i32> {
    if n % 2 == 0 { Some(n / 2) } else { None }
}

fn halvings(start: i32) -> u32 {
    let mut n = start;
    let mut count = 0;
    while let Some(h) = half(n) {
        n = h;
        count += 1;
        if n == 0 {
            break;
        }
    }
    count
}

fn must_be_even(n: i32) -> i32 {
    let Some(h) = half(n) else {
        return -1;
    };
    h
}

fn main() {
    println!("{} {} {}", halvings(40), must_be_even(10), must_be_even(7));
}
```

```text,output
3 5 -1
```

A plain `let` must match every value too: `let Some(h) = half(n);` is an error, because `half` might return `None`. That's what `let .. else` is for.
