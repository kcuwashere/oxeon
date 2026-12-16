
// ---- Text -------------------------------------------------------------------
// `&str` is a borrowed piece of UTF-8 text: its address and length. String
// literals are `&str`s in the module's own memory. `String` owns its text.

/// Text that can change and grow (Rust's `String`): UTF-8 bytes. A
/// `&String` passes where a `&str` is expected, and a `String` has `str`'s
/// methods.
#[derive(Clone, PartialEq, PartialOrd)]
#[lang = "string"]
pub struct String { vec: Vec<u8> }

impl Deref for String {
    type Target = str;
    fn deref(&self) -> &str { self.as_str() }
}

impl From<&str> for String {
    /// A copy of `s`.
    fn from(s: &str) -> String {
        // (Built in place, not through `with_capacity` and `push_str`: a
        // mod pays fuel for each call, and this is the commonest copy.)
        let n = __str_len(s);
        if n == 0 { return String::new(); }
        let ptr = __alloc(n, 1);
        __copy(ptr, __str_ptr(s), n);
        String { vec: Vec { ptr: ptr, len: n, cap: n } }
    }
}

impl Default for String {
    fn default() -> String { String::new() }
}

impl String {
    /// The text with each line after the first indented `levels` deep
    /// (four spaces each), for a value printed with `{:#?}` inside another.
    pub fn __indented(&self, levels: usize) -> String {
        let pad = "    ".repeat(levels);
        let mut out = String::new();
        for (i, line) in self.split('\n').enumerate() {
            if i > 0 {
                out.push('\n');
                if !line.is_empty() {
                    out.push_str(&pad);
                }
            }
            out.push_str(line);
        }
        out
    }
    /// Empty text.
    pub fn new() -> String { String { vec: Vec::new() } }
    /// Empty text with room for `capacity` bytes.
    pub fn with_capacity(capacity: usize) -> String { String { vec: Vec::with_capacity(capacity) } }
    /// Makes room for at least `additional` more bytes.
    pub fn reserve(&mut self, additional: usize) { self.vec.reserve(additional); }
    /// Makes room for `additional` more bytes, and no more.
    pub fn reserve_exact(&mut self, additional: usize) { self.vec.reserve_exact(additional); }
    /// The text, borrowed.
    pub fn as_str(&self) -> &str { __str_from(self.vec.ptr, self.vec.len) }
    /// Adds `s` at the end.
    pub fn push_str(&mut self, s: &str) {
        let n = __str_len(s);
        if n == 0 { return; }
        if self.vec.cap - self.vec.len < n { self.vec.reserve(n); }
        __copy(self.vec.ptr + self.vec.len, __str_ptr(s), n);
        self.vec.len += n;
    }
    /// Adds a character at the end (its UTF-8 bytes).
    pub fn push(&mut self, c: char) {
        let code = c as u32;
        if code < 0x80 {
            self.vec.push(code as u8);
        } else if code < 0x800 {
            self.vec.push((0xC0 | (code >> 6)) as u8);
            self.vec.push((0x80 | (code & 0x3F)) as u8);
        } else if code < 0x10000 {
            self.vec.push((0xE0 | (code >> 12)) as u8);
            self.vec.push((0x80 | ((code >> 6) & 0x3F)) as u8);
            self.vec.push((0x80 | (code & 0x3F)) as u8);
        } else {
            self.vec.push((0xF0 | (code >> 18)) as u8);
            self.vec.push((0x80 | ((code >> 12) & 0x3F)) as u8);
            self.vec.push((0x80 | ((code >> 6) & 0x3F)) as u8);
            self.vec.push((0x80 | (code & 0x3F)) as u8);
        }
    }
    /// Removes the last character and returns it, if there is one.
    pub fn pop(&mut self) -> Option<char> {
        if self.vec.len == 0 {
            return None;
        }
        let mut start = self.vec.len - 1;
        while start > 0 && (text::byte(self.vec.ptr + start) & 0xC0) == 0x80 {
            start -= 1;
        }
        let (c, _) = text::decode(self.vec.ptr + start);
        self.vec.len = start;
        Some(c)
    }
    /// The number of bytes (not characters).
    pub fn len(&self) -> usize { self.vec.len }
    /// Whether it's empty.
    pub fn is_empty(&self) -> bool { self.vec.len == 0 }
    /// How many bytes fit before it needs more memory.
    pub fn capacity(&self) -> usize { self.vec.cap }
    /// Empties it.
    pub fn clear(&mut self) { self.vec.len = 0; }
    /// Keeps the first `len` bytes.
    #[track_caller]
    pub fn truncate(&mut self, len: usize) {
        if len <= self.vec.len {
            if !self.as_str().is_char_boundary(len) { panic!("assertion failed: self.is_char_boundary(new_len)"); }
            self.vec.len = len;
        }
    }
    /// Inserts a character at byte `idx`.
    #[track_caller]
    pub fn insert(&mut self, idx: usize, ch: char) {
        let mut c = String::new();
        c.push(ch);
        self.insert_str(idx, c.as_str());
    }
    /// Inserts text at byte `idx`.
    #[track_caller]
    pub fn insert_str(&mut self, idx: usize, s: &str) {
        if !self.as_str().is_char_boundary(idx) { panic!("assertion failed: self.is_char_boundary(idx)"); }
        let tail = self.vec.split_off(idx);
        self.push_str(s);
        self.vec.extend_from_slice(tail.as_slice());
    }
    /// Removes the character at byte `idx` and returns it.
    #[track_caller]
    pub fn remove(&mut self, idx: usize) -> char {
        // As Rust's `self[idx..].chars().next()`.
        if idx > self.vec.len || !self.as_str().is_char_boundary(idx) {
            self.as_str().__slice_fail(idx, self.vec.len, false);
        }
        if idx == self.vec.len { panic!("cannot remove a char from the end of a string"); }
        let (c, len) = text::decode(self.vec.ptr + idx);
        let tail = self.vec.split_off(idx + len);
        self.vec.truncate(idx);
        self.vec.extend_from_slice(tail.as_slice());
        c
    }
    /// Keeps only the characters for which `f` returns `true`.
    pub fn retain<F: FnMut(char) -> bool>(&mut self, mut f: F) {
        let p = self.vec.ptr;
        let n = self.vec.len;
        let mut kept: Vec<u8> = Vec::with_capacity(n);
        let mut i = 0;
        while i < n {
            let (c, len) = text::decode(p + i);
            if f(c) {
                let mut k = 0;
                while k < len { kept.push(text::byte(p + i + k)); k += 1; }
            }
            i += len;
        }
        self.vec = kept;
    }
    /// Its UTF-8 bytes, using it up.
    pub fn into_bytes(self) -> Vec<u8> { self.vec }
    /// Splits it at byte `at`: it keeps what's before, and the rest is
    /// returned.
    #[track_caller]
    pub fn split_off(&mut self, at: usize) -> String {
        if !self.as_str().is_char_boundary(at) { panic!("assertion failed: self.is_char_boundary(at)"); }
        String { vec: self.vec.split_off(at) }
    }
    /// Removes the text in `range` (of bytes, on character boundaries) and
    /// gives back its characters.
    #[track_caller]
    pub fn drain<R: RangeBounds<usize>>(&mut self, range: R) -> iter::IntoIter<char> {
        let (a, b) = range.positions_in(self.vec.len);
        if !self.as_str().is_char_boundary(a) { panic!("assertion failed: self.is_char_boundary(start)"); }
        if !self.as_str().is_char_boundary(b) { panic!("assertion failed: self.is_char_boundary(end)"); }
        let taken: Vec<char> = __str_from(self.vec.ptr + a, b - a).chars().collect();
        self.vec.drain(a..b);
        taken.into_iter()
    }
    /// Replaces the bytes in `range` with `with`.
    #[track_caller]
    pub fn replace_range<R: RangeBounds<usize>>(&mut self, range: R, with: &str) {
        let (a, b) = range.positions_in(self.vec.len);
        if !self.as_str().is_char_boundary(a) { panic!("assertion failed: self.is_char_boundary(n)"); }
        if !self.as_str().is_char_boundary(b) { panic!("assertion failed: self.is_char_boundary(n)"); }
        let tail = self.vec.split_off(b);
        self.vec.truncate(a);
        self.push_str(with);
        self.vec.extend_from_slice(tail.as_slice());
    }
    /// `vec` as text, which it must be: the library's own ASCII.
    pub fn __from_ascii(vec: Vec<u8>) -> String { String { vec: vec } }
    /// The text in `vec`, if it's UTF-8.
    pub fn from_utf8(vec: Vec<u8>) -> Result<String, FromUtf8Error> {
        match text::validate(vec.ptr, vec.len) {
            None => Ok(String { vec: vec }),
            Some((valid_up_to, error_len)) => Err(FromUtf8Error {
                bytes: vec,
                error: Utf8Error { valid_up_to: valid_up_to, error_len: error_len },
            }),
        }
    }
    /// The text in `bytes`, with each sequence that isn't UTF-8 replaced
    /// by `U+FFFD` (Rust gives a `Cow<str>`; this gives the `String`, whose
    /// `to_string()` and `into_owned()` are themselves).
    pub fn from_utf8_lossy(bytes: &[u8]) -> String {
        let mut out = String::new();
        let mut at = 0;
        let n = bytes.len();
        while at < n {
            match text::validate(bytes.__addr() + at, n - at) {
                None => {
                    out.push_str(__str_from(bytes.__addr() + at, n - at));
                    break;
                }
                Some((valid, bad)) => {
                    out.push_str(__str_from(bytes.__addr() + at, valid));
                    out.push('\u{FFFD}');
                    // (An unfinished sequence at the end: all of the rest.)
                    let skip = match bad {
                        Some(len) => len as usize,
                        None => n - at - valid,
                    };
                    at += valid + skip;
                }
            }
        }
        out
    }
    /// Itself: what Rust's `Cow<str>` gives (see `from_utf8_lossy`).
    pub fn into_owned(self) -> String { self }
    /// The text `format!` made, from where the host put it
    /// (`address | length << 32`).
    pub fn from_host_text(bits: u64) -> String {
        let len = (bits >> 32) as usize;
        String { vec: Vec { ptr: (bits & 0xFFFFFFFF) as usize, len: len, cap: len } }
    }
    /// `format!`: adds the text the host formatted for some of its
    /// placeholders (`address | length << 32`), and frees it.
    pub fn __push_host_text(&mut self, bits: u64) {
        let t = String::from_host_text(bits);
        self.push_str(t.as_str());
    }
    /// `format!`: adds `s` as `{}` with a width or precision formats it:
    /// cut to the precision (in `char`s), then padded to the width with
    /// `fill` (`align`: 1 left, 2 center, 3 right, 0 unsaid, which is
    /// left). A width or precision of `usize::MAX` is none.
    pub fn __push_formatted(&mut self, s: &str, width: usize, precision: usize, fill: char, align: u8) {
        let mut count = 0;
        let mut end = 0;
        for c in s.chars() {
            if count == precision {
                break;
            }
            end += c.len_utf8();
            count += 1;
        }
        let missing = if width != usize::MAX && width > count { width - count } else { 0 };
        let (before, after) = match align {
            2 => (missing / 2, missing - missing / 2),
            3 => (missing, 0),
            _ => (0, missing),
        };
        self.__push_fill(fill, before);
        self.push_str(__str_from(__str_ptr(s), end));
        self.__push_fill(fill, after);
    }
    /// `{:?}` of text: in quotes, with `"`, `\` and control characters
    /// escaped, and the characters Rust's `Debug` for `char` escapes
    /// (combining marks, unprintable ones) escaped as it does.
    pub fn __push_debug(&mut self, s: &str) {
        self.push_str("\"");
        let p = __str_ptr(s);
        let n = __str_len(s);
        // Each run of characters written as they are is copied at once.
        let mut run = 0;
        let mut i = 0;
        while i < n {
            // (A loop of its own, so its turns cost only the check.)
            while i < n {
                let b: u8 = __read(p + i);
                if b < 0x20 || b >= 0x7F || b == b'"' || b == b'\\' {
                    break;
                }
                i += 1;
            }
            if i == n {
                break;
            }
            self.push_str(__str_from(p + run, i - run));
            i += self.__push_escaped(__str_from(p + i, n - i));
            run = i;
        }
        self.push_str(__str_from(p + run, n - run));
        self.push_str("\"");
    }
    /// `{:?}` of text: the escape for the character `s` starts with, which
    /// isn't written as it is; how many bytes it takes up.
    fn __push_escaped(&mut self, s: &str) -> usize {
        let c = s.chars().next().unwrap();
        if c == '"' {
            self.push_str("\\\"");
        } else if c == '\\' {
            self.push_str("\\\\");
        } else if c == '\n' {
            self.push_str("\\n");
        } else if c == '\r' {
            self.push_str("\\r");
        } else if c == '\t' {
            self.push_str("\\t");
        } else if c == '\0' {
            self.push_str("\\0");
        } else {
            // (Apart, so the common escapes above don't pay for these.)
            self.__push_char_escape(c);
        }
        c.len_utf8()
    }
    fn __push_char_escape(&mut self, c: char) {
        if (c as u32) < 0x80 {
            let hex = format!("\\u{{{:x}}}", c as u32);
            self.push_str(hex.as_str());
        } else {
            // As `{:?}` writes it for a `char`, without its quotes.
            let t = format!("{:?}", c);
            self.push_str(__str_from(__str_ptr(t.as_str()) + 1, t.len() - 2));
        }
    }
    /// `count` of the character `fill`, for padding.
    fn __push_fill(&mut self, fill: char, count: usize) {
        if count == 0 {
            return;
        }
        if (fill as u32) >= 0x80 {
            let mut j = 0;
            while j < count {
                self.push(fill);
                j += 1;
            }
            return;
        }
        self.vec.reserve(count);
        let at = self.vec.ptr + self.vec.len;
        let mut i = 0;
        while i < count {
            __write(at + i, fill as u8);
            i += 1;
        }
        self.vec.len += count;
    }
    /// `print!`: the part of this text that starts at byte `start`, as
    /// `address | length << 32`: at most 8 KiB (what the host takes in one
    /// message), ending at a `char`'s boundary; a length of 0 at its end.
    pub fn __print_part(&self, start: usize) -> u64 {
        let len = self.len();
        let mut end = if len - start > 8192 { start + 8192 } else { len };
        while end < len && !self.as_str().is_char_boundary(end) {
            end -= 1;
        }
        let ptr = __str_ptr(self.as_str()) + start;
        (ptr as u64) | (((end - start) as u64) << 32)
    }
}

