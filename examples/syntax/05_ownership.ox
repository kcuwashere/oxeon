// Moves, borrows, lifetimes and Drop. Checked exactly like Rust.

fn take(s: String) -> usize {
    s.len()
} // `s` is dropped here

fn borrow(s: &String) -> usize {
    s.len()
}

fn mutate(s: &mut String) {
    s.push('!');
}

fn ownership() {
    let a = String::from("mod");
    let b = a; // `a` moved into `b`; using `a` is now a compile error
    let n = borrow(&b);

    let mut c = b.clone();
    mutate(&mut c);
    let m = take(c);
}

// Lifetimes tie the output borrow to the inputs.
fn longest<'a>(x: &'a str, y: &'a str) -> &'a str {
    if x.len() > y.len() { x } else { y }
}

// Structs can hold borrows.
struct Parser<'src> {
    input: &'src str,
    pos: usize,
}

impl<'src> Parser<'src> {
    fn rest(&self) -> &'src str {
        &self.input[self.pos..]
    }
}

struct Guard {
    name: String,
}

impl Drop for Guard {
    fn drop(&mut self) {
        // runs deterministically when the value goes out of scope
    }
}
