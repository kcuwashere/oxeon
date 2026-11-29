// Inline WebAssembly text, allowed only in `unsafe` blocks. This is an
// Oxeon-only extension: a file that uses it is no longer valid Rust.
// Syntax provisional: `{name}` placeholders bind Oxeon locals, like `asm!`.

fn popcount(x: u32) -> u32 {
    let result: u32;
    unsafe {
        wat! {
            (local.get {x})
            i32.popcnt
            (local.set {result})
        }
    }
    result
}

// `a * b + c`, rounded after the multiply and again after the add. It isn't
// a fused multiply-add (one rounding): WebAssembly has no scalar FMA.
fn multiply_add(a: f32, b: f32, c: f32) -> f32 {
    let out: f32;
    unsafe {
        wat! {
            (f32.add
                (f32.mul (local.get {a}) (local.get {b}))
                (local.get {c}))
            (local.set {out})
        }
    }
    out
}

// SAFETY contract: the caller guarantees `ptr..ptr + len` is inside the
// mod's own linear memory.
unsafe fn fill(ptr: *mut u8, len: usize, value: u8) {
    unsafe {
        wat! {
            (memory.fill (local.get {ptr}) (local.get {value}) (local.get {len}))
        }
    }
}