/// `a + b`: `a` with `b` added at the end.
impl Add<&str> for String {
    type Output = String;
    fn add(self, s: &str) -> String {
        let mut t = self;
        t.push_str(s);
        t
    }
}

/// `chars.collect::<String>()`
impl FromIterator<char> for String {
    fn from_iter<I: IntoIterator<Item = char>>(iter: I) -> String {
        let mut iter = iter.into_iter();
        let mut s = String::new();
        while let Some(c) = iter.next() {
            s.push(c);
        }
        s
    }
}

/// `chars.iter().collect::<String>()`: references to characters.
/// What a `String` can be extended with: characters (or references to
/// them) and text, as Rust's `Extend` impls for `String` take.
pub trait __StrPiece { fn __push_onto(self, s: &mut String); }
impl __StrPiece for char { fn __push_onto(self, s: &mut String) { s.push(self); } }
impl<'a> __StrPiece for &'a char { fn __push_onto(self, s: &mut String) { s.push(*self); } }
impl<'a> __StrPiece for &'a str { fn __push_onto(self, s: &mut String) { s.push_str(self); } }
impl __StrPiece for String { fn __push_onto(self, s: &mut String) { s.push_str(&self); } }

impl String {
    /// Adds the characters or the text `iter` gives at the end.
    pub fn extend<A: __StrPiece, I: IntoIterator<Item = A>>(&mut self, iter: I) {
        for x in iter.into_iter() { x.__push_onto(self); }
    }
}
impl<A: __StrPiece> Extend<A> for String {
    fn extend<I: IntoIterator<Item = A>>(&mut self, iter: I) {
        for x in iter.into_iter() { x.__push_onto(self); }
    }
}

impl<'a> FromIterator<&'a char> for String {
    fn from_iter<I: IntoIterator<Item = &'a char>>(iter: I) -> String {
        let mut iter = iter.into_iter();
        let mut s = String::new();
        while let Some(c) = iter.next() {
            s.push(*c);
        }
        s
    }
}

/// `words.collect::<String>()`: the pieces of text joined.
impl<'a> FromIterator<&'a str> for String {
    fn from_iter<I: IntoIterator<Item = &'a str>>(iter: I) -> String {
        let mut iter = iter.into_iter();
        let mut s = String::new();
        while let Some(t) = iter.next() {
            s.push_str(t);
        }
        s
    }
}

impl FromIterator<String> for String {
    fn from_iter<I: IntoIterator<Item = String>>(iter: I) -> String {
        let mut iter = iter.into_iter();
        let mut s = String::new();
        while let Some(t) = iter.next() {
            s.push_str(t.as_str());
        }
        s
    }
}

/// `a += b`: adds `b` at the end of `a`.
impl AddAssign<&str> for String {
    fn add_assign(&mut self, s: &str) { self.push_str(s); }
}

/// What `str`'s searches look for: a `char`, a `&str` or a `&String`
/// (`s.split(',')`, `s.find("ab")`), as in Rust. (Closures and lists of
/// `char`s aren't patterns yet.)
pub trait Pattern {
    /// The first match starting at or after byte `from`: where it starts
    /// and ends.
    fn find_in(&self, s: &str, from: usize) -> Option<(usize, usize)>;
    /// The last match ending at or before byte `end`.
    fn rfind_in(&self, s: &str, end: usize) -> Option<(usize, usize)>;
    /// How long the match starting at byte `at` is, if one does.
    fn len_at(&self, s: &str, at: usize) -> Option<usize>;
    /// How long the match ending at byte `end` is, if one does.
    fn len_before(&self, s: &str, end: usize) -> Option<usize>;
}

impl Pattern for char {
    fn find_in(&self, s: &str, from: usize) -> Option<(usize, usize)> {
        let n = __str_len(s);
        let mut i = from;
        while i < n {
            let (c, len) = text::decode(__str_ptr(s) + i);
            if c == *self { return Some((i, i + len)); }
            i += len;
        }
        None
    }
    fn rfind_in(&self, s: &str, end: usize) -> Option<(usize, usize)> {
        let mut e = end;
        while e > 0 {
            let start = text::char_start(s, e - 1);
            let (c, _) = text::decode(__str_ptr(s) + start);
            if c == *self { return Some((start, e)); }
            e = start;
        }
        None
    }
    fn len_at(&self, s: &str, at: usize) -> Option<usize> {
        if at >= __str_len(s) { return None; }
        let (c, len) = text::decode(__str_ptr(s) + at);
        if c == *self { Some(len) } else { None }
    }
    fn len_before(&self, s: &str, end: usize) -> Option<usize> {
        if end == 0 { return None; }
        let start = text::char_start(s, end - 1);
        let (c, len) = text::decode(__str_ptr(s) + start);
        if c == *self { Some(len) } else { None }
    }
}

/// A closure or function deciding for each character: `|c: char| c == ','`,
/// `char::is_numeric`.
impl<F: Fn(char) -> bool> Pattern for F {
    fn find_in(&self, s: &str, from: usize) -> Option<(usize, usize)> {
        let n = __str_len(s);
        let mut i = from;
        while i < n {
            let (c, len) = text::decode(__str_ptr(s) + i);
            if (self)(c) { return Some((i, i + len)); }
            i += len;
        }
        None
    }
    fn rfind_in(&self, s: &str, end: usize) -> Option<(usize, usize)> {
        let mut e = end;
        while e > 0 {
            let start = text::char_start(s, e - 1);
            let (c, _) = text::decode(__str_ptr(s) + start);
            if (self)(c) { return Some((start, e)); }
            e = start;
        }
        None
    }
    fn len_at(&self, s: &str, at: usize) -> Option<usize> {
        if at >= __str_len(s) { return None; }
        let (c, len) = text::decode(__str_ptr(s) + at);
        if (self)(c) { Some(len) } else { None }
    }
    fn len_before(&self, s: &str, end: usize) -> Option<usize> {
        if end == 0 { return None; }
        let start = text::char_start(s, end - 1);
        let (c, len) = text::decode(__str_ptr(s) + start);
        if (self)(c) { Some(len) } else { None }
    }
}

