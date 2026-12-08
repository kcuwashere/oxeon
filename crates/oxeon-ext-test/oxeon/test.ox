#[ext = "test"]
fn add(a: i32, b: i32) -> i32;
#[ext = "test"]
fn count() -> i64;
#[ext = "test"]
fn fail() -> i32;
#[ext = "test"]
fn greet(name: usize, len: usize, out: usize, cap: usize) -> i32;

/// `a + b`, by the host.
pub fn sum(a: i32, b: i32) -> i32 {
    add(a, b)
}

/// How many times it was called in this program.
pub fn next() -> i64 {
    count()
}

pub fn crash() -> i32 {
    fail()
}

/// `hello, <name>`, by the host, through the text's address and a buffer's.
pub fn hello(name: &str) -> String {
    let mut buf = vec![0u8; 32];
    let n = greet(name.as_ptr() as usize, name.len(), buf.as_mut_ptr() as usize, buf.len());
    buf.truncate(n.max(0) as usize);
    String::from_utf8(buf).unwrap()
}

/// What the host says to a name at `addr`.
pub fn hello_at(addr: usize) -> i32 {
    let mut buf = vec![0u8; 32];
    greet(addr, 4, buf.as_mut_ptr() as usize, buf.len())
}
