struct Point {
    x: i32,
    y: i32,
}

fn main() {
    let p = Point { x: 1 };
    let q: bool = p.x;
    println!("{} {}", p.x, q);
}