/// Any of these characters: `&[' ', ',']`.
impl<'b> Pattern for &'b [char] {
    fn find_in(&self, s: &str, from: usize) -> Option<(usize, usize)> {
        let n = __str_len(s);
        let mut i = from;
        while i < n {
            let (c, len) = text::decode(__str_ptr(s) + i);
            if self.contains(&c) { return Some((i, i + len)); }
            i += len;
        }
        None
    }
    fn rfind_in(&self, s: &str, end: usize) -> Option<(usize, usize)> {
        let mut e = end;
        while e > 0 {
            let start = text::char_start(s, e - 1);
            let (c, _) = text::decode(__str_ptr(s) + start);
            if self.contains(&c) { return Some((start, e)); }
            e = start;
        }
        None
    }
    fn len_at(&self, s: &str, at: usize) -> Option<usize> {
        if at >= __str_len(s) { return None; }
        let (c, len) = text::decode(__str_ptr(s) + at);
        if self.contains(&c) { Some(len) } else { None }
    }
    fn len_before(&self, s: &str, end: usize) -> Option<usize> {
        if end == 0 { return None; }
        let start = text::char_start(s, end - 1);
        let (c, len) = text::decode(__str_ptr(s) + start);
        if self.contains(&c) { Some(len) } else { None }
    }
}

/// `s.split(['.', '!'])`: an array of characters, given as a `Vec` (Rust
/// has `Pattern for [char; N]`, which Oxeon's library can't say).
impl Pattern for Vec<char> {
    fn find_in(&self, s: &str, from: usize) -> Option<(usize, usize)> {
        let n = __str_len(s);
        let mut i = from;
        while i < n {
            let (c, len) = text::decode(__str_ptr(s) + i);
            if self.contains(&c) { return Some((i, i + len)); }
            i += len;
        }
        None
    }
    fn rfind_in(&self, s: &str, end: usize) -> Option<(usize, usize)> {
        let mut e = end;
        while e > 0 {
            let start = text::char_start(s, e - 1);
            let (c, _) = text::decode(__str_ptr(s) + start);
            if self.contains(&c) { return Some((start, e)); }
            e = start;
        }
        None
    }
    fn len_at(&self, s: &str, at: usize) -> Option<usize> {
        if at >= __str_len(s) { return None; }
        let (c, len) = text::decode(__str_ptr(s) + at);
        if self.contains(&c) { Some(len) } else { None }
    }
    fn len_before(&self, s: &str, end: usize) -> Option<usize> {
        if end == 0 { return None; }
        let start = text::char_start(s, end - 1);
        let (c, len) = text::decode(__str_ptr(s) + start);
        if self.contains(&c) { Some(len) } else { None }
    }
}

impl<'a> Pattern for &'a str {
    fn find_in(&self, s: &str, from: usize) -> Option<(usize, usize)> {
        let n = __str_len(s);
        let m = __str_len(*self);
        let mut i = from;
        while i + m <= n {
            if text::same(__str_ptr(s) + i, __str_ptr(*self), m) { return Some((i, i + m)); }
            i += 1;
        }
        None
    }
    fn rfind_in(&self, s: &str, end: usize) -> Option<(usize, usize)> {
        let m = __str_len(*self);
        if m > end { return None; }
        let mut i = end - m + 1;
        while i > 0 {
            i -= 1;
            if text::same(__str_ptr(s) + i, __str_ptr(*self), m) { return Some((i, i + m)); }
        }
        None
    }
    fn len_at(&self, s: &str, at: usize) -> Option<usize> {
        let m = __str_len(*self);
        if at + m <= __str_len(s) && text::same(__str_ptr(s) + at, __str_ptr(*self), m) { Some(m) } else { None }
    }
    fn len_before(&self, s: &str, end: usize) -> Option<usize> {
        let m = __str_len(*self);
        if m <= end && text::same(__str_ptr(s) + end - m, __str_ptr(*self), m) { Some(m) } else { None }
    }
}

impl<'a> Pattern for &'a String {
    fn find_in(&self, s: &str, from: usize) -> Option<(usize, usize)> { let p: &str = self.as_str(); p.find_in(s, from) }
    fn rfind_in(&self, s: &str, end: usize) -> Option<(usize, usize)> { let p: &str = self.as_str(); p.rfind_in(s, end) }
    fn len_at(&self, s: &str, at: usize) -> Option<usize> { let p: &str = self.as_str(); p.len_at(s, at) }
    fn len_before(&self, s: &str, end: usize) -> Option<usize> { let p: &str = self.as_str(); p.len_before(s, end) }
}

/// Why bytes aren't UTF-8: how many from the start are, and how long the
/// bad sequence is (`None` when the bytes end in the middle of one).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Utf8Error { valid_up_to: usize, error_len: Option<u8> }

impl Utf8Error {
    /// How many bytes from the start are valid UTF-8.
    pub fn valid_up_to(&self) -> usize { self.valid_up_to }
    /// How long the bad sequence is, or `None` if the bytes end in one.
    pub fn error_len(&self) -> Option<usize> {
        match self.error_len { Some(n) => Some(n as usize), None => None }
    }
}

/// `std::str::from_utf8`: the bytes as text, if they're UTF-8.
pub fn __str_from_utf8(v: &[u8]) -> Result<&str, Utf8Error> {
    match text::validate(v.__addr(), v.len()) {
        None => Ok(__str_from(v.__addr(), v.len())),
        Some((valid_up_to, error_len)) => Err(Utf8Error { valid_up_to: valid_up_to, error_len: error_len }),
    }
}

/// `String::from_utf8`'s error: the bytes, and why they aren't UTF-8.
#[derive(Clone, PartialEq, Debug)]
pub struct FromUtf8Error { bytes: Vec<u8>, error: Utf8Error }

impl FromUtf8Error {
    /// The bytes that weren't UTF-8.
    pub fn into_bytes(self) -> Vec<u8> { self.bytes }
    /// Why they aren't.
    pub fn utf8_error(&self) -> Utf8Error { self.error }
}

