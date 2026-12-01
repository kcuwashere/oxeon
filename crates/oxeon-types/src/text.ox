
// ---- Text -------------------------------------------------------------------
// `&str` is a borrowed piece of UTF-8 text: its address and length. String
// literals are `&str`s in the module's own memory. `String` owns its text.

/// Text that can change and grow (Rust's `String`): UTF-8 bytes. A
/// `&String` passes where a `&str` is expected, and a `String` has `str`'s
/// methods.
#[derive(Clone, PartialEq, PartialOrd)]
pub struct String { vec: Vec<u8> }

impl String {
    /// Empty text.
    pub fn new() -> String { String { vec: Vec::new() } }
    /// Empty text with room for `capacity` bytes.
    pub fn with_capacity(capacity: usize) -> String { String { vec: Vec::with_capacity(capacity) } }
    /// A copy of `s`.
    pub fn from(s: &str) -> String {
        let mut t = String::with_capacity(__str_len(s));
        t.push_str(s);
        t
    }
    /// The text, borrowed.
    pub fn as_str(&self) -> &str { __str_from(self.vec.ptr, self.vec.len) }
    /// Adds `s` at the end.
    pub fn push_str(&mut self, s: &str) {
        let p = __str_ptr(s);
        let n = __str_len(s);
        let mut i = 0;
        while i < n {
            self.vec.push(__read(p + i));
            i += 1;
        }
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
    pub fn truncate(&mut self, len: usize) { if len < self.vec.len { self.vec.len = len; } }
    /// The text `format!` made, from where the host put it
    /// (`address | length << 32`).
    pub fn from_host_text(bits: u64) -> String {
        let len = (bits >> 32) as usize;
        String { vec: Vec { ptr: (bits & 0xFFFFFFFF) as usize, len: len, cap: len } }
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
    fn from_iter<I: Iterator<Item = char>>(mut iter: I) -> String {
        let mut s = String::new();
        while let Some(c) = iter.next() {
            s.push(c);
        }
        s
    }
}

/// `words.collect::<String>()`: the pieces of text joined.
impl<'a> FromIterator<&'a str> for String {
    fn from_iter<I: Iterator<Item = &'a str>>(mut iter: I) -> String {
        let mut s = String::new();
        while let Some(t) = iter.next() {
            s.push_str(t);
        }
        s
    }
}

impl FromIterator<String> for String {
    fn from_iter<I: Iterator<Item = String>>(mut iter: I) -> String {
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

impl str {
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
    /// The pieces between each `sep`.
    pub fn split(&self, sep: char) -> text::Split { text::Split { s: self, at: 0, sep: sep, done: false } }
    /// Its lines (split at `'\n'`).
    pub fn lines(&self) -> text::Split { text::Split { s: self, at: 0, sep: '\n', done: false } }
    /// The pieces between runs of whitespace, without empty ones.
    pub fn split_whitespace(&self) -> text::SplitWhitespace { text::SplitWhitespace { s: self, at: 0 } }
    /// Where `pat` first appears (in bytes), if it does.
    pub fn find(&self, pat: &str) -> Option<usize> {
        let n = __str_len(self);
        let m = __str_len(pat);
        if m > n {
            return None;
        }
        let mut i = 0;
        while i + m <= n {
            if text::same(__str_ptr(self) + i, __str_ptr(pat), m) {
                return Some(i);
            }
            i += 1;
        }
        None
    }
    /// Whether `pat` appears in it.
    pub fn contains(&self, pat: &str) -> bool { self.find(pat).is_some() }
    /// Whether it starts with `pat`.
    pub fn starts_with(&self, pat: &str) -> bool {
        let m = __str_len(pat);
        m <= __str_len(self) && text::same(__str_ptr(self), __str_ptr(pat), m)
    }
    /// Whether it ends with `pat`.
    pub fn ends_with(&self, pat: &str) -> bool {
        let n = __str_len(self);
        let m = __str_len(pat);
        m <= n && text::same(__str_ptr(self) + n - m, __str_ptr(pat), m)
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
    /// A copy with `a`-`z` as `A`-`Z` (other characters as they are).
    pub fn to_uppercase(&self) -> String { text::map_ascii(self, true) }
    /// A copy with `A`-`Z` as `a`-`z` (other characters as they are).
    pub fn to_lowercase(&self) -> String { text::map_ascii(self, false) }
    /// A copy with `a`-`z` as `A`-`Z`.
    pub fn to_ascii_uppercase(&self) -> String { text::map_ascii(self, true) }
    /// A copy with `A`-`Z` as `a`-`z`.
    pub fn to_ascii_lowercase(&self) -> String { text::map_ascii(self, false) }
    /// The text `n` times over.
    pub fn repeat(&self, n: usize) -> String {
        let mut t = String::with_capacity(__str_len(self) * n);
        let mut i = 0;
        while i < n {
            t.push_str(self);
            i += 1;
        }
        t
    }
    /// A copy with every `from` replaced by `to`.
    pub fn replace(&self, from: &str, to: &str) -> String {
        let p = __str_ptr(self);
        let n = __str_len(self);
        let m = __str_len(from);
        let mut t = String::with_capacity(n);
        let mut i = 0;
        let mut start = 0;
        while m > 0 && i + m <= n {
            if text::same(p + i, __str_ptr(from), m) {
                t.push_str(__str_from(p + start, i - start));
                t.push_str(to);
                i += m;
                start = i;
            } else {
                i += 1;
            }
        }
        t.push_str(__str_from(p + start, n - start));
        t
    }
    /// The text as a number (or `true`/`false`): `"42".parse::<i32>()`.
    pub fn parse<F: FromStr>(&self) -> Result<F, F::Err> { F::from_str(self) }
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
    /// Whether it's a letter. (Only ASCII letters, for now.)
    pub fn is_alphabetic(self) -> bool { self.is_ascii_alphabetic() }
    /// Whether it's a digit. (Only ASCII digits, for now.)
    pub fn is_numeric(self) -> bool { self.is_ascii_digit() }
    /// Whether it's a letter or digit. (Only ASCII ones, for now.)
    pub fn is_alphanumeric(self) -> bool { self.is_ascii_alphanumeric() }
    /// Whether it's whitespace (ASCII whitespace, and the no-break space).
    pub fn is_whitespace(self) -> bool { self.is_ascii_whitespace() || self as u32 == 11 || self as u32 == 160 }
    /// Whether it's an uppercase letter. (Only ASCII ones, for now.)
    pub fn is_uppercase(self) -> bool { self.is_ascii_uppercase() }
    /// Whether it's a lowercase letter. (Only ASCII ones, for now.)
    pub fn is_lowercase(self) -> bool { self.is_ascii_lowercase() }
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
/// big or small for the type.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ParseIntError { Empty, InvalidDigit, PosOverflow, NegOverflow }

/// Why text isn't a number with a point: empty, or not one.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ParseFloatError { Empty, Invalid }

impl FromStr for f64 {
    type Err = ParseFloatError;
    fn from_str(s: &str) -> Result<f64, ParseFloatError> {
        let p = __str_ptr(s);
        let n = __str_len(s);
        if n == 0 {
            return Err(ParseFloatError::Empty);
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
            return Err(ParseFloatError::Invalid);
        }
        if i < n {
            let e = text::byte(p + i);
            if e != 101 && e != 69 {
                return Err(ParseFloatError::Invalid);
            }
            match __str_from(p + i + 1, n - i - 1).parse::<i32>() {
                Ok(x) => scale += x,
                Err(_) => return Err(ParseFloatError::Invalid),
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

    /// The pieces of a `&str` between each separator: `s.split(',')`.
    pub struct Split<'a> { pub s: &'a str, pub at: usize, pub sep: char, pub done: bool }
    impl<'a> Iterator for Split<'a> {
        type Item = &'a str;
        fn next(&mut self) -> Option<&'a str> {
            if self.done {
                return None;
            }
            let p = __str_ptr(self.s);
            let n = __str_len(self.s);
            let mut i = self.at;
            while i < n {
                let (c, len) = decode(p + i);
                if c == self.sep {
                    let piece = __str_from(p + self.at, i - self.at);
                    self.at = i + len;
                    return Some(piece);
                }
                i += len;
            }
            self.done = true;
            Some(__str_from(p + self.at, n - self.at))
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
pub fn __str_ptr(s: &str) -> usize { panic!() }
/// The length of a `&str`'s text, in bytes.
pub fn __str_len(s: &str) -> usize { panic!() }
/// The `&str` of `len` bytes at `ptr`.
pub fn __str_from<'a>(ptr: usize, len: usize) -> &'a str { panic!() }
