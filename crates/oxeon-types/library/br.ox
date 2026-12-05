trait S { fn a(&self) -> u8; }
struct R;
impl S for R { fn a(&self) -> u8 { 7 } }
fn main() {
    let b: Box<dyn S> = Box::new(R);
    let r: &dyn S = b.as_ref();
    let r2: &dyn S = &*b;
    let x: Box<u8> = Box::new(3);
    let y: &u8 = x.as_ref();
    println!("{} {} {}", r.a(), r2.a(), y);
}