impl str {
    /// Where the text's bytes are: a raw pointer to the first.
    pub fn as_ptr(&self) -> *const u8 { crate::__ConstPtr { __addr: __str_ptr(self) } }
    /// The number of bytes (not characters).
    pub fn len(&self) -> usize { __str_len(self) }
    /// Whether it's empty.
    pub fn is_empty(&self) -> bool { __str_len(self) == 0 }
    /// A `String` with a copy of the text.
    pub fn to_string(&self) -> String { String::from(self) }
    /// A `String` with a copy of the text.
    pub fn to_owned(&self) -> String { String::from(self) }
    /// Its characters, in order.
    pub fn chars(&self) -> text::Chars { text::Chars { s: self, i: 0, end: __str_len(self) } }
    /// Its UTF-8 bytes, in order.
    pub fn bytes(&self) -> text::Bytes { text::Bytes { s: self, i: 0, end: __str_len(self) } }
    /// The pieces between each match of `pat` (a `char`, `&str` or
    /// `&String`).
    pub fn split<P: Pattern>(&self, pat: P) -> text::Split<P> {
        text::Split { s: self, at: 0, search: 0, pat: pat, done: false, terminator: false, end: __str_len(self), rsearch: __str_len(self), back: false }
    }
    /// The pieces between each match, without an empty last one.
    pub fn split_terminator<P: Pattern>(&self, pat: P) -> text::Split<P> {
        text::Split { s: self, at: 0, search: 0, pat: pat, done: false, terminator: true, end: __str_len(self), rsearch: __str_len(self), back: false }
    }
    /// The pieces between the first `n - 1` matches, and the rest.
    pub fn splitn<P: Pattern>(&self, n: usize, pat: P) -> text::SplitN<P> {
        text::SplitN { inner: self.split(pat), left: n }
    }
    /// The text before the first match and after it, if there's one.
    pub fn split_once<P: Pattern>(&self, pat: P) -> Option<(&str, &str)> {
        let p = __str_ptr(self);
        let n = __str_len(self);
        match pat.find_in(self, 0) {
            Some((a, b)) => Some((__str_from(p, a), __str_from(p + b, n - b))),
            None => None,
        }
    }
    /// The text before the last match and after it, if there's one.
    pub fn rsplit_once<P: Pattern>(&self, pat: P) -> Option<(&str, &str)> {
        let p = __str_ptr(self);
        let n = __str_len(self);
        match pat.rfind_in(self, n) {
            Some((a, b)) => Some((__str_from(p, a), __str_from(p + b, n - b))),
            None => None,
        }
    }
    /// The text after `prefix`, if it starts with it.
    pub fn strip_prefix<P: Pattern>(&self, prefix: P) -> Option<&str> {
        match prefix.len_at(self, 0) {
            Some(m) => Some(__str_from(__str_ptr(self) + m, __str_len(self) - m)),
            None => None,
        }
    }
    /// The text before `suffix`, if it ends with it.
    pub fn strip_suffix<P: Pattern>(&self, suffix: P) -> Option<&str> {
        let n = __str_len(self);
        match suffix.len_before(self, n) {
            Some(m) => Some(__str_from(__str_ptr(self), n - m)),
            None => None,
        }
    }
    /// Without the matches at the start and end.
    pub fn trim_matches<P: Pattern>(&self, pat: P) -> &str {
        let n = __str_len(self);
        let mut a = 0;
        loop {
            match pat.len_at(self, a) {
                Some(m) if m > 0 => a += m,
                _ => break,
            }
        }
        let mut b = n;
        while b > a {
            match pat.len_before(self, b) {
                Some(m) if m > 0 && b - m >= a => b -= m,
                _ => break,
            }
        }
        __str_from(__str_ptr(self) + a, b - a)
    }
    /// Without the matches at the start.
    pub fn trim_start_matches<P: Pattern>(&self, pat: P) -> &str {
        let n = __str_len(self);
        let mut a = 0;
        loop {
            match pat.len_at(self, a) {
                Some(m) if m > 0 => a += m,
                _ => break,
            }
        }
        __str_from(__str_ptr(self) + a, n - a)
    }
    /// Without the matches at the end.
    pub fn trim_end_matches<P: Pattern>(&self, pat: P) -> &str {
        let mut b = __str_len(self);
        loop {
            match pat.len_before(self, b) {
                Some(m) if m > 0 => b -= m,
                _ => break,
            }
        }
        __str_from(__str_ptr(self), b)
    }
    /// The matches of `pat`, in order.
    pub fn matches<P: Pattern>(&self, pat: P) -> text::Matches<P> {
        text::Matches { s: self, search: 0, pat: pat }
    }
    /// The matches of `pat` and where each starts.
    pub fn match_indices<P: Pattern>(&self, pat: P) -> text::MatchIndices<P> {
        text::MatchIndices { s: self, search: 0, pat: pat }
    }
    /// Its lines: split at `'\n'` (and a `'\r'` before it), without an
    /// empty last one.
    pub fn lines(&self) -> text::Lines { text::Lines { s: self, at: 0 } }
    /// Its characters and the byte each starts at.
    pub fn char_indices(&self) -> text::CharIndices { text::CharIndices { s: self, i: 0, end: __str_len(self) } }
    /// Whether byte `index` is where a character starts (or the end).
    pub fn is_char_boundary(&self, index: usize) -> bool {
        let n = __str_len(self);
        if index == 0 || index == n { return true; }
        index < n && (text::byte(__str_ptr(self) + index) & 0xC0) != 0x80
    }
    /// Its UTF-8 bytes.
    pub fn as_bytes(&self) -> &[u8] { __slice_from(__str_ptr(self), __str_len(self)) }
    /// The text in a range of bytes, if the range is in it and on
    /// character boundaries.
    pub fn get<R: RangeBounds<usize>>(&self, range: R) -> Option<&str> {
        match range.checked_positions_in(__str_len(self)) {
            Some((a, b)) => {
                if self.is_char_boundary(a) && self.is_char_boundary(b) {
                    Some(__str_from(__str_ptr(self) + a, b - a))
                } else {
                    None
                }
            }
            None => None,
        }
    }
    /// The text in a range of bytes, which must be in it and on character
    /// boundaries. Rust leaves one that isn't undefined; here it panics, as
    /// `&s[a..b]` does.
    #[track_caller]
    pub unsafe fn get_unchecked<R: RangeBounds<usize>>(&self, range: R) -> &str {
        match self.get(range) {
            Some(s) => s,
            None => panic!("byte range is out of bounds or not on a character boundary of a string of {} bytes", __str_len(self)),
        }
    }
    /// Whether the texts are the same, ignoring ASCII letters' case.
    pub fn eq_ignore_ascii_case(&self, other: &str) -> bool {
        let n = __str_len(self);
        if n != __str_len(other) { return false; }
        let mut i = 0;
        while i < n {
            let mut a = text::byte(__str_ptr(self) + i);
            let mut b = text::byte(__str_ptr(other) + i);
            if a >= 65 && a <= 90 { a += 32; }
            if b >= 65 && b <= 90 { b += 32; }
            if a != b { return false; }
            i += 1;
        }
        true
    }
    /// The pieces between runs of whitespace, without empty ones.
    pub fn split_whitespace(&self) -> text::SplitWhitespace { text::SplitWhitespace { s: self, at: 0 } }
    /// The pieces between runs of ASCII whitespace.
    pub fn split_ascii_whitespace(&self) -> text::SplitAsciiWhitespace { text::SplitAsciiWhitespace { s: self, at: 0 } }
    /// The pieces between each match, from the end.
    pub fn rsplit<P: Pattern>(&self, pat: P) -> text::RSplit<P> {
        text::RSplit { s: self, end: __str_len(self), search: __str_len(self), pat: pat, done: false, terminator: false, first: true }
    }
    /// The pieces between each match, from the end, without an empty
    /// first one (the text after a last match).
    pub fn rsplit_terminator<P: Pattern>(&self, pat: P) -> text::RSplit<P> {
        text::RSplit { s: self, end: __str_len(self), search: __str_len(self), pat: pat, done: false, terminator: true, first: true }
    }
    /// The pieces after the last `n - 1` matches, from the end, and the rest.
    pub fn rsplitn<P: Pattern>(&self, n: usize, pat: P) -> text::RSplitN<P> {
        text::RSplitN { inner: self.rsplit(pat), left: n }
    }
    /// The pieces up to and including each match, without an empty last one.
    pub fn split_inclusive<P: Pattern>(&self, pat: P) -> text::SplitInclusive<P> {
        text::SplitInclusive { s: self, at: 0, search: 0, pat: pat }
    }
    /// The matches, from the end.
    pub fn rmatches<P: Pattern>(&self, pat: P) -> text::RMatches<P> {
        text::RMatches { s: self, end: __str_len(self), pat: pat, done: false }
    }
    /// The matches and where each starts, from the end.
    pub fn rmatch_indices<P: Pattern>(&self, pat: P) -> text::RMatchIndices<P> {
        text::RMatchIndices { inner: self.rmatches(pat) }
    }
    /// The text before byte `mid` and from it. Panics if `mid` isn't where
    /// a character starts.
    pub fn split_at(&self, mid: usize) -> (&str, &str) {
        match self.split_at_checked(mid) {
            Some(parts) => parts,
            None => self.__slice_fail(0, mid, false),
        }
    }
    /// The text before byte `mid` and from it, or `None` if `mid` isn't
    /// where a character starts (or is past the end).
    pub fn split_at_checked(&self, mid: usize) -> Option<(&str, &str)> {
        if !self.is_char_boundary(mid) { return None; }
        let p = __str_ptr(self);
        Some((__str_from(p, mid), __str_from(p + mid, __str_len(self) - mid)))
    }
    /// The text with `\t`, `\r`, `\n`, quotes and backslashes escaped, and
    /// every character outside printable ASCII as `\u{..}`.
    pub fn escape_default(&self) -> String {
        let mut out = String::new();
        for c in self.chars() { text::push_escaped(&mut out, c); }
        out
    }
    /// Where `pat` first appears (in bytes), if it does.
    pub fn find<P: Pattern>(&self, pat: P) -> Option<usize> {
        match pat.find_in(self, 0) { Some((a, _)) => Some(a), None => None }
    }
    /// Where `pat` last appears (in bytes), if it does.
    pub fn rfind<P: Pattern>(&self, pat: P) -> Option<usize> {
        match pat.rfind_in(self, __str_len(self)) { Some((a, _)) => Some(a), None => None }
    }
    /// Whether `pat` appears in it.
    pub fn contains<P: Pattern>(&self, pat: P) -> bool { pat.find_in(self, 0).is_some() }
    /// Whether it starts with `pat`.
    pub fn starts_with<P: Pattern>(&self, pat: P) -> bool { pat.len_at(self, 0).is_some() }
    /// Whether it ends with `pat`.
    pub fn ends_with<P: Pattern>(&self, pat: P) -> bool { pat.len_before(self, __str_len(self)).is_some() }
    /// `&self[begin..end]` (`..=end` when `inclusive`) out of range or off a
    /// character boundary: Rust's message for the first check that fails.
    #[track_caller]
    pub fn __slice_fail(&self, begin: usize, end: usize, inclusive: bool) -> ! {
        // (The message is made apart: this part is made again for each
        // place that slices text.)
        panic!("{}", self.__slice_error(begin, end, inclusive))
    }
    fn __slice_error(&self, begin: usize, end: usize, inclusive: bool) -> String {
        let s = self;
        let len = s.len();
        if begin > len {
            return format!("start byte index {} is out of bounds for string of length {}", begin, len);
        }
        if end > len || (inclusive && end == len) {
            return format!("end byte index {} is out of bounds for string of length {}", end, len);
        }
        let end = if inclusive { end + 1 } else { end };
        if begin > end {
            return format!("byte range starts at {} but ends at {}", begin, end);
        }
        let start = !s.is_char_boundary(begin);
        let index = if start { begin } else { end };
        let mut at = index;
        while !s.is_char_boundary(at) {
            at -= 1;
        }
        let c = s[at..].chars().next().unwrap();
        let which = if start { "start" } else { "end" };
        format!(
            "{} byte index {} is not a char boundary; it is inside {:?} (bytes {}..{} of string)",
            which, index, c, at, at + c.len_utf8()
        )
    }
    /// Whether the texts are the same (what `==` calls).
    pub fn eq_str(&self, other: &str) -> bool {
        let n = __str_len(self);
        n == __str_len(other) && text::same(__str_ptr(self), __str_ptr(other), n)
    }
    /// -1, 0 or 1, as the texts are in order, byte by byte (what `<`
    /// calls).
    pub fn cmp_str(&self, other: &str) -> i32 {
        let n = __str_len(self);
        let m = __str_len(other);
        let mut i = 0;
        while i < n && i < m {
            let a = text::byte(__str_ptr(self) + i);
            let b = text::byte(__str_ptr(other) + i);
            if a < b {
                return -1;
            }
            if a > b {
                return 1;
            }
            i += 1;
        }
        if n < m { -1 } else if n > m { 1 } else { 0 }
    }
    /// Without whitespace at the start and end.
    pub fn trim(&self) -> &str { self.trim_start().trim_end() }
    /// Without whitespace at the start.
    pub fn trim_start(&self) -> &str {
        let p = __str_ptr(self);
        let n = __str_len(self);
        let mut i = 0;
        while i < n && text::is_space(text::byte(p + i)) {
            i += 1;
        }
        __str_from(p + i, n - i)
    }
    /// Without whitespace at the end.
    pub fn trim_end(&self) -> &str {
        let p = __str_ptr(self);
        let mut n = __str_len(self);
        while n > 0 && text::is_space(text::byte(p + n - 1)) {
            n -= 1;
        }
        __str_from(p, n)
    }
    /// A copy in upper case, as Unicode maps each character (`"ß"` is
    /// `"SS"`).
    pub fn to_uppercase(&self) -> String {
        if self.bytes().all(|b| b < 128) {
            return text::map_ascii(self, true);
        }
        let mut s = String::with_capacity(__str_len(self));
        for c in self.chars() {
            for u in c.to_uppercase() {
                s.push(u);
            }
        }
        s
    }
    /// A copy in lower case, as Unicode maps each character, with a `Σ`
    /// ending a word as `ς`, as Rust's does.
    pub fn to_lowercase(&self) -> String {
        if self.bytes().all(|b| b < 128) {
            return text::map_ascii(self, false);
        }
        let chars: Vec<char> = self.chars().collect();
        let mut s = String::with_capacity(__str_len(self));
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c == 'Σ'
                && i > 0
                && chars[i - 1].is_alphabetic()
                && !(i + 1 < chars.len() && chars[i + 1].is_alphabetic())
            {
                s.push('ς');
            } else {
                for l in c.to_lowercase() {
                    s.push(l);
                }
            }
            i += 1;
        }
        s
    }
    /// A copy with `a`-`z` as `A`-`Z`.
    pub fn to_ascii_uppercase(&self) -> String { text::map_ascii(self, true) }
    /// A copy with `A`-`Z` as `a`-`z`.
    pub fn to_ascii_lowercase(&self) -> String { text::map_ascii(self, false) }
    /// The text `n` times over.
    pub fn repeat(&self, n: usize) -> String {
        let len = __str_len(self);
        let mut t = String::with_capacity(len * n);
        let from = __str_ptr(self);
        let mut i = 0;
        while i < n {
            __copy(t.vec.ptr + i * len, from, len);
            i += 1;
        }
        t.vec.len = len * n;
        t
    }
    /// A copy with every match of `from` replaced by `to`.
    pub fn replace<P: Pattern>(&self, from: P, to: &str) -> String { self.replace_first_n(from, to, usize::MAX) }
    /// A copy with the first `count` matches of `from` replaced by `to`.
    pub fn replacen<P: Pattern>(&self, from: P, to: &str, count: usize) -> String { self.replace_first_n(from, to, count) }
    fn replace_first_n<P: Pattern>(&self, from: P, to: &str, count: usize) -> String {
        let p = __str_ptr(self);
        let n = __str_len(self);
        let mut t = String::with_capacity(n);
        let mut at = 0;
        let mut search = 0;
        let mut done = 0;
        while done < count && search <= n {
            match from.find_in(self, search) {
                Some((a, b)) => {
                    t.push_str(__str_from(p + at, a - at));
                    t.push_str(to);
                    at = b;
                    search = if a == b { b + text::char_len_at(self, b) } else { b };
                    done += 1;
                }
                None => break,
            }
        }
        t.push_str(__str_from(p + at, n - at));
        t
    }
    /// The text as a number (or `true`/`false`): `"42".parse::<i32>()`.
    pub fn parse<F: FromStr>(&self) -> Result<F, F::Err> { F::from_str(self) }
}

