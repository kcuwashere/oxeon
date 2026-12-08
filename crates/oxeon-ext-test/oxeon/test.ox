#[ext = "test"]
fn add(a: i32, b: i32) -> i32;
#[ext = "test"]
fn count() -> i64;
#[ext = "test"]
fn fail() -> i32;
#[ext = "test"]
fn greet(name: usize, len: usize, out: usize, cap: usize) -> i32;
#[ext = "test"]
fn read_file(path: usize, len: usize, out: usize, cap: usize) -> i32;
#[ext = "test"]
fn write_file(path: usize, len: usize, data: usize, data_len: usize, top: i32) -> i32;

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

/// The file `path` names in the program's sandbox, read by the host: its
/// text, or the host's status (`-3` outside the sandbox, `-4` read-only,
/// `-5` leaving its directory, `-6` through a link, `-8` unreadable).
pub fn read(path: &str) -> Result<String, i32> {
    let mut buf = vec![0u8; 256];
    let n = read_file(path.as_ptr() as usize, path.len(), buf.as_mut_ptr() as usize, buf.len());
    if n < 0 {
        return Err(n);
    }
    buf.truncate(n as usize);
    Ok(String::from_utf8(buf).unwrap())
}

/// Writes `text` into the file `path` names in the program's sandbox, by
/// the host (`top`: only directly in a granted directory, `-7` otherwise).
pub fn write(path: &str, text: &str, top: bool) -> Result<(), i32> {
    let n = write_file(path.as_ptr() as usize, path.len(), text.as_ptr() as usize, text.len(), top as i32);
    if n < 0 { Err(n) } else { Ok(()) }
}