/// A byte as ASCII, as Rust's `u8` methods see it.
impl u8 {
    /// Whether it's ASCII (below 128).
    pub fn is_ascii(&self) -> bool { *self < 128 }
    /// Whether it's `b'0'`-`b'9'`.
    pub fn is_ascii_digit(&self) -> bool { *self >= 48 && *self <= 57 }
    /// Whether it's `b'A'`-`b'Z'`.
    pub fn is_ascii_uppercase(&self) -> bool { *self >= 65 && *self <= 90 }
    /// Whether it's `b'a'`-`b'z'`.
    pub fn is_ascii_lowercase(&self) -> bool { *self >= 97 && *self <= 122 }
    /// Whether it's an ASCII letter.
    pub fn is_ascii_alphabetic(&self) -> bool { self.is_ascii_uppercase() || self.is_ascii_lowercase() }
    /// Whether it's an ASCII letter or digit.
    pub fn is_ascii_alphanumeric(&self) -> bool { self.is_ascii_alphabetic() || self.is_ascii_digit() }
    /// Whether it's `0`-`9`, `a`-`f` or `A`-`F`.
    pub fn is_ascii_hexdigit(&self) -> bool {
        self.is_ascii_digit() || (*self >= 97 && *self <= 102) || (*self >= 65 && *self <= 70)
    }
    /// Whether it's a space, tab, newline, form feed or carriage return.
    pub fn is_ascii_whitespace(&self) -> bool {
        *self == 32 || *self == 9 || *self == 10 || *self == 12 || *self == 13
    }
    /// Whether it's ASCII punctuation (`!`, `.`, `{`, ...).
    pub fn is_ascii_punctuation(&self) -> bool {
        let c = *self;
        (c >= 33 && c <= 47) || (c >= 58 && c <= 64) || (c >= 91 && c <= 96) || (c >= 123 && c <= 126)
    }
    /// Whether it's printed ASCII other than the space (`!` to `~`).
    pub fn is_ascii_graphic(&self) -> bool { *self >= 33 && *self <= 126 }
    /// Whether it's an ASCII control character.
    pub fn is_ascii_control(&self) -> bool { *self < 32 || *self == 127 }
    /// `b'a'`-`b'z'` as `b'A'`-`b'Z'`; anything else as it is.
    pub fn to_ascii_uppercase(&self) -> u8 {
        if self.is_ascii_lowercase() { *self - 32 } else { *self }
    }
    /// `b'A'`-`b'Z'` as `b'a'`-`b'z'`; anything else as it is.
    pub fn to_ascii_lowercase(&self) -> u8 {
        if self.is_ascii_uppercase() { *self + 32 } else { *self }
    }
    /// Makes it uppercase, if it's an ASCII letter.
    pub fn make_ascii_uppercase(&mut self) { *self = self.to_ascii_uppercase(); }
    /// Makes it lowercase, if it's an ASCII letter.
    pub fn make_ascii_lowercase(&mut self) { *self = self.to_ascii_lowercase(); }
    /// Whether the two are the same byte but for ASCII case.
    pub fn eq_ignore_ascii_case(&self, other: &u8) -> bool {
        self.to_ascii_lowercase() == other.to_ascii_lowercase()
    }
}

/// A code point of a Unicode table (`alloc/unicode.gen.ox`) at `i`: four
/// characters of six bits each, low first.
fn __uni_at(t: &[u8], i: usize) -> u32 {
    let mut c: u32 = 0;
    let mut k: usize = 0;
    while k < 4 {
        let b = t[i + k] as u32;
        let v = if b <= 0x5b { b - 0x23 } else { b - 0x5d + 57 };
        c = c | (v << ((6 * k) as u32));
        k += 1;
    }
    c
}

/// Whether `c` is in a Unicode table of ranges (first, last).
fn __uni_in(t: &[u8], c: u32) -> bool {
    let mut lo: usize = 0;
    let mut hi: usize = t.len() / 8;
    while lo < hi {
        let mid = (lo + hi) / 2;
        if c < __uni_at(t, mid * 8) {
            hi = mid;
        } else if c > __uni_at(t, mid * 8 + 4) {
            lo = mid + 1;
        } else {
            return true;
        }
    }
    false
}

/// Where `c`'s entry is in a Unicode case mapping whose entries are
/// `width` code points (the first, what's mapped).
fn __uni_find(t: &[u8], width: usize, c: u32) -> Option<usize> {
    let size = width * 4;
    let mut lo: usize = 0;
    let mut hi: usize = t.len() / size;
    while lo < hi {
        let mid = (lo + hi) / 2;
        let at = __uni_at(t, mid * size);
        if c < at {
            hi = mid;
        } else if c > at {
            lo = mid + 1;
        } else {
            return Some(mid * size);
        }
    }
    None
}

/// `c` in upper (or lower) case: up to three characters, and how many.
fn __uni_case(c: char, upper: bool) -> ([char; 3], usize) {
    let u = c as u32;
    if u < 128 {
        let m = if upper { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() };
        return ([m, '\0', '\0'], 1);
    }
    let (one, more) = if upper {
        (__UNI_TO_UPPER, __UNI_TO_UPPER_MORE)
    } else {
        (__UNI_TO_LOWER, __UNI_TO_LOWER_MORE)
    };
    if let Some(at) = __uni_find(one, 2, u) {
        let m = char::from_u32(__uni_at(one, at + 4)).unwrap_or(c);
        return ([m, '\0', '\0'], 1);
    }
    if let Some(at) = __uni_find(more, 4, u) {
        let mut out = ['\0', '\0', '\0'];
        let mut n: usize = 0;
        while n < 3 {
            let m = __uni_at(more, at + 4 + n * 4);
            if m == 0 {
                break;
            }
            out[n] = char::from_u32(m).unwrap_or(c);
            n += 1;
        }
        return (out, n);
    }
    ([c, '\0', '\0'], 1)
}

impl char {
    /// Whether it's `'0'`-`'9'`.
    pub fn is_ascii_digit(&self) -> bool { *self >= '0' && *self <= '9' }
    /// Whether it's `'a'`-`'z'` or `'A'`-`'Z'`.
    pub fn is_ascii_alphabetic(&self) -> bool { self.is_ascii_lowercase() || self.is_ascii_uppercase() }
    /// Whether it's an ASCII letter or digit.
    pub fn is_ascii_alphanumeric(&self) -> bool { self.is_ascii_alphabetic() || self.is_ascii_digit() }
    /// Whether it's `'A'`-`'Z'`.
    pub fn is_ascii_uppercase(&self) -> bool { *self >= 'A' && *self <= 'Z' }
    /// Whether it's `'a'`-`'z'`.
    pub fn is_ascii_lowercase(&self) -> bool { *self >= 'a' && *self <= 'z' }
    /// Whether it's a space, tab, newline, form feed or carriage return.
    pub fn is_ascii_whitespace(&self) -> bool {
        *self == ' ' || *self == '\t' || *self == '\n' || *self == '\r' || *self as u32 == 12
    }
    /// Whether it's ASCII punctuation (`!`, `.`, `{`, ...).
    pub fn is_ascii_punctuation(&self) -> bool {
        let c = *self as u32;
        (c >= 33 && c <= 47) || (c >= 58 && c <= 64) || (c >= 91 && c <= 96) || (c >= 123 && c <= 126)
    }
    /// Whether it's ASCII (below 128).
    pub fn is_ascii(&self) -> bool { (*self as u32) < 128 }
    /// Whether it's a letter (Unicode's `Alphabetic`: `'é'`, `'ж'`, `'中'`).
    pub fn is_alphabetic(self) -> bool {
        let c = self as u32;
        if c < 128 { self.is_ascii_alphabetic() } else { __uni_in(__UNI_ALPHABETIC, c) }
    }
    /// Whether it's a number (Unicode's `N` categories: `'7'`, `'٣'`, `'½'`).
    pub fn is_numeric(self) -> bool {
        let c = self as u32;
        if c < 128 { self.is_ascii_digit() } else { __uni_in(__UNI_NUMERIC, c) }
    }
    /// Whether it's a letter or a number.
    pub fn is_alphanumeric(self) -> bool { self.is_alphabetic() || self.is_numeric() }
    /// Whether it's whitespace (Unicode's `White_Space`).
    pub fn is_whitespace(self) -> bool {
        let c = self as u32;
        if c < 128 { self.is_ascii_whitespace() || c == 11 } else { __uni_in(__UNI_WHITESPACE, c) }
    }
    /// Whether it's uppercase (Unicode's `Uppercase`).
    pub fn is_uppercase(self) -> bool {
        let c = self as u32;
        if c < 128 { self.is_ascii_uppercase() } else { __uni_in(__UNI_UPPERCASE, c) }
    }
    /// Whether it's lowercase (Unicode's `Lowercase`).
    pub fn is_lowercase(self) -> bool {
        let c = self as u32;
        if c < 128 { self.is_ascii_lowercase() } else { __uni_in(__UNI_LOWERCASE, c) }
    }
    /// Whether it's a control character (`'\n'`, `'\u{7f}'`, ...).
    pub fn is_control(self) -> bool {
        let c = self as u32;
        c < 32 || (c >= 127 && c < 160)
    }
    /// It in upper case: one character, or more (`'ß'` is `"SS"`).
    pub fn to_uppercase(self) -> text::ToUppercase {
        let (chars, n) = __uni_case(self, true);
        text::ToUppercase { chars: chars, i: 0, n: n }
    }
    /// It in lower case: one character, or more (`'İ'` is `"i̇"`).
    pub fn to_lowercase(self) -> text::ToLowercase {
        let (chars, n) = __uni_case(self, false);
        text::ToLowercase { chars: chars, i: 0, n: n }
    }
    /// `'a'`-`'z'` as `'A'`-`'Z'`; anything else as it is.
    pub fn to_ascii_uppercase(&self) -> char {
        if self.is_ascii_lowercase() { (*self as u32 - 32) as char } else { *self }
    }
    /// `'A'`-`'Z'` as `'a'`-`'z'`; anything else as it is.
    pub fn to_ascii_lowercase(&self) -> char {
        if self.is_ascii_uppercase() { (*self as u32 + 32) as char } else { *self }
    }
    /// Its value as a digit in base `radix` (2 to 36): `'7'` is 7, `'f'` 15.
    pub fn to_digit(self, radix: u32) -> Option<u32> {
        let c = self as u32;
        let d = if c >= 48 && c <= 57 {
            c - 48
        } else if c >= 97 && c <= 122 {
            c - 87
        } else if c >= 65 && c <= 90 {
            c - 55
        } else {
            return None;
        };
        if d < radix { Some(d) } else { None }
    }
    /// How many bytes it takes in UTF-8.
    pub fn len_utf8(self) -> usize {
        let c = self as u32;
        if c < 0x80 { 1 } else if c < 0x800 { 2 } else if c < 0x10000 { 3 } else { 4 }
    }
    /// The digit for `num` in base `radix`: 7 is `'7'`, 15 is `'f'`.
    pub fn from_digit(num: u32, radix: u32) -> Option<char> {
        if num >= radix || radix > 36 {
            None
        } else if num < 10 {
            Some((48 + num) as char)
        } else {
            Some((87 + num) as char)
        }
    }
    /// The character with this code, if there is one.
    pub fn from_u32(i: u32) -> Option<char> {
        if i > 0x10FFFF || (i >= 0xD800 && i <= 0xDFFF) { None } else { Some(i as char) }
    }
}

/// Types that `str::parse` makes from text.
pub trait FromStr {
    type Err;
    fn from_str(s: &str) -> Result<Self, Self::Err>;
}

/// Why text isn't a number: empty, a character that isn't a digit, or too
/// big or small for the type (its `kind()`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ParseIntError { kind: IntErrorKind }

impl ParseIntError {
    /// What was wrong.
    pub fn kind(&self) -> &IntErrorKind { &self.kind }
}

/// Why text isn't a number with a point: empty, or not one.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ParseFloatError { kind: FloatErrorKind }

/// Whether a `ParseFloatError` is for empty text (its `Display`).
pub fn __float_error_empty(e: &ParseFloatError) -> bool { e.kind == FloatErrorKind::Empty }

/// What was wrong with a number with a point.
#[derive(Clone, Copy, PartialEq, Debug)]
enum FloatErrorKind { Empty, Invalid }

impl FromStr for f64 {
    type Err = ParseFloatError;
    fn from_str(s: &str) -> Result<f64, ParseFloatError> {
        let p = __str_ptr(s);
        let n = __str_len(s);
        if n == 0 {
            return Err(ParseFloatError { kind: FloatErrorKind::Empty });
        }
        let mut i = 0;
        let mut neg = false;
        let first = text::byte(p);
        if first == 43 || first == 45 {
            neg = first == 45;
            i = 1;
        }
        let rest = __str_from(p + i, n - i).to_ascii_lowercase();
        if rest.eq_str("inf") || rest.eq_str("infinity") {
            return Ok(if neg { -1.0 / 0.0 } else { 1.0 / 0.0 });
        }
        if rest.eq_str("nan") {
            return Ok(0.0 / 0.0);
        }
        // The digits as a whole number (the first 19), and where the point
        // goes.
        let mut digits: u64 = 0;
        let mut count = 0;
        let mut scale: i32 = 0;
        let mut seen_digit = false;
        let mut seen_point = false;
        while i < n {
            let b = text::byte(p + i);
            if b >= 48 && b <= 57 {
                seen_digit = true;
                if count < 19 {
                    digits = digits * 10 + (b - 48) as u64;
                    count += 1;
                    if seen_point {
                        scale -= 1;
                    }
                } else if !seen_point {
                    scale += 1;
                }
            } else if b == 46 && !seen_point {
                seen_point = true;
            } else {
                break;
            }
            i += 1;
        }
        if !seen_digit {
            return Err(ParseFloatError { kind: FloatErrorKind::Invalid });
        }
        if i < n {
            let e = text::byte(p + i);
            if e != 101 && e != 69 {
                return Err(ParseFloatError { kind: FloatErrorKind::Invalid });
            }
            match __str_from(p + i + 1, n - i - 1).parse::<i32>() {
                Ok(x) => scale += x,
                Err(_) => return Err(ParseFloatError { kind: FloatErrorKind::Invalid }),
            }
        }
        let mut v = digits as f64;
        let mut k = if scale < 0 { -scale } else { scale };
        while k > 0 {
            let step = if k > 22 { 22 } else { k };
            let mut pow = 1.0;
            let mut j = 0;
            while j < step {
                pow = pow * 10.0;
                j += 1;
            }
            v = if scale < 0 { v / pow } else { v * pow };
            k -= step;
        }
        Ok(if neg { -v } else { v })
    }
}

impl FromStr for f32 {
    type Err = ParseFloatError;
    fn from_str(s: &str) -> Result<f32, ParseFloatError> {
        match f64::from_str(s) {
            Ok(v) => Ok(v as f32),
            Err(e) => Err(e),
        }
    }
}

/// Why text isn't `true` or `false`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ParseBoolError {}

impl FromStr for bool {
    type Err = ParseBoolError;
    fn from_str(s: &str) -> Result<bool, ParseBoolError> {
        if s.eq_str("true") {
            Ok(true)
        } else if s.eq_str("false") {
            Ok(false)
        } else {
            Err(ParseBoolError {})
        }
    }
}

pub mod text {
    use super::*;

    /// The byte at `addr`.
    pub fn byte(addr: usize) -> u8 { __read(addr) }

    /// Whether the `n` bytes at `a` and at `b` are the same.
    pub fn same(a: usize, b: usize, n: usize) -> bool {
        let mut i = 0;
        while i < n {
            if byte(a + i) != byte(b + i) {
                return false;
            }
            i += 1;
        }
        true
    }

    /// Where the character holding byte `i` of `s` starts.
    pub fn char_start(s: &str, i: usize) -> usize {
        let p = __str_ptr(s);
        let mut at = i;
        while at > 0 && (byte(p + at) & 0xC0) == 0x80 { at -= 1; }
        at
    }

    /// How many bytes the character at byte `i` has (1 at the end, so a
    /// search moves past it).
    pub fn char_len_at(s: &str, i: usize) -> usize {
        if i >= __str_len(s) { return 1; }
        let (_, len) = decode(__str_ptr(s) + i);
        len
    }

    /// Where `n` bytes at `p` stop being UTF-8, as Rust checks it: how many
    /// are valid, and how long the bad sequence is (`None` if they end in
    /// the middle of one). `None` if they're all valid.
    pub fn validate(p: usize, n: usize) -> Option<(usize, Option<u8>)> {
        let mut i = 0;
        while i < n {
            let b0 = __read::<u8>(p + i);
            if b0 < 0x80 {
                // ASCII: 32 bytes at a time while they all are, then
                // eight at a time, up to the next byte that isn't.
                i += 1;
                while i + 32 <= n {
                    let w = __read::<u64>(p + i) | __read::<u64>(p + i + 8) | __read::<u64>(p + i + 16) | __read::<u64>(p + i + 24);
                    if (w & 0x8080808080808080) != 0 {
                        break;
                    }
                    i += 32;
                }
                while i + 8 <= n {
                    let high = __read::<u64>(p + i) & 0x8080808080808080;
                    if high != 0 {
                        i += (__ctz(high) >> 3) as usize;
                        break;
                    }
                    i += 8;
                }
                continue;
            }
            // A whole sequence, read at once (in little-endian order, the
            // first byte lowest), when four bytes are there: one that's
            // valid goes on, and one that isn't is told apart below.
            if i + 4 <= n {
                let w = __read::<u32>(p + i);
                if (w & 0xC0E0) == 0x80C0 && b0 >= 0xC2 {
                    i += 2;
                    continue;
                }
                if (w & 0xC0C0F0) == 0x8080E0 {
                    let c = ((w & 0x0F) << 12) | (((w >> 8) & 0x3F) << 6) | ((w >> 16) & 0x3F);
                    if c >= 0x800 && (c < 0xD800 || c > 0xDFFF) {
                        i += 3;
                        continue;
                    }
                }
                if (w & 0xC0C0C0F8) == 0x808080F0 {
                    let c = ((w & 0x07) << 18) | (((w >> 8) & 0x3F) << 12) | (((w >> 16) & 0x3F) << 6) | ((w >> 24) & 0x3F);
                    if c >= 0x10000 && c <= 0x10FFFF {
                        i += 4;
                        continue;
                    }
                }
            }
            // Near the end, or not valid: a byte at a time.
            match sequence_at(p, i, n) {
                Ok(width) => i += width,
                Err(bad) => return Some(bad),
            }
        }
        None
    }

    /// The sequence that starts at `p + i` (of `n` bytes): its length, or
    /// how many bytes are valid and how long the bad sequence is.
    fn sequence_at(p: usize, i: usize, n: usize) -> Result<usize, (usize, Option<u8>)> {
        let b0 = __read::<u8>(p + i);
        let width = if b0 >= 0xC2 && b0 <= 0xDF { 2 } else if b0 >= 0xE0 && b0 <= 0xEF { 3 } else if b0 >= 0xF0 && b0 <= 0xF4 { 4 } else { 0 };
        if width == 0 { return Err((i, Some(1))); }
        if i + 1 >= n { return Err((i, None)); }
        let b1 = byte(p + i + 1);
        let (lo, hi) = if b0 == 0xE0 { (0xA0, 0xBF) } else if b0 == 0xED { (0x80, 0x9F) } else if b0 == 0xF0 { (0x90, 0xBF) } else if b0 == 0xF4 { (0x80, 0x8F) } else { (0x80, 0xBF) };
        if b1 < lo || b1 > hi { return Err((i, Some(1))); }
        if width == 2 { return Ok(2); }
        if i + 2 >= n { return Err((i, None)); }
        if (byte(p + i + 2) & 0xC0) != 0x80 { return Err((i, Some(2))); }
        if width == 3 { return Ok(3); }
        if i + 3 >= n { return Err((i, None)); }
        if (byte(p + i + 3) & 0xC0) != 0x80 { return Err((i, Some(3))); }
        Ok(4)
    }

    /// Whether a byte is ASCII whitespace (as `char::is_whitespace` is for
    /// those).
    pub fn is_space(b: u8) -> bool { b == 32 || (b >= 9 && b <= 13) }

    /// The character whose UTF-8 bytes start at `addr`, and how many bytes
    /// it has.
    pub fn decode(addr: usize) -> (char, usize) {
        let b0 = byte(addr) as u32;
        if b0 < 0x80 {
            return (b0 as char, 1);
        }
        if b0 < 0xE0 {
            let c = ((b0 & 0x1F) << 6) | (byte(addr + 1) as u32 & 0x3F);
            return (c as char, 2);
        }
        if b0 < 0xF0 {
            let c = ((b0 & 0x0F) << 12) | ((byte(addr + 1) as u32 & 0x3F) << 6) | (byte(addr + 2) as u32 & 0x3F);
            return (c as char, 3);
        }
        let c = ((b0 & 0x07) << 18)
            | ((byte(addr + 1) as u32 & 0x3F) << 12)
            | ((byte(addr + 2) as u32 & 0x3F) << 6)
            | (byte(addr + 3) as u32 & 0x3F);
        (c as char, 4)
    }

    /// A copy of `s` with ASCII letters in upper (or lower) case.
    pub fn map_ascii(s: &str, upper: bool) -> String {
        let p = __str_ptr(s);
        let n = __str_len(s);
        let mut t = String::with_capacity(n);
        let mut i = 0;
        while i < n {
            let b = byte(p + i);
            let b = if upper && b >= 97 && b <= 122 {
                b - 32
            } else if !upper && b >= 65 && b <= 90 {
                b + 32
            } else {
                b
            };
            t.vec.push(b);
            i += 1;
        }
        t
    }

    /// The characters of a `&str`: `s.chars()`.
    pub struct Chars<'a> { pub s: &'a str, pub i: usize, pub end: usize }
    impl<'a> Chars<'a> {
        /// The text not yet given.
        pub fn as_str(&self) -> &'a str { __str_from(__str_ptr(self.s) + self.i, self.end - self.i) }
    }

    /// `c.to_uppercase()`: the characters `c` is in upper case.
    pub struct ToUppercase { pub chars: [char; 3], pub i: usize, pub n: usize }
    /// `c.to_lowercase()`: the characters `c` is in lower case.
    pub struct ToLowercase { pub chars: [char; 3], pub i: usize, pub n: usize }
    impl Iterator for ToUppercase {
        type Item = char;
        fn next(&mut self) -> Option<char> {
            if self.i < self.n { let c = self.chars[self.i]; self.i += 1; Some(c) } else { None }
        }
    }
    impl DoubleEndedIterator for ToUppercase {
        type Item = char;
        fn next_back(&mut self) -> Option<char> {
            if self.i < self.n { self.n -= 1; Some(self.chars[self.n]) } else { None }
        }
    }
    impl ExactSizeIterator for ToUppercase {
        fn len(&self) -> usize { self.n - self.i }
    }
    impl Iterator for ToLowercase {
        type Item = char;
        fn next(&mut self) -> Option<char> {
            if self.i < self.n { let c = self.chars[self.i]; self.i += 1; Some(c) } else { None }
        }
    }
    impl DoubleEndedIterator for ToLowercase {
        type Item = char;
        fn next_back(&mut self) -> Option<char> {
            if self.i < self.n { self.n -= 1; Some(self.chars[self.n]) } else { None }
        }
    }
    impl ExactSizeIterator for ToLowercase {
        fn len(&self) -> usize { self.n - self.i }
    }
    impl crate::std::fmt::Display for ToUppercase {
        fn fmt(&self, f: &mut crate::std::fmt::Formatter) -> crate::std::fmt::Result {
            let mut k = self.i;
            while k < self.n {
                write!(f, "{}", self.chars[k])?;
                k += 1;
            }
            Ok(())
        }
    }
    impl crate::std::fmt::Display for ToLowercase {
        fn fmt(&self, f: &mut crate::std::fmt::Formatter) -> crate::std::fmt::Result {
            let mut k = self.i;
            while k < self.n {
                write!(f, "{}", self.chars[k])?;
                k += 1;
            }
            Ok(())
        }
    }
    impl<'a> Iterator for Chars<'a> {
        type Item = char;
        fn next(&mut self) -> Option<char> {
            if self.i >= self.end {
                return None;
            }
            let (c, n) = decode(__str_ptr(self.s) + self.i);
            self.i += n;
            Some(c)
        }
    }
    impl<'a> DoubleEndedIterator for Chars<'a> {
        type Item = char;
        fn next_back(&mut self) -> Option<char> {
            if self.i >= self.end {
                return None;
            }
            // Back over continuation bytes (`0b10xxxxxx`) to the start of
            // the last character.
            let base = __str_ptr(self.s);
            let mut at = self.end - 1;
            while at > self.i && (byte(base + at) & 0xC0) == 0x80 {
                at -= 1;
            }
            let (c, _) = decode(base + at);
            self.end = at;
            Some(c)
        }
    }

    /// The bytes of a `&str`: `s.bytes()`.
    pub struct Bytes<'a> { pub s: &'a str, pub i: usize, pub end: usize }
    impl<'a> Iterator for Bytes<'a> {
        type Item = u8;
        fn next(&mut self) -> Option<u8> {
            if self.i >= self.end {
                return None;
            }
            let b = byte(__str_ptr(self.s) + self.i);
            self.i += 1;
            Some(b)
        }
    }
    impl<'a> ExactSizeIterator for Bytes<'a> {
        fn len(&self) -> usize { self.end - self.i }
    }
    impl<'a> DoubleEndedIterator for Bytes<'a> {
        type Item = u8;
        fn next_back(&mut self) -> Option<u8> {
            if self.i >= self.end {
                return None;
            }
            self.end -= 1;
            Some(byte(__str_ptr(self.s) + self.end))
        }
    }

    /// The pieces of a `&str` between matches: `s.split(',')`.
    pub struct Split<'a, P> {
        pub s: &'a str,
        /// Where the next piece starts, and where to look for the next match.
        pub at: usize,
        pub search: usize,
        pub pat: P,
        pub done: bool,
        /// `split_terminator`: no empty last piece.
        pub terminator: bool,
        /// Where the pieces not taken from the back yet end, and where to
        /// look back from (`next_back`).
        pub end: usize,
        pub rsearch: usize,
        /// Whether a piece was taken from the back.
        pub back: bool,
    }
    impl<'a, P: Pattern> Iterator for Split<'a, P> {
        type Item = &'a str;
        fn next(&mut self) -> Option<&'a str> {
            if self.done {
                return None;
            }
            let p = __str_ptr(self.s);
            let n = self.end;
            if self.search <= n {
                match self.pat.find_in(self.s, self.search) {
                    Some((a, b)) if b <= n => {
                        let piece = __str_from(p + self.at, a - self.at);
                        self.at = b;
                        self.search = if a == b { b + char_len_at(self.s, b) } else { b };
                        return Some(piece);
                    }
                    _ => {}
                }
            }
            self.done = true;
            if self.terminator && self.at == n && !self.back {
                return None;
            }
            Some(__str_from(p + self.at, n - self.at))
        }
    }
    impl<'a, P: Pattern> DoubleEndedIterator for Split<'a, P> {
        type Item = &'a str;
        fn next_back(&mut self) -> Option<&'a str> {
            if self.done {
                return None;
            }
            let p = __str_ptr(self.s);
            // `split_terminator`: an empty piece after a last match isn't one.
            if !self.back {
                self.back = true;
                if self.terminator && self.end > self.at
                    && let Some(len) = self.pat.len_before(self.s, self.end)
                    && len > 0
                {
                    self.end -= len;
                    self.rsearch = self.end;
                    if self.end < self.at {
                        self.done = true;
                        return None;
                    }
                    return self.next_back_from(p);
                }
            }
            self.next_back_from(p)
        }
    }
    impl<'a, P: Pattern> Split<'a, P> {
        fn next_back_from(&mut self, p: usize) -> Option<&'a str> {
            if self.rsearch != usize::MAX
                && let Some((a, b)) = self.pat.rfind_in(self.s, self.rsearch)
                && a >= self.at
                && !(a == b && a == self.at)
            {
                let piece = __str_from(p + b, self.end - b);
                self.end = a;
                self.rsearch = if a == b {
                    if a == 0 { usize::MAX } else { char_start(self.s, a - 1) }
                } else {
                    a
                };
                return Some(piece);
            }
            self.done = true;
            Some(__str_from(p + self.at, self.end - self.at))
        }
    }

    /// At most `n` pieces: `s.splitn(2, '=')`.
    pub struct SplitN<'a, P> { pub inner: Split<'a, P>, pub left: usize }
    impl<'a, P: Pattern> Iterator for SplitN<'a, P> {
        type Item = &'a str;
        fn next(&mut self) -> Option<&'a str> {
            if self.left == 0 {
                return None;
            }
            self.left -= 1;
            if self.left == 0 {
                if self.inner.done {
                    return None;
                }
                self.inner.done = true;
                let p = __str_ptr(self.inner.s);
                let n = self.inner.end;
                return Some(__str_from(p + self.inner.at, n - self.inner.at));
            }
            self.inner.next()
        }
    }

    /// The matches in a `&str`: `s.matches('a')`.
    pub struct Matches<'a, P> { pub s: &'a str, pub search: usize, pub pat: P }
    impl<'a, P: Pattern> Iterator for Matches<'a, P> {
        type Item = &'a str;
        fn next(&mut self) -> Option<&'a str> {
            if self.search > __str_len(self.s) {
                return None;
            }
            match self.pat.find_in(self.s, self.search) {
                Some((a, b)) => {
                    self.search = if a == b { b + char_len_at(self.s, b) } else { b };
                    Some(__str_from(__str_ptr(self.s) + a, b - a))
                }
                None => {
                    self.search = __str_len(self.s) + 1;
                    None
                }
            }
        }
    }

    /// The matches in a `&str` and where each starts: `s.match_indices(',')`.
    pub struct MatchIndices<'a, P> { pub s: &'a str, pub search: usize, pub pat: P }
    impl<'a, P: Pattern> Iterator for MatchIndices<'a, P> {
        type Item = (usize, &'a str);
        fn next(&mut self) -> Option<(usize, &'a str)> {
            if self.search > __str_len(self.s) {
                return None;
            }
            match self.pat.find_in(self.s, self.search) {
                Some((a, b)) => {
                    self.search = if a == b { b + char_len_at(self.s, b) } else { b };
                    Some((a, __str_from(__str_ptr(self.s) + a, b - a)))
                }
                None => {
                    self.search = __str_len(self.s) + 1;
                    None
                }
            }
        }
    }

    /// The lines of a `&str`: `s.lines()`.
    pub struct Lines<'a> { pub s: &'a str, pub at: usize }
    impl<'a> Iterator for Lines<'a> {
        type Item = &'a str;
        fn next(&mut self) -> Option<&'a str> {
            let p = __str_ptr(self.s);
            let n = __str_len(self.s);
            if self.at >= n {
                return None;
            }
            let start = self.at;
            let mut i = start;
            while i < n && byte(p + i) != 10 { i += 1; }
            self.at = i + 1;
            let mut end = i;
            if end > start && byte(p + end - 1) == 13 { end -= 1; }
            Some(__str_from(p + start, end - start))
        }
    }

    /// The characters of a `&str` and where each starts: `s.char_indices()`.
    pub struct CharIndices<'a> { pub s: &'a str, pub i: usize, pub end: usize }
    impl<'a> Iterator for CharIndices<'a> {
        type Item = (usize, char);
        fn next(&mut self) -> Option<(usize, char)> {
            if self.i >= self.end {
                return None;
            }
            let at = self.i;
            let (c, n) = decode(__str_ptr(self.s) + at);
            self.i += n;
            Some((at, c))
        }
    }
    impl<'a> DoubleEndedIterator for CharIndices<'a> {
        type Item = (usize, char);
        fn next_back(&mut self) -> Option<(usize, char)> {
            if self.i >= self.end {
                return None;
            }
            let at = char_start(self.s, self.end - 1);
            let (c, _) = decode(__str_ptr(self.s) + at);
            self.end = at;
            Some((at, c))
        }
    }

    /// `c` as `escape_default` writes it.
    pub fn push_escaped(out: &mut String, c: char) {
        match c {
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\\' | '\'' | '"' => { out.push('\\'); out.push(c); }
            ' '..='~' => out.push(c),
            _ => {
                out.push_str("\\u{");
                out.push_str(&format!("{:x}", c as u32));
                out.push('}');
            }
        }
    }

    /// The pieces of a `&str` between matches, from the end: `s.rsplit(',')`.
    pub struct RSplit<'a, P> {
        pub s: &'a str,
        /// Where the next piece ends, and where to look back from.
        pub end: usize,
        pub search: usize,
        pub pat: P,
        pub done: bool,
        /// `rsplit_terminator`: no empty first piece.
        pub terminator: bool,
        pub first: bool,
    }
    impl<'a, P: Pattern> Iterator for RSplit<'a, P> {
        type Item = &'a str;
        fn next(&mut self) -> Option<&'a str> {
            loop {
                if self.done {
                    return None;
                }
                let p = __str_ptr(self.s);
                let first = self.first;
                self.first = false;
                let found = if self.search == usize::MAX { None } else { self.pat.rfind_in(self.s, self.search) };
                let piece = match found {
                    Some((a, b)) => {
                        let piece = __str_from(p + b, self.end - b);
                        self.end = a;
                        self.search = if a == b {
                            if a == 0 { usize::MAX } else { char_start(self.s, a - 1) }
                        } else {
                            a
                        };
                        piece
                    }
                    None => {
                        self.done = true;
                        __str_from(p, self.end)
                    }
                };
                if self.terminator && first && __str_len(piece) == 0 {
                    continue;
                }
                return Some(piece);
            }
        }
    }

    /// At most `n` pieces, from the end: `s.rsplitn(2, '.')`.
    pub struct RSplitN<'a, P> { pub inner: RSplit<'a, P>, pub left: usize }
    impl<'a, P: Pattern> Iterator for RSplitN<'a, P> {
        type Item = &'a str;
        fn next(&mut self) -> Option<&'a str> {
            if self.left == 0 {
                return None;
            }
            self.left -= 1;
            if self.left == 0 {
                if self.inner.done {
                    return None;
                }
                self.inner.done = true;
                return Some(__str_from(__str_ptr(self.inner.s), self.inner.end));
            }
            self.inner.next()
        }
    }

    /// The pieces of a `&str` up to and including each match:
    /// `s.split_inclusive('\n')`.
    pub struct SplitInclusive<'a, P> { pub s: &'a str, pub at: usize, pub search: usize, pub pat: P }
    impl<'a, P: Pattern> Iterator for SplitInclusive<'a, P> {
        type Item = &'a str;
        fn next(&mut self) -> Option<&'a str> {
            let p = __str_ptr(self.s);
            let n = __str_len(self.s);
            if self.at >= n {
                return None;
            }
            if self.search <= n
                && let Some((a, b)) = self.pat.find_in(self.s, self.search)
            {
                let start = self.at;
                self.search = if a == b { b + char_len_at(self.s, b) } else { b };
                if b > start || a != b {
                    self.at = b;
                    return Some(__str_from(p + start, b - start));
                }
            }
            let start = self.at;
            self.at = n;
            Some(__str_from(p + start, n - start))
        }
    }

    /// The matches in a `&str`, from the end: `s.rmatches('a')`.
    pub struct RMatches<'a, P> { pub s: &'a str, pub end: usize, pub pat: P, pub done: bool }
    impl<'a, P: Pattern> RMatches<'a, P> {
        fn next_match(&mut self) -> Option<(usize, &'a str)> {
            if self.done {
                return None;
            }
            match self.pat.rfind_in(self.s, self.end) {
                Some((a, b)) => {
                    if a == b {
                        if a == 0 { self.done = true; } else { self.end = char_start(self.s, a - 1); }
                    } else {
                        self.end = a;
                    }
                    Some((a, __str_from(__str_ptr(self.s) + a, b - a)))
                }
                None => {
                    self.done = true;
                    None
                }
            }
        }
    }
    impl<'a, P: Pattern> Iterator for RMatches<'a, P> {
        type Item = &'a str;
        fn next(&mut self) -> Option<&'a str> {
            match self.next_match() { Some((_, m)) => Some(m), None => None }
        }
    }

    /// The matches in a `&str` and where each starts, from the end.
    pub struct RMatchIndices<'a, P> { pub inner: RMatches<'a, P> }
    impl<'a, P: Pattern> Iterator for RMatchIndices<'a, P> {
        type Item = (usize, &'a str);
        fn next(&mut self) -> Option<(usize, &'a str)> { self.inner.next_match() }
    }

    /// The pieces of a `&str` between runs of ASCII whitespace.
    pub struct SplitAsciiWhitespace<'a> { pub s: &'a str, pub at: usize }
    impl<'a> Iterator for SplitAsciiWhitespace<'a> {
        type Item = &'a str;
        fn next(&mut self) -> Option<&'a str> {
            let p = __str_ptr(self.s);
            let n = __str_len(self.s);
            let ws = |b: u8| b == 32 || b == 9 || b == 10 || b == 12 || b == 13;
            while self.at < n && ws(byte(p + self.at)) {
                self.at += 1;
            }
            if self.at >= n {
                return None;
            }
            let start = self.at;
            while self.at < n && !ws(byte(p + self.at)) {
                self.at += 1;
            }
            Some(__str_from(p + start, self.at - start))
        }
    }

    /// The pieces of a `&str` between runs of whitespace: `s.split_whitespace()`.
    pub struct SplitWhitespace<'a> { pub s: &'a str, pub at: usize }
    impl<'a> Iterator for SplitWhitespace<'a> {
        type Item = &'a str;
        fn next(&mut self) -> Option<&'a str> {
            let p = __str_ptr(self.s);
            let n = __str_len(self.s);
            while self.at < n && is_space(byte(p + self.at)) {
                self.at += 1;
            }
            if self.at >= n {
                return None;
            }
            let start = self.at;
            while self.at < n && !is_space(byte(p + self.at)) {
                self.at += 1;
            }
            Some(__str_from(p + start, self.at - start))
        }
    }
}

/// The address of a `&str`'s text.
#[intrinsic]
pub fn __str_ptr(s: &str) -> usize;
/// The length of a `&str`'s text, in bytes.
#[intrinsic]
pub fn __str_len(s: &str) -> usize;
/// The `&str` of `len` bytes at `ptr`.
#[intrinsic]
pub fn __str_from<'a>(ptr: usize, len: usize) -> &'a str;

// ---- Vec from slices and text ------------------------------------------------

impl<T: Clone> From<&[T]> for Vec<T> {
    /// The slice's elements, cloned (`Vec::from(&v[1..])`).
    fn from(s: &[T]) -> Vec<T> { s.to_vec() }
}

impl From<&str> for Vec<u8> {
    /// The text's bytes.
    fn from(s: &str) -> Vec<u8> { s.as_bytes().to_vec() }
}

impl From<String> for Vec<u8> {
    /// The text's bytes (its buffer).
    fn from(s: String) -> Vec<u8> { s.into_bytes() }
}
