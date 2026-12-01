//! Declarations every mod is compiled with, after its own source (so the
//! mod's spans don't move). The language server analyzes files with them
//! too, so editors know these types.

/// The language's built-in types and the methods of the primitive types,
/// compiled with every mod (after its own source, so the mod's spans are
/// unchanged).
pub fn core_prelude() -> &'static str {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| {
        let mut text = CORE_TYPES.to_owned();
        for (ty, bits, signed) in INTEGERS {
            text.push_str(&integer_methods(ty, *bits, *signed));
        }
        text.push_str(&float_methods("f32", "u32"));
        text.push_str(&float_methods("f64", "u64"));
        text.push_str(LIBM);
        text.push_str(&f32_libm());
        text.push_str(&rand_module());
        text.push_str(ITERATORS);
        for (ty, _, _) in INTEGERS {
            text.push_str(&number_iter_impls(ty, "0", "1", true));
        }
        text.push_str(&number_iter_impls("f32", "0.0", "1.0", false));
        text.push_str(&number_iter_impls("f64", "0.0", "1.0", false));
        text.push_str(TEXT_PRELUDE);
        text.push_str(&text_impls());
        text.push_str(CONVERT);
        text.push_str(&primitive_conversions());
        text.push_str(&integer_try_conversions());
        text.push_str(STD);
        text
    })
}

const CORE_TYPES: &str = r#"
/// What to do when a value goes away: its `drop` runs where it goes out of
/// scope (or is dropped with `drop(x)`), before its fields are dropped.
#[lang = "drop"]
pub trait Drop {
    #[lang = "drop_method"]
    fn drop(&mut self);
}
/// Drops `x` now: moving it in ends its scope here.
pub fn drop<T>(_x: T) {}
/// Drops the value `to_drop` points to: its `Drop::drop`, then its fields'.
/// What a value going out of scope calls.
#[lang = "drop_in_place"]
pub fn drop_in_place<T>(to_drop: &mut T) { __drop_glue(to_drop); }
/// `drop_in_place`'s body, made for each type by the compiler.
#[intrinsic]
pub fn __drop_glue<T>(to_drop: &mut T);
/// Takes a value without dropping it (for `mem::forget`).
#[intrinsic]
pub fn __forget<T>(value: T);
/// An optional value: `Some(value)` or `None`. Copied, as in Rust, when
/// what it holds is.
#[derive(Clone, Copy, PartialEq, PartialOrd, Debug)]
#[lang = "option"]
pub enum Option<T> { #[lang = "none"] None, #[lang = "some"] Some(T) }
/// The result of something that can fail: `Ok(value)` or `Err(error)`.
#[derive(Clone, Copy, PartialEq, PartialOrd, Debug)]
#[lang = "result"]
pub enum Result<T, E> { #[lang = "ok"] Ok(T), #[lang = "err"] Err(E) }
use Option::{None, Some};
use Result::{Ok, Err};

impl<T> Option<T> {
    /// The value, leaving `None` in its place.
    pub fn take(&mut self) -> Option<T> {
        let at: usize = __reinterpret::<&mut Option<T>, usize>(self);
        let out: Option<T> = __read(at);
        *self = None;
        out
    }
    /// Whether this is `Some`.
    pub fn is_some(&self) -> bool { match self { Some(_) => true, None => false } }
    /// Whether this is `None`.
    pub fn is_none(&self) -> bool { match self { Some(_) => false, None => true } }
    /// The value; stops the mod (traps) if this is `None`.
    pub fn unwrap(self) -> T { match self { Some(v) => v, None => panic!("called `Option::unwrap()` on a `None` value") } }
    /// The value, or `default` if this is `None`.
    pub fn unwrap_or(self, default: T) -> T { match self { Some(v) => v, None => default } }
    /// `Ok(value)`, or `Err(err)` if this is `None`.
    pub fn ok_or<E>(self, err: E) -> Result<T, E> { match self { Some(v) => Ok(v), None => Err(err) } }
    /// `Ok(value)`, or `Err(f())` if this is `None`.
    pub fn ok_or_else<E, F: FnOnce() -> E>(self, f: F) -> Result<T, E> { match self { Some(v) => Ok(v), None => Err(f()) } }
    /// `Some(f(value))`, or `None`.
    pub fn map<U, F: FnOnce(T) -> U>(self, f: F) -> Option<U> { match self { Some(v) => Some(f(v)), None => None } }
    /// `f(value)` (itself an `Option`), or `None`.
    pub fn and_then<U, F: FnOnce(T) -> Option<U>>(self, f: F) -> Option<U> { match self { Some(v) => f(v), None => None } }
    /// The value, or `f()` if this is `None`.
    pub fn unwrap_or_else<F: FnOnce() -> T>(self, f: F) -> T { match self { Some(v) => v, None => f() } }
    /// `f(value)`, or `default` if this is `None`.
    pub fn map_or<U, F: FnOnce(T) -> U>(self, default: U, f: F) -> U { match self { Some(v) => f(v), None => default } }
    /// Whether this is `Some` and `f(value)` holds.
    pub fn is_some_and<F: FnOnce(T) -> bool>(self, f: F) -> bool { match self { Some(v) => f(v), None => false } }
    /// This, or `f()` if this is `None`.
    pub fn or_else<F: FnOnce() -> Option<T>>(self, f: F) -> Option<T> { match self { Some(v) => Some(v), None => f() } }
    /// The value; stops the program with `message` if this is `None`.
    pub fn expect(self, message: &str) -> T { match self { Some(v) => v, None => panic!("{}", message) } }
    /// `f(value)`, or `default()` if this is `None`.
    pub fn map_or_else<U, D: FnOnce() -> U, F: FnOnce(T) -> U>(self, default: D, f: F) -> U { match self { Some(v) => f(v), None => default() } }
    /// Whether this is `None`, or `f(value)` holds.
    pub fn is_none_or<F: FnOnce(T) -> bool>(self, f: F) -> bool { match self { Some(v) => f(v), None => true } }
    /// This, if it's `Some` and `predicate(&value)` holds; else `None`.
    pub fn filter<P: FnOnce(&T) -> bool>(self, predicate: P) -> Option<T> {
        match self { Some(v) => if predicate(&v) { Some(v) } else { None }, None => None }
    }
    /// This, or `other` if this is `None`.
    pub fn or(self, other: Option<T>) -> Option<T> { match self { Some(v) => Some(v), None => other } }
    /// The one that's `Some`, if exactly one is.
    pub fn xor(self, other: Option<T>) -> Option<T> {
        match self { Some(v) => match other { Some(_) => None, None => Some(v) }, None => other }
    }
    /// `other`, if this is `Some`; else `None`.
    pub fn and<U>(self, other: Option<U>) -> Option<U> { match self { Some(_) => other, None => None } }
    /// Both values, if both are `Some`.
    pub fn zip<U>(self, other: Option<U>) -> Option<(T, U)> {
        match self { Some(a) => match other { Some(b) => Some((a, b)), None => None }, None => None }
    }
    /// A reference to the value, if any.
    pub fn as_ref(&self) -> Option<&T> { match self { Some(v) => Some(v), None => None } }
    /// A mutable reference to the value, if any.
    pub fn as_mut(&mut self) -> Option<&mut T> { match self { Some(v) => Some(v), None => None } }
    /// Puts `value` in, giving back the old value.
    pub fn replace(&mut self, value: T) -> Option<T> {
        let old = self.take();
        *self = Some(value);
        old
    }
    /// Puts `value` in, and gives a reference to it.
    pub fn insert(&mut self, value: T) -> &mut T {
        *self = Some(value);
        match self { Some(v) => v, None => unreachable!() }
    }
    /// The value, putting `value` in first if this is `None`.
    pub fn get_or_insert(&mut self, value: T) -> &mut T {
        if self.is_none() {
            *self = Some(value);
        }
        match self { Some(v) => v, None => unreachable!() }
    }
    /// The value, putting `f()` in first if this is `None`.
    pub fn get_or_insert_with<F: FnOnce() -> T>(&mut self, f: F) -> &mut T {
        if self.is_none() {
            *self = Some(f());
        }
        match self { Some(v) => v, None => unreachable!() }
    }
    /// Calls `f` with a reference to the value, if any, and gives this back.
    pub fn inspect<F: FnOnce(&T)>(self, f: F) -> Option<T> {
        if let Some(v) = &self {
            f(v);
        }
        self
    }
    /// An iterator over a reference to the value: none or one.
    pub fn iter(&self) -> iter::OptionIter<&T> { iter::OptionIter { item: self.as_ref() } }
    /// An iterator over a mutable reference to the value: none or one.
    pub fn iter_mut(&mut self) -> iter::OptionIter<&mut T> { iter::OptionIter { item: self.as_mut() } }
    /// An iterator over the value: none or one.
    pub fn into_iter(self) -> iter::OptionIter<T> { iter::OptionIter { item: self } }
}

impl<T> Option<Option<T>> {
    /// The inner `Option`, or `None`.
    pub fn flatten(self) -> Option<T> { match self { Some(inner) => inner, None => None } }
}

impl<'a, T: Copy> Option<&'a T> {
    /// A copy of the value.
    pub fn copied(self) -> Option<T> { match self { Some(v) => Some(*v), None => None } }
}

impl<'a, T: Clone> Option<&'a T> {
    /// A clone of the value.
    pub fn cloned(self) -> Option<T> { match self { Some(v) => Some(v.clone()), None => None } }
}

impl<T, E> Option<Result<T, E>> {
    /// `Ok(Some(value))`, `Err(error)`, or `Ok(None)`.
    pub fn transpose(self) -> Result<Option<T>, E> {
        match self { Some(Ok(v)) => Ok(Some(v)), Some(Err(e)) => Err(e), None => Ok(None) }
    }
}

impl<T, E> Result<T, E> {
    /// Whether this is `Ok`.
    pub fn is_ok(&self) -> bool { match self { Ok(_) => true, Err(_) => false } }
    /// Whether this is `Err`.
    pub fn is_err(&self) -> bool { match self { Ok(_) => false, Err(_) => true } }
    /// The value; stops the mod (traps) if this is `Err`.
    pub fn unwrap(self) -> T { match self { Ok(v) => v, Err(_) => panic!("called `Result::unwrap()` on an `Err` value") } }
    /// The value, or `default` if this is `Err`.
    pub fn unwrap_or(self, default: T) -> T { match self { Ok(v) => v, Err(_) => default } }
    /// The error; stops the mod (traps) if this is `Ok`.
    pub fn unwrap_err(self) -> E { match self { Ok(_) => panic!("called `Result::unwrap_err()` on an `Ok` value"), Err(e) => e } }
    /// The error; stops the mod with `message` if this is `Ok`.
    pub fn expect_err(self, message: &str) -> E { match self { Ok(_) => panic!("{}", message), Err(e) => e } }
    /// The value as an `Option`, dropping the error.
    pub fn ok(self) -> Option<T> { match self { Ok(v) => Some(v), Err(_) => None } }
    /// The error as an `Option`.
    pub fn err(self) -> Option<E> { match self { Ok(_) => None, Err(e) => Some(e) } }
    /// `Ok(f(value))`, or the error.
    pub fn map<U, F: FnOnce(T) -> U>(self, f: F) -> Result<U, E> { match self { Ok(v) => Ok(f(v)), Err(e) => Err(e) } }
    /// The value, or `Err(f(error))`.
    pub fn map_err<G, F: FnOnce(E) -> G>(self, f: F) -> Result<T, G> { match self { Ok(v) => Ok(v), Err(e) => Err(f(e)) } }
    /// `f(value)` (itself a `Result`), or the error.
    pub fn and_then<U, F: FnOnce(T) -> Result<U, E>>(self, f: F) -> Result<U, E> { match self { Ok(v) => f(v), Err(e) => Err(e) } }
    /// The value, or `f(error)`.
    pub fn unwrap_or_else<F: FnOnce(E) -> T>(self, f: F) -> T { match self { Ok(v) => v, Err(e) => f(e) } }
    /// Whether this is `Ok` and `f(value)` holds.
    pub fn is_ok_and<F: FnOnce(T) -> bool>(self, f: F) -> bool { match self { Ok(v) => f(v), Err(_) => false } }
    /// Whether this is `Err` and `f(error)` holds.
    pub fn is_err_and<F: FnOnce(E) -> bool>(self, f: F) -> bool { match self { Ok(_) => false, Err(e) => f(e) } }
    /// References to the value or the error.
    pub fn as_ref(&self) -> Result<&T, &E> { match self { Ok(v) => Ok(v), Err(e) => Err(e) } }
    /// Mutable references to the value or the error.
    pub fn as_mut(&mut self) -> Result<&mut T, &mut E> { match self { Ok(v) => Ok(v), Err(e) => Err(e) } }
    /// `f(value)`, or `default` if this is `Err`.
    pub fn map_or<U, F: FnOnce(T) -> U>(self, default: U, f: F) -> U { match self { Ok(v) => f(v), Err(_) => default } }
    /// `f(value)`, or `default(error)`.
    pub fn map_or_else<U, D: FnOnce(E) -> U, F: FnOnce(T) -> U>(self, default: D, f: F) -> U { match self { Ok(v) => f(v), Err(e) => default(e) } }
    /// `other`, if this is `Ok`; else this error.
    pub fn and<U>(self, other: Result<U, E>) -> Result<U, E> { match self { Ok(_) => other, Err(e) => Err(e) } }
    /// This, or `other` if this is `Err`.
    pub fn or<G>(self, other: Result<T, G>) -> Result<T, G> { match self { Ok(v) => Ok(v), Err(_) => other } }
    /// This, or `f(error)` if this is `Err`.
    pub fn or_else<G, F: FnOnce(E) -> Result<T, G>>(self, f: F) -> Result<T, G> { match self { Ok(v) => Ok(v), Err(e) => f(e) } }
    /// Calls `f` with a reference to the value, if any, and gives this back.
    pub fn inspect<F: FnOnce(&T)>(self, f: F) -> Result<T, E> {
        if let Ok(v) = &self {
            f(v);
        }
        self
    }
    /// Calls `f` with a reference to the error, if any, and gives this back.
    pub fn inspect_err<F: FnOnce(&E)>(self, f: F) -> Result<T, E> {
        if let Err(e) = &self {
            f(e);
        }
        self
    }
    /// An iterator over a reference to the value: none or one.
    pub fn iter(&self) -> iter::OptionIter<&T> { iter::OptionIter { item: self.as_ref().ok() } }
    /// An iterator over the value: none or one.
    pub fn into_iter(self) -> iter::OptionIter<T> { iter::OptionIter { item: self.ok() } }
}


impl<T, E: crate::std::fmt::Debug> Result<T, E> {
    /// The value; stops the program with `message: {error:?}` if this is
    /// `Err`, as Rust says it.
    pub fn expect(self, message: &str) -> T { match self { Ok(v) => v, Err(e) => panic!("{}: {:?}", message, e) } }
}

impl<'a, T: Copy, E> Result<&'a T, E> {
    /// A copy of the value.
    pub fn copied(self) -> Result<T, E> { match self { Ok(v) => Ok(*v), Err(e) => Err(e) } }
}

impl<'a, T: Clone, E> Result<&'a T, E> {
    /// A clone of the value.
    pub fn cloned(self) -> Result<T, E> { match self { Ok(v) => Ok(v.clone()), Err(e) => Err(e) } }
}

impl<T, E> Result<Option<T>, E> {
    /// `Some(Ok(value))`, `Some(Err(error))`, or `None`.
    pub fn transpose(self) -> Option<Result<T, E>> {
        match self { Ok(Some(v)) => Some(Ok(v)), Ok(None) => None, Err(e) => Some(Err(e)) }
    }
}

/// A list that grows (Rust's `Vec`). Its memory lasts for the system call
/// it's made in (mods keep state in components).
#[lang = "vec"]
pub struct Vec<T> { ptr: usize, len: usize, cap: usize }

impl<T> Vec<T> {
    /// An empty list.
    pub fn new() -> Vec<T> { Vec { ptr: 0, len: 0, cap: 0 } }
    /// An empty list with room for `capacity` elements.
    pub fn with_capacity(capacity: usize) -> Vec<T> {
        if capacity == 0 { return Vec::new(); }
        Vec { ptr: __alloc(__array_bytes::<T>(capacity), __align_of::<T>()), len: 0, cap: capacity }
    }
    /// How many elements fit before it needs more memory.
    pub fn capacity(&self) -> usize { self.cap }
    /// The number of elements.
    pub fn len(&self) -> usize { self.len }
    /// Whether there are no elements.
    pub fn is_empty(&self) -> bool { self.len == 0 }
    /// Adds an element at the end.
    pub fn push(&mut self, value: T) {
        if self.len == self.cap { self.grow(); }
        __write(self.ptr + self.len * __size_of::<T>(), value);
        self.len += 1;
    }
    /// Removes the last element, if there is one.
    pub fn pop(&mut self) -> Option<T> {
        if self.len == 0 { None } else { self.len -= 1; Some(__read(self.ptr + self.len * __size_of::<T>())) }
    }
    /// The element at `index`, if there is one.
    pub fn get(&self, index: usize) -> Option<&T> {
        if index < self.len { Some(__ref(self.ptr + index * __size_of::<T>())) } else { None }
    }
    /// The element at `index`, to change, if there is one.
    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        if index < self.len { Some(__mut(self.ptr + index * __size_of::<T>())) } else { None }
    }
    /// The first element, if there is one.
    pub fn first(&self) -> Option<&T> { self.get(0) }
    /// The last element, if there is one.
    pub fn last(&self) -> Option<&T> { if self.len == 0 { None } else { self.get(self.len - 1) } }
    /// Removes every element.
    pub fn clear(&mut self) { self.len = 0; }
    /// An iterator over references to the elements.
    pub fn iter(&self) -> iter::Iter<T> { iter::Iter { v: self, i: 0, end: self.len } }
    /// An iterator over the elements themselves, using up the list.
    pub fn into_iter(self) -> iter::IntoIter<T> { let end = self.len; iter::IntoIter { v: self, i: 0, end: end } }
    /// The element at `index`, read out (for `IntoIter`).
    fn read_at(&self, index: usize) -> T { __read(self.ptr + index * __size_of::<T>()) }
    /// Mutable references to the elements: `for x in v.iter_mut()`, or
    /// `v.iter_mut().for_each(|x| *x += 1)`.
    pub fn iter_mut(&mut self) -> iter::IterMut<T> { let end = self.len; iter::IterMut { v: self, i: 0, end: end } }
    /// The elements, as a slice.
    pub fn as_slice(&self) -> &[T] { __slice_from(self.ptr, self.len) }
    /// The elements, as a slice to change.
    pub fn as_mut_slice(&mut self) -> &mut [T] { __slice_from_mut(self.ptr, self.len) }
    /// A new `Vec` with clones of the elements (as on a slice).
    pub fn to_vec(&self) -> Vec<T> where T: Clone { self.clone() }
    /// The elements before `mid`, and the rest.
    pub fn split_at(&self, mid: usize) -> (&[T], &[T]) {
        if mid > self.len { panic!("mid > len"); }
        let size = __size_of::<T>();
        (__slice_from(self.ptr, mid), __slice_from(self.ptr + mid * size, self.len - mid))
    }
    /// Every run of `size` elements in a row, overlapping: `[1, 2, 3]`
    /// gives `[1, 2]` and `[2, 3]`.
    pub fn windows(&self, size: usize) -> iter::Windows<T> {
        if size == 0 { panic!("window size must be non-zero"); }
        iter::Windows { ptr: self.ptr, len: self.len, size: size, i: 0 }
    }
    /// The elements `size` at a time, the last piece maybe shorter:
    /// `[1, 2, 3]` by 2 gives `[1, 2]` and `[3]`.
    pub fn chunks(&self, size: usize) -> iter::Chunks<T> {
        if size == 0 { panic!("chunk size must be non-zero"); }
        iter::Chunks { ptr: self.ptr, len: self.len, size: size, i: 0 }
    }
    /// A copy of the list, cloning each element.
    pub fn clone(&self) -> Vec<T> where T: Clone {
        let mut out = Vec::with_capacity(self.len);
        let size = __size_of::<T>();
        let mut i = 0;
        while i < self.len {
            let e: &T = __ref(self.ptr + i * size);
            out.push(e.clone());
            i += 1;
        }
        out
    }
    /// `==` on lists: the same length, and equal elements. (What `a == b`
    /// calls; use `==`.)
    pub fn elements_eq(&self, other: &Vec<T>) -> bool where T: PartialEq {
        if self.len != other.len { return false; }
        let size = __size_of::<T>();
        let mut i = 0;
        while i < self.len {
            let a: &T = __ref(self.ptr + i * size);
            let b: &T = __ref(other.ptr + i * size);
            if *a != *b { return false; }
            i += 1;
        }
        true
    }
    /// Lists in order, as Rust compares them: element by element, then the
    /// shorter first. -1, 0 or 1. (What `a < b` calls; use `<`.)
    pub fn elements_cmp(&self, other: &Vec<T>) -> i32 where T: PartialOrd {
        let size = __size_of::<T>();
        let mut i = 0;
        while i < self.len && i < other.len {
            let a: &T = __ref(self.ptr + i * size);
            let b: &T = __ref(other.ptr + i * size);
            if *a < *b { return -1; }
            if *b < *a { return 1; }
            i += 1;
        }
        if self.len < other.len { -1 } else if self.len > other.len { 1 } else { 0 }
    }
    /// The last element, to change, if there is one.
    pub fn last_mut(&mut self) -> Option<&mut T> { if self.len == 0 { None } else { self.get_mut(self.len - 1) } }
    /// The first element, to change, if there is one.
    pub fn first_mut(&mut self) -> Option<&mut T> { self.get_mut(0) }
    /// Inserts `value` at `index`, moving the elements after it along.
    pub fn insert(&mut self, index: usize, value: T) {
        if index > self.len { panic!("insertion index (is {}) should be <= len (is {})", index, self.len); }
        if self.len == self.cap { self.grow(); }
        let size = __size_of::<T>();
        let at = self.ptr + index * size;
        __copy(at + size, at, (self.len - index) * size);
        __write(at, value);
        self.len += 1;
    }
    /// Removes the element at `index` and returns it, moving the elements
    /// after it back.
    pub fn remove(&mut self, index: usize) -> T {
        if index >= self.len { panic!("removal index (is {}) should be < len (is {})", index, self.len); }
        let size = __size_of::<T>();
        let at = self.ptr + index * size;
        let value = __read(at);
        __copy(at, at + size, (self.len - index - 1) * size);
        self.len -= 1;
        value
    }
    /// Removes the element at `index` and returns it, putting the last
    /// element in its place (faster than `remove`; the order changes).
    pub fn swap_remove(&mut self, index: usize) -> T {
        if index >= self.len { panic!("swap_remove index (is {}) should be < len (is {})", index, self.len); }
        let size = __size_of::<T>();
        let at = self.ptr + index * size;
        let value = __read(at);
        self.len -= 1;
        __copy(at, self.ptr + self.len * size, size);
        value
    }
    /// Swaps the elements at `a` and `b`.
    pub fn swap(&mut self, a: usize, b: usize) {
        if a >= self.len { panic!("index out of bounds: the len is {} but the index is {}", self.len, a); }
        if b >= self.len { panic!("index out of bounds: the len is {} but the index is {}", self.len, b); }
        if a != b {
            let size = __size_of::<T>();
            let pa = self.ptr + a * size;
            let pb = self.ptr + b * size;
            let first: T = __read(pa);
            __copy(pa, pb, size);
            __write(pb, first);
        }
    }
    /// Keeps the first `len` elements, dropping the rest.
    pub fn truncate(&mut self, len: usize) { if len < self.len { self.len = len; } }
    /// Reverses the order of the elements.
    pub fn reverse(&mut self) {
        let n = self.len;
        let mut i = 0;
        while i < n / 2 { self.swap(i, n - 1 - i); i += 1; }
    }
    /// Keeps only the elements for which `f` returns `true`, in order.
    pub fn retain<F: FnMut(&T) -> bool>(&mut self, mut f: F) {
        let size = __size_of::<T>();
        let mut kept = 0;
        let mut i = 0;
        while i < self.len {
            if f(__ref(self.ptr + i * size)) {
                if kept != i { __copy(self.ptr + kept * size, self.ptr + i * size, size); }
                kept += 1;
            }
            i += 1;
        }
        self.len = kept;
    }
    /// Adds every value of an iterator at the end.
    pub fn extend<I: Iterator<Item = T>>(&mut self, iter: I) { for x in iter { self.push(x); } }
    /// Moves every element of `other` to the end of this list, leaving
    /// `other` empty.
    pub fn append(&mut self, other: &mut Vec<T>) {
        let size = __size_of::<T>();
        let mut i = 0;
        while i < other.len { self.push(__read(other.ptr + i * size)); i += 1; }
        other.len = 0;
    }
    /// Whether an element equals `x`.
    pub fn contains(&self, x: &T) -> bool where T: PartialEq {
        let size = __size_of::<T>();
        let mut i = 0;
        while i < self.len {
            let e: &T = __ref(self.ptr + i * size);
            if *e == *x { return true; }
            i += 1;
        }
        false
    }
    /// Removes consecutive equal elements, keeping the first of each run.
    pub fn dedup(&mut self) where T: PartialEq {
        if self.len < 2 { return; }
        let size = __size_of::<T>();
        let mut kept = 1;
        let mut i = 1;
        while i < self.len {
            let last: &T = __ref(self.ptr + (kept - 1) * size);
            let e: &T = __ref(self.ptr + i * size);
            if *e != *last {
                if kept != i { __copy(self.ptr + kept * size, self.ptr + i * size, size); }
                kept += 1;
            }
            i += 1;
        }
        self.len = kept;
    }
    /// Sorts the elements, smallest first, keeping equal ones in order
    /// (a merge sort, as Rust's `sort` is).
    pub fn sort(&mut self) where T: Ord { self.merge_sort(|a: &T, b: &T| *a < *b); }
    /// Sorts the elements (as `sort`; there's no faster unstable sort yet).
    pub fn sort_unstable(&mut self) where T: Ord { self.merge_sort(|a: &T, b: &T| *a < *b); }
    /// Sorts the elements by the key `f` gives each, smallest first.
    pub fn sort_by_key<K: Ord, F: FnMut(&T) -> K>(&mut self, mut f: F) {
        self.merge_sort(|a: &T, b: &T| f(a) < f(b));
    }
    /// The elements' hash, for `HashMap` keys (code generation's).
    pub fn hash_elements(&self) -> u64 {
        let mut h = self.len as u64;
        let mut i = 0;
        while i < self.len {
            let e: &T = __ref(self.ptr + i * __size_of::<T>());
            h = std::collections::hash_mix(h, __hash(e));
            i += 1;
        }
        h
    }
    /// Sorts the elements as `compare` orders them, keeping equal ones in
    /// order: `v.sort_by(|a, b| b.cmp(a))` sorts largest first.
    pub fn sort_by<F: FnMut(&T, &T) -> std::cmp::Ordering>(&mut self, mut compare: F) {
        self.merge_sort(|a: &T, b: &T| compare(a, b) == std::cmp::Ordering::Less);
    }
    /// Sorts the elements as `compare` orders them (as `sort_by`).
    pub fn sort_unstable_by<F: FnMut(&T, &T) -> std::cmp::Ordering>(&mut self, compare: F) {
        self.sort_by(compare);
    }
    /// Sorts the elements by the key `f` gives each (as `sort_by_key`).
    pub fn sort_unstable_by_key<K: Ord, F: FnMut(&T) -> K>(&mut self, f: F) {
        self.sort_by_key(f);
    }
    /// Where `x` is in this sorted list: `Ok(index)` if it's there, or
    /// `Err(index)` where it would go.
    pub fn binary_search(&self, x: &T) -> Result<usize, usize> where T: Ord {
        let size = __size_of::<T>();
        let mut lo = 0;
        let mut hi = self.len;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let e: &T = __ref(self.ptr + mid * size);
            if *e == *x { return Ok(mid); }
            if *e < *x { lo = mid + 1; } else { hi = mid; }
        }
        Err(lo)
    }
    /// Where `f` finds what it's looking for in a sorted list (`f` says how
    /// an element compares with it): `Ok` with its position, or `Err` with
    /// where it would go.
    pub fn binary_search_by<F: FnMut(&T) -> std::cmp::Ordering>(&self, mut f: F) -> Result<usize, usize> {
        let size = __size_of::<T>();
        let mut lo = 0;
        let mut hi = self.len;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let e: &T = __ref(self.ptr + mid * size);
            let o = f(e);
            if o == std::cmp::Ordering::Equal { return Ok(mid); }
            if o == std::cmp::Ordering::Less { lo = mid + 1; } else { hi = mid; }
        }
        Err(lo)
    }
    /// Where an element whose key is `key` is in a list sorted by `f`.
    pub fn binary_search_by_key<B: Ord, F: FnMut(&T) -> B>(&self, key: &B, mut f: F) -> Result<usize, usize> {
        self.binary_search_by(|e| f(e).cmp(key))
    }
    /// Removes the elements in `range` (`..2`, `1..`, `a..b`, `..`) and
    /// gives them back as an iterator; the rest close up.
    pub fn drain<R: RangeBounds<usize>>(&mut self, range: R) -> iter::IntoIter<T> {
        let (a, b) = range.positions_in(self.len);
        let size = __size_of::<T>();
        let mut out = Vec::with_capacity(b - a);
        let mut i = a;
        while i < b { out.push(__read(self.ptr + i * size)); i += 1; }
        __copy(self.ptr + a * size, self.ptr + b * size, (self.len - b) * size);
        self.len -= b - a;
        out.into_iter()
    }
    /// Splits the list at `at`: it keeps the elements before, and the rest
    /// are returned as a new list.
    pub fn split_off(&mut self, at: usize) -> Vec<T> {
        if at > self.len { panic!("`at` split index (is {}) should be <= len (is {})", at, self.len); }
        let size = __size_of::<T>();
        let mut out = Vec::with_capacity(self.len - at);
        let mut i = at;
        while i < self.len { out.push(__read(self.ptr + i * size)); i += 1; }
        self.len = at;
        out
    }
    /// Makes the list `new_len` long: shorter by dropping the end, or longer
    /// with clones of `value`.
    pub fn resize(&mut self, new_len: usize, value: T) where T: Clone {
        if new_len <= self.len { self.len = new_len; return; }
        while self.len < new_len { self.push(value.clone()); }
    }
    /// Makes the list `new_len` long, with what `f` makes for new elements.
    pub fn resize_with<F: FnMut() -> T>(&mut self, new_len: usize, mut f: F) {
        if new_len <= self.len { self.len = new_len; return; }
        while self.len < new_len { self.push(f()); }
    }
    /// Adds clones of a slice's elements at the end.
    pub fn extend_from_slice(&mut self, other: &[T]) where T: Clone {
        for x in other.iter() { self.push(x.clone()); }
    }
    /// Sets every element to a clone of `value`.
    pub fn fill(&mut self, value: T) where T: Clone {
        let size = __size_of::<T>();
        let mut i = 0;
        while i < self.len { __write(self.ptr + i * size, value.clone()); i += 1; }
    }
    /// Sets every element to what `f` makes.
    pub fn fill_with<F: FnMut() -> T>(&mut self, mut f: F) {
        let size = __size_of::<T>();
        let mut i = 0;
        while i < self.len { __write(self.ptr + i * size, f()); i += 1; }
    }
    /// Reverses the elements from `a` up to `b`.
    fn reverse_part(&mut self, a: usize, b: usize) {
        let mut i = a;
        let mut j = b;
        while i + 1 < j { self.swap(i, j - 1); i += 1; j -= 1; }
    }
    /// Moves the first `mid` elements to the end: `[1, 2, 3, 4]` rotated
    /// left by 1 is `[2, 3, 4, 1]`.
    pub fn rotate_left(&mut self, mid: usize) {
        if mid > self.len { panic!("assertion failed: mid <= self.len()"); }
        let n = self.len;
        self.reverse_part(0, mid);
        self.reverse_part(mid, n);
        self.reverse_part(0, n);
    }
    /// Moves the last `k` elements to the front.
    pub fn rotate_right(&mut self, k: usize) {
        if k > self.len { panic!("assertion failed: k <= self.len()"); }
        let n = self.len;
        self.rotate_left(n - k);
    }
    /// Keeps only the elements for which `f` returns `true`, in order; `f`
    /// may change them.
    pub fn retain_mut<F: FnMut(&mut T) -> bool>(&mut self, mut f: F) {
        let size = __size_of::<T>();
        let mut kept = 0;
        let mut i = 0;
        while i < self.len {
            if f(__mut(self.ptr + i * size)) {
                if kept != i { __copy(self.ptr + kept * size, self.ptr + i * size, size); }
                kept += 1;
            }
            i += 1;
        }
        self.len = kept;
    }
    /// The elements `size` at a time, leaving out a last piece that's
    /// shorter: `[1, 2, 3]` by 2 gives `[1, 2]`.
    pub fn chunks_exact(&self, size: usize) -> iter::Chunks<T> {
        if size == 0 { panic!("chunk size must be non-zero"); }
        iter::Chunks { ptr: self.ptr, len: self.len - self.len % size, size: size, i: 0 }
    }
    /// Whether the list begins with the elements of `prefix`.
    pub fn starts_with(&self, prefix: &[T]) -> bool where T: PartialEq {
        let n = prefix.len();
        if n > self.len { return false; }
        let size = __size_of::<T>();
        let mut i = 0;
        while i < n {
            let a: &T = __ref(self.ptr + i * size);
            if *a != prefix[i] { return false; }
            i += 1;
        }
        true
    }
    /// Whether the list ends with the elements of `suffix`.
    pub fn ends_with(&self, suffix: &[T]) -> bool where T: PartialEq {
        let n = suffix.len();
        if n > self.len { return false; }
        let size = __size_of::<T>();
        let from = self.len - n;
        let mut i = 0;
        while i < n {
            let a: &T = __ref(self.ptr + (from + i) * size);
            if *a != suffix[i] { return false; }
            i += 1;
        }
        true
    }
    /// The list `n` times over.
    pub fn repeat(&self, n: usize) -> Vec<T> where T: Copy {
        let mut out = Vec::with_capacity(self.len * n);
        let size = __size_of::<T>();
        let mut k = 0;
        while k < n {
            let mut i = 0;
            while i < self.len { out.push(__read(self.ptr + i * size)); i += 1; }
            k += 1;
        }
        out
    }
    /// Removes consecutive elements with the same key, keeping the first.
    pub fn dedup_by_key<K: PartialEq, F: FnMut(&mut T) -> K>(&mut self, mut key: F) {
        if self.len < 2 { return; }
        let size = __size_of::<T>();
        let mut kept = 1;
        let mut last = key(__mut(self.ptr));
        let mut i = 1;
        while i < self.len {
            let k = key(__mut(self.ptr + i * size));
            if k != last {
                if kept != i { __copy(self.ptr + kept * size, self.ptr + i * size, size); }
                kept += 1;
                last = k;
            }
            i += 1;
        }
        self.len = kept;
    }
    /// The first element and the rest, if there is one.
    pub fn split_first(&self) -> Option<(&T, &[T])> {
        if self.len == 0 { return None; }
        let size = __size_of::<T>();
        Some((__ref(self.ptr), __slice_from(self.ptr + size, self.len - 1)))
    }
    /// The last element and the rest, if there is one.
    pub fn split_last(&self) -> Option<(&T, &[T])> {
        if self.len == 0 { return None; }
        let size = __size_of::<T>();
        Some((__ref(self.ptr + (self.len - 1) * size), __slice_from(self.ptr, self.len - 1)))
    }
    /// Copies `src`'s elements over these; the lengths must be the same.
    pub fn copy_from_slice(&mut self, src: &[T]) where T: Copy {
        if src.len() != self.len {
            panic!("source slice length ({}) does not match destination slice length ({})", src.len(), self.len);
        }
        let size = __size_of::<T>();
        let mut i = 0;
        while i < self.len { __write(self.ptr + i * size, src[i]); i += 1; }
    }
    /// A stable bottom-up merge sort: `less(a, b)` says `a` goes first.
    fn merge_sort<F: FnMut(&T, &T) -> bool>(&mut self, mut less: F) {
        let n = self.len;
        if n < 2 { return; }
        let size = __size_of::<T>();
        let buf = __alloc(__array_bytes::<T>(n), __align_of::<T>());
        let mut src = self.ptr;
        let mut dst = buf;
        let mut width = 1;
        while width < n {
            let mut lo = 0;
            while lo < n {
                let mid = if lo + width < n { lo + width } else { n };
                let hi = if lo + 2 * width < n { lo + 2 * width } else { n };
                let mut i = lo;
                let mut j = mid;
                let mut k = lo;
                while k < hi {
                    let right = j < hi && (i >= mid || less(__ref(src + j * size), __ref(src + i * size)));
                    if right { __copy(dst + k * size, src + j * size, size); j += 1; }
                    else { __copy(dst + k * size, src + i * size, size); i += 1; }
                    k += 1;
                }
                lo = hi;
            }
            let t = src;
            src = dst;
            dst = t;
            width *= 2;
        }
        if src != self.ptr { __copy(self.ptr, src, n * size); }
    }
    fn grow(&mut self) {
        let cap = if self.cap == 0 { 4 } else { self.cap * 2 };
        let ptr = __alloc(__array_bytes::<T>(cap), __align_of::<T>());
        __copy(ptr, self.ptr, self.len * __size_of::<T>());
        self.ptr = ptr;
        self.cap = cap;
    }
    /// The elements put together: lists into one list (`[[1], [2, 3]]`
    /// gives `[1, 2, 3]`), text into one `String`.
    pub fn concat(&self) -> T::Output where T: Concat { T::concat_parts(self) }
    /// Text put together with `sep` between: `["a", "b"].join(", ")` is
    /// `"a, b"`.
    pub fn join(&self, sep: &str) -> String where T: Join { T::join_parts(self, sep) }
}

/// What `concat` puts together: lists, into a list, and text, into a
/// `String`.
pub trait Concat {
    type Output;
    fn concat_parts(parts: &Vec<Self>) -> Self::Output;
}

impl<U: Clone> Concat for Vec<U> {
    type Output = Vec<U>;
    fn concat_parts(parts: &Vec<Vec<U>>) -> Vec<U> {
        let mut out = Vec::new();
        for p in parts.iter() { out.extend_from_slice(p); }
        out
    }
}

impl Concat for String {
    type Output = String;
    fn concat_parts(parts: &Vec<String>) -> String {
        let mut out = String::new();
        for p in parts.iter() { out.push_str(p); }
        out
    }
}

impl<'a> Concat for &'a str {
    type Output = String;
    fn concat_parts(parts: &Vec<&'a str>) -> String {
        let mut out = String::new();
        for p in parts.iter() { out.push_str(p); }
        out
    }
}

/// What `join` puts together with a separator: text.
pub trait Join {
    fn join_parts(parts: &Vec<Self>, sep: &str) -> String;
}

impl Join for String {
    fn join_parts(parts: &Vec<String>, sep: &str) -> String {
        let mut out = String::new();
        let mut first = true;
        for p in parts.iter() {
            if !first { out.push_str(sep); }
            out.push_str(p);
            first = false;
        }
        out
    }
}

impl<'a> Join for &'a str {
    fn join_parts(parts: &Vec<&'a str>, sep: &str) -> String {
        let mut out = String::new();
        let mut first = true;
        for p in parts.iter() {
            if !first { out.push_str(sep); }
            out.push_str(p);
            first = false;
        }
        out
    }
}

/// A value on the heap, owned by the box: `Box::new(value)`. A
/// `Box<dyn Trait>` holds any type implementing the trait. The memory is the
/// call's, so it's freed when the system returns.
#[lang = "box"]
pub struct Box<T> { ptr: usize }

impl<T> Box<T> {
    /// Moves `value` to the heap.
    pub fn new(value: T) -> Box<T> {
        let p = __alloc(__size_of::<T>(), __align_of::<T>());
        __write(p, value);
        __box(p)
    }
}


// Operators: `a + b` on a struct or enum calls `Add::add` of its impl, and
// so on. As in Rust's `std::ops`.
/// `a + b`.
pub trait Add<Rhs = Self> { type Output; fn add(self, rhs: Rhs) -> Self::Output; }
/// `a += b`.
pub trait AddAssign<Rhs = Self> { fn add_assign(&mut self, rhs: Rhs); }
/// `a - b`.
pub trait Sub<Rhs = Self> { type Output; fn sub(self, rhs: Rhs) -> Self::Output; }
/// `a -= b`.
pub trait SubAssign<Rhs = Self> { fn sub_assign(&mut self, rhs: Rhs); }
/// `a * b`.
pub trait Mul<Rhs = Self> { type Output; fn mul(self, rhs: Rhs) -> Self::Output; }
/// `a *= b`.
pub trait MulAssign<Rhs = Self> { fn mul_assign(&mut self, rhs: Rhs); }
/// `a / b`.
pub trait Div<Rhs = Self> { type Output; fn div(self, rhs: Rhs) -> Self::Output; }
/// `a /= b`.
pub trait DivAssign<Rhs = Self> { fn div_assign(&mut self, rhs: Rhs); }
/// `a % b`.
pub trait Rem<Rhs = Self> { type Output; fn rem(self, rhs: Rhs) -> Self::Output; }
/// `a %= b`.
pub trait RemAssign<Rhs = Self> { fn rem_assign(&mut self, rhs: Rhs); }
/// `a & b`.
pub trait BitAnd<Rhs = Self> { type Output; fn bitand(self, rhs: Rhs) -> Self::Output; }
/// `a &= b`.
pub trait BitAndAssign<Rhs = Self> { fn bitand_assign(&mut self, rhs: Rhs); }
/// `a | b`.
pub trait BitOr<Rhs = Self> { type Output; fn bitor(self, rhs: Rhs) -> Self::Output; }
/// `a |= b`.
pub trait BitOrAssign<Rhs = Self> { fn bitor_assign(&mut self, rhs: Rhs); }
/// `a ^ b`.
pub trait BitXor<Rhs = Self> { type Output; fn bitxor(self, rhs: Rhs) -> Self::Output; }
/// `a ^= b`.
pub trait BitXorAssign<Rhs = Self> { fn bitxor_assign(&mut self, rhs: Rhs); }
/// `a << b`.
pub trait Shl<Rhs = Self> { type Output; fn shl(self, rhs: Rhs) -> Self::Output; }
/// `a <<= b`.
pub trait ShlAssign<Rhs = Self> { fn shl_assign(&mut self, rhs: Rhs); }
/// `a >> b`.
pub trait Shr<Rhs = Self> { type Output; fn shr(self, rhs: Rhs) -> Self::Output; }
/// `a >>= b`.
pub trait ShrAssign<Rhs = Self> { fn shr_assign(&mut self, rhs: Rhs); }
/// `-a`.
pub trait Neg { type Output; fn neg(self) -> Self::Output; }
/// `!a`.
pub trait Not { type Output; fn not(self) -> Self::Output; }

// Memory intrinsics, for the prelude's own types. Code generation does
// these directly; their bodies never run.
#[intrinsic]
pub fn __alloc(size: usize, align: usize) -> usize;
/// 64 random bits from the host.
#[intrinsic]
pub fn __random() -> u64;
/// Calls `f`; `false` if it panicked (`std::panic::catch_unwind`).
#[intrinsic]
pub fn __catch<F: FnOnce()>(f: F) -> bool;
/// Ends the program with `code` (`std::process::exit`); the call traps.
#[intrinsic]
pub fn __exit(code: i32);
#[intrinsic]
pub fn __size_of<T>() -> usize;
#[intrinsic]
pub fn __align_of<T>() -> usize;
/// The size of `count` values of `T`; too many to address traps.
#[intrinsic]
pub fn __array_bytes<T>(count: usize) -> usize;
#[intrinsic]
pub fn __write<T>(addr: usize, value: T);
#[intrinsic]
pub fn __read<T>(addr: usize) -> T;
#[intrinsic]
pub fn __ref<'a, T>(addr: usize) -> &'a T;
#[intrinsic]
pub fn __mut<'a, T>(addr: usize) -> &'a mut T;
#[intrinsic]
pub fn __copy(dst: usize, src: usize, len: usize);
/// The box owning the value at `addr`.
#[intrinsic]
pub fn __box<T>(addr: usize) -> Box<T>;
/// The slice of `len` elements at `ptr`.
#[intrinsic]
pub fn __slice_from<'a, T>(ptr: usize, len: usize) -> &'a [T];
/// The slice of `len` elements at `ptr`, to change.
#[intrinsic]
pub fn __slice_from_mut<'a, T>(ptr: usize, len: usize) -> &'a mut [T];
// One WebAssembly instruction each, on `u32`/`u64` or `f32`/`f64`.
#[intrinsic]
pub fn __popcnt<T>(x: T) -> T;
#[intrinsic]
pub fn __clz<T>(x: T) -> T;
#[intrinsic]
pub fn __ctz<T>(x: T) -> T;
#[intrinsic]
pub fn __rotl<T>(x: T, n: T) -> T;
#[intrinsic]
pub fn __rotr<T>(x: T, n: T) -> T;
#[intrinsic]
pub fn __sqrt<T>(x: T) -> T;
#[intrinsic]
pub fn __fabs<T>(x: T) -> T;
#[intrinsic]
pub fn __floor<T>(x: T) -> T;
#[intrinsic]
pub fn __ceil<T>(x: T) -> T;
#[intrinsic]
pub fn __trunc<T>(x: T) -> T;
#[intrinsic]
pub fn __nearest<T>(x: T) -> T;
#[intrinsic]
pub fn __fmin<T>(a: T, b: T) -> T;
#[intrinsic]
pub fn __fmax<T>(a: T, b: T) -> T;
#[intrinsic]
pub fn __copysign<T>(x: T, sign: T) -> T;
/// The same bits as another type of the same size (`f32` <-> `u32`).
#[intrinsic]
pub fn __reinterpret<T, U>(x: T) -> U;
"#;

/// Bevy's types that every game provides to mods: the clock (filled from
/// Bevy's `Time` before each call), entities and commands. The plugin adds
/// these to the bindings it generates for the game's own types.
/// The Bevy declarations mods are compiled with: [`BEVY_TYPES`], and
/// Bevy's math types (`Vec2`, `Vec3`, `Vec4`, `Quat`) with glam's methods
/// and operators.
pub fn bevy_prelude() -> &'static str {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| {
        let mut text = BEVY_TYPES.to_owned();
        text.push_str(&vector("Vec2", &["x", "y"], "a 2D vector"));
        text.push_str(&vector("Vec3", &["x", "y", "z"], "a 3D vector"));
        text.push_str(&vector("Vec4", &["x", "y", "z", "w"], "a 4D vector"));
        text.push_str(QUAT);
        text
    })
}

/// Bevy's types that every game provides to mods: the clock, entities and
/// commands.
pub const BEVY_TYPES: &str = r#"
/// The game's clock (Bevy's `Time`).
pub struct Time { delta: f32, elapsed: f32 }
impl Time {
    /// Seconds since the previous frame.
    pub fn delta_secs(&self) -> f32 { self.delta }
    /// Seconds since the game started.
    pub fn elapsed_secs(&self) -> f32 { self.elapsed }
}

/// An entity (Bevy's `Entity`). Query it like a component, by value:
/// `Query<(Entity, &Health)>`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[lang = "entity"]
pub struct Entity { bits: u64 }

impl Entity {
    /// An entity that's never in the world: a stand-in until there's a
    /// real one.
    pub const PLACEHOLDER: Entity = Entity { bits: 1 };
}

/// Queues changes to the world (Bevy's `Commands`). They're applied after
/// the system returns.
pub struct Commands { unused: u8 }

/// Commands for one entity (Bevy's `EntityCommands`).
pub struct EntityCommands { entity: Entity }

impl Commands {
    /// Spawns an entity with a component, or a tuple of components.
    pub fn spawn<B>(&mut self, bundle: B) -> EntityCommands { panic!() }
    /// Commands for an existing entity.
    pub fn entity(&mut self, entity: Entity) -> EntityCommands { EntityCommands { entity } }
}

impl EntityCommands {
    /// The entity these commands are for.
    pub fn id(&self) -> Entity { self.entity }
    /// Adds a component, or a tuple of components (replacing ones it has).
    pub fn insert<B>(self, bundle: B) -> EntityCommands { panic!() }
    /// Removes the entity and its components.
    pub fn despawn(self) { panic!() }
}

/// Sends messages of type `M` (Bevy's `MessageWriter`). Systems that take a
/// `MessageReader<M>` see them; read them with `for m in reader.read()`.
pub struct MessageWriter<M> { unused: u8 }

impl<M> MessageWriter<M> {
    /// Sends a message. Like commands, it's sent after the system returns.
    pub fn write(&mut self, message: M) { panic!() }
}

/// The game, as a mod's `plugin` function sees it (Bevy's `App`).
#[lang = "app"]
pub struct App { unused: u8 }

impl App {
    /// Runs `systems` (one, a tuple, or `(a, b).chain()`) in `schedule`
    /// (`Startup`, which runs when the mod loads, `Update`, `PreUpdate`,
    /// `PostUpdate`, `FixedUpdate`, ...).
    pub fn add_systems<L, S>(&mut self, schedule: L, systems: S) -> &mut App { self }
    /// Adds the resource `R` with its default value (all zeros), unless the
    /// game already has one. `R` derives `Resource` and `Default`.
    pub fn init_resource<R>(&mut self) -> &mut App { self }
    /// Adds a resource, replacing the one of its type if there is one.
    pub fn insert_resource<R>(&mut self, resource: R) -> &mut App { self }
    /// Adds a message type (mods' message types need nothing else).
    pub fn add_message<M>(&mut self) -> &mut App { self }
}
"#;

/// The integer types: name, width in bits (`usize` is 32 bits on wasm32),
/// and whether they're signed.
/// `rand::random`, `rand::random_range` and `rand::random_bool`, on 64
/// random bits from the host at a time.
fn rand_module() -> String {
    let mut t = String::from(
        r#"
/// Random numbers, like the `rand` crate's: `rand::random::<f32>()`,
/// `rand::random_range(1..=6)`, `rand::random_bool(0.25)`. The game seeds
/// them.
pub mod rand {
    /// The types `random` makes: integers (any value), `f32` and `f64` (at
    /// least 0 and less than 1), and `bool`.
    pub trait Random { fn from_random_bits(bits: u64) -> Self; }
    /// The types `random_range` picks from: integers and floats.
    pub trait SampleUniform {
        fn sample_from_bits(low: Self, high: Self, inclusive: bool, bits: u64) -> Self;
    }
    /// A random value of type `T`.
    pub fn random<T: Random>() -> T { T::from_random_bits(super::__random()) }
    /// A random value in `range`, written in the call (`a..b` or `a..=b`).
    /// Stops the mod if the range is empty.
    #[lang = "random_range"]
    pub fn random_range<T: SampleUniform>(range: Range<T>) -> T { panic!() }
    /// What `random_range(low..high)` calls.
    #[lang = "sample_between"]
    pub fn sample_between<T: SampleUniform>(low: T, high: T, inclusive: bool) -> T {
        T::sample_from_bits(low, high, inclusive, super::__random())
    }
    /// `true` with probability `p` (from 0 to 1).
    pub fn random_bool(p: f64) -> bool { random::<f64>() < p }
    impl Random for bool { fn from_random_bits(bits: u64) -> bool { bits >> 63 == 1 } }
    impl Random for f32 {
        fn from_random_bits(bits: u64) -> f32 { (bits >> 40) as f32 * (1.0 / 16777216.0) }
    }
    impl Random for f64 {
        fn from_random_bits(bits: u64) -> f64 { (bits >> 11) as f64 * (1.0 / 9007199254740992.0) }
    }
"#,
    );
    for (ty, bits, signed) in INTEGERS {
        let unsigned = match (*ty, bits) {
            ("usize" | "isize", _) => "usize",
            (_, 8) => "u8",
            (_, 16) => "u16",
            (_, 32) => "u32",
            _ => "u64",
        };
        let _ = signed;
        t.push_str(&format!(
            r#"    impl Random for {ty} {{ fn from_random_bits(bits: u64) -> {ty} {{ bits as {ty} }} }}
    impl SampleUniform for {ty} {{
        fn sample_from_bits(low: {ty}, high: {ty}, inclusive: bool, bits: u64) -> {ty} {{
            if high < low || !inclusive && high == low {{ panic!("cannot sample empty range") }}
            let extra: u64 = if inclusive {{ 1 }} else {{ 0 }};
            let span = ((high as {unsigned}).wrapping_sub(low as {unsigned}) as u64).wrapping_add(extra);
            if span == 0 {{ return bits as {ty}; }}
            (low as {unsigned}).wrapping_add((bits % span) as {unsigned}) as {ty}
        }}
    }}
"#
        ));
    }
    for ty in ["f32", "f64"] {
        t.push_str(&format!(
            r#"    impl SampleUniform for {ty} {{
        fn sample_from_bits(low: {ty}, high: {ty}, inclusive: bool, bits: u64) -> {ty} {{
            if !(low < high || inclusive && low == high) {{ panic!("cannot sample empty range") }}
            low + (high - low) * {ty}::from_random_bits(bits)
        }}
    }}
"#
        ));
    }
    t.push_str("}\n");
    t
}

/// `Iterator`, its adapters, and ranges (`iter.ox`).
const ITERATORS: &str = include_str!("iter.ox");

/// `String`, `str`'s methods and their iterators.
const TEXT_PRELUDE: &str = include_str!("text.ox");
/// `std::fmt` and `std::cmp`, at Rust's paths.
const STD: &str = include_str!("std.ox");

/// `From` and `Into`, as in Rust's prelude. `x.into()` is the compiler's:
/// the target's `from` (Rust's blanket `impl<T, U: From<T>> Into<U> for T`).
const CONVERT: &str = r#"
/// Makes a value from another type's: `impl From<io::Error> for AppError`,
/// which `?` uses to convert errors, and `x.into()` too.
pub trait From<T> {
    fn from(value: T) -> Self;
}
/// Turns a value into another type's: `x.into()`, for any type with a
/// `From` for it.
pub trait Into<T> {
    fn into(self) -> T;
}
/// A conversion that can fail: `u8::try_from(300)` is an `Err`.
pub trait TryFrom<T> {
    type Error;
    fn try_from(value: T) -> Result<Self, Self::Error>;
}
/// `x.try_into()`: the other side of `TryFrom`.
pub trait TryInto<T> {
    type Error;
    fn try_into(self) -> Result<T, Self::Error>;
}
/// Why an integer didn't fit the type it was converted to: too big
/// (`PosOverflow`) or too small (`NegOverflow`), as Rust's `Debug` shows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TryFromIntError(IntErrorKind);
/// What was wrong with an integer.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum IntErrorKind { Empty, InvalidDigit, PosOverflow, NegOverflow, Zero }
"#;

/// Rust's lossless `From` conversions between primitive types (`i64::from(x)`
/// for an `i32`, `u32::from('a')`, `f64::from(1.5_f32)`).
fn primitive_conversions() -> String {
    const PAIRS: &[(&str, &[&str])] = &[
        (
            "u8",
            &[
                "u16", "u32", "u64", "usize", "i16", "i32", "i64", "isize", "f32", "f64", "char",
            ],
        ),
        ("u16", &["u32", "u64", "usize", "i32", "i64", "f32", "f64"]),
        ("u32", &["u64", "i64", "f64"]),
        ("i8", &["i16", "i32", "i64", "isize", "f32", "f64"]),
        ("i16", &["i32", "i64", "isize", "f32", "f64"]),
        ("i32", &["i64", "f64"]),
        ("f32", &["f64"]),
        ("char", &["u32", "u64"]),
        (
            "bool",
            &[
                "u8", "u16", "u32", "u64", "usize", "i8", "i16", "i32", "i64", "isize",
            ],
        ),
    ];
    let mut out = String::new();
    for (from, tos) in PAIRS {
        for to in *tos {
            // `bool` and `char` go through an integer, as Rust's casts allow.
            let value = match (*from, *to) {
                ("bool", _) => format!("v as u8 as {to}"),
                _ => format!("v as {to}"),
            };
            out.push_str(&format!(
                "impl From<{from}> for {to} {{ fn from(v: {from}) -> {to} {{ {value} }} }}\n"
            ));
        }
    }
    out
}

/// `TryFrom` between every two integer types, as Rust has it: `Err` when
/// the value doesn't fit. (`x.try_into()` goes through the target's
/// `try_from`, as `into` goes through `from`.)
fn integer_try_conversions() -> String {
    let mut out = String::new();
    for (from, _, _) in INTEGERS {
        for (to, _, _) in INTEGERS {
            if from == to {
                continue;
            }
            out.push_str(&format!(
                "impl TryFrom<{from}> for {to} {{ type Error = TryFromIntError; \
                 fn try_from(v: {from}) -> Result<{to}, TryFromIntError> {{ \
                 let r = v as {to}; if r as {from} == v && (v < 0) == (r < 0) {{ Ok(r) }} else if v < 0 {{ Err(TryFromIntError(IntErrorKind::NegOverflow)) }} else {{ Err(TryFromIntError(IntErrorKind::PosOverflow)) }} }} }}\n"
            ));
        }
    }
    out
}

/// `to_string` for numbers, `bool` and `char`, and `parse` for integers.
fn text_impls() -> String {
    let mut t = String::new();
    for ty in INTEGERS
        .iter()
        .map(|(ty, _, _)| *ty)
        .chain(["f32", "f64", "bool", "char"])
    {
        t += &format!(
            "\nimpl {ty} {{\n\
             /// The value as text, as `{{}}` shows it.\n\
             pub fn to_string(&self) -> String {{ format!(\"{{}}\", self) }}\n\
             }}\n"
        );
    }
    for (ty, _, signed) in INTEGERS {
        // A negative number is built downwards, so `MIN` fits.
        let (minus, accumulate) = if *signed {
            (
                "neg = first == 45;",
                format!(
                    "if neg {{\n\
                         if v < ({ty}::MIN + d) / r {{ return Err(ParseIntError::NegOverflow); }}\n\
                         v = v * r - d;\n\
                     }} else {{\n\
                         if v > ({ty}::MAX - d) / r {{ return Err(ParseIntError::PosOverflow); }}\n\
                         v = v * r + d;\n\
                     }}"
                ),
            )
        } else {
            (
                "if first == 45 { return Err(ParseIntError::InvalidDigit); }",
                format!(
                    "if v > ({ty}::MAX - d) / r {{ return Err(ParseIntError::PosOverflow); }}\n\
                     v = v * r + d;"
                ),
            )
        };
        t += &format!(
            "\nimpl FromStr for {ty} {{\n\
             type Err = ParseIntError;\n\
             fn from_str(s: &str) -> Result<{ty}, ParseIntError> {{ {ty}::from_str_radix(s, 10) }}\n\
             }}\n\
             impl {ty} {{\n\
             /// The number written in `s` in base `radix` (2 to 36; digits past 9 are\n\
             /// letters, either case), with an optional sign: `{ty}::from_str_radix(\"ff\", 16)`.\n\
             pub fn from_str_radix(s: &str, radix: u32) -> Result<{ty}, ParseIntError> {{\n\
                 if radix < 2 || radix > 36 {{ panic!(\"from_str_radix_int: must lie in the range `[2, 36]`\"); }}\n\
                 let r = radix as {ty};\n\
                 let p = __str_ptr(s);\n\
                 let n = __str_len(s);\n\
                 if n == 0 {{ return Err(ParseIntError::Empty); }}\n\
                 let mut i = 0;\n\
                 let mut neg = false;\n\
                 let first = text::byte(p);\n\
                 if first == 43 || first == 45 {{\n\
                     {minus}\n\
                     i = 1;\n\
                     if n == 1 {{ return Err(ParseIntError::InvalidDigit); }}\n\
                 }}\n\
                 let mut v: {ty} = 0;\n\
                 while i < n {{\n\
                     let b = text::byte(p + i);\n\
                     let digit: u32 = if b >= 48 && b <= 57 {{ (b - 48) as u32 }} else if b >= 97 && b <= 122 {{ (b - 87) as u32 }} else if b >= 65 && b <= 90 {{ (b - 55) as u32 }} else {{ 99 }};\n\
                     if digit >= radix {{ return Err(ParseIntError::InvalidDigit); }}\n\
                     let d = digit as {ty};\n\
                     {accumulate}\n\
                     i += 1;\n\
                 }}\n\
                 let _ = neg;\n\
                 Ok(v)\n\
             }}\n\
             }}\n"
        );
    }
    t
}

/// `Sum` and `Product` for a number type, and `Step` (ranges) for an
/// integer.
fn number_iter_impls(ty: &str, zero: &str, one: &str, integer: bool) -> String {
    let mut out = String::new();
    for (arg, value) in [(ty.to_owned(), "x"), (format!("&'a {ty}"), "*x")] {
        let lt = if value == "*x" { "<'a>" } else { "" };
        out.push_str(&format!(
            "impl{lt} Sum<{arg}> for {ty} {{ fn sum<I: Iterator<Item = {arg}>>(mut iter: I) -> {ty} {{ let mut s: {ty} = {zero}; while let Some(x) = iter.next() {{ s += {value}; }} s }} }}\n\
             impl{lt} Product<{arg}> for {ty} {{ fn product<I: Iterator<Item = {arg}>>(mut iter: I) -> {ty} {{ let mut p: {ty} = {one}; while let Some(x) = iter.next() {{ p *= {value}; }} p }} }}\n"
        ));
    }
    if integer {
        out.push_str(&format!(
            "impl Step for {ty} {{ \
             fn step(&mut self) -> {ty} {{ let v = *self; *self = v + 1; v }} \
             fn step_back(&mut self) -> {ty} {{ *self = *self - 1; *self }} \
             fn take_back(&mut self) -> {ty} {{ let v = *self; *self = v - 1; v }} \
             fn before(&self, end: &{ty}) -> bool {{ *self < *end }} \
             fn steps_to(&self, end: &{ty}) -> usize {{ \
             if *self < *end {{ (*end as i64 - *self as i64) as usize }} else {{ 0 }} }} }}\n"
        ));
    }
    out
}

const INTEGERS: &[(&str, u32, bool)] = &[
    ("u8", 8, false),
    ("u16", 16, false),
    ("u32", 32, false),
    ("u64", 64, false),
    ("usize", 32, false),
    ("i8", 8, true),
    ("i16", 16, true),
    ("i32", 32, true),
    ("i64", 64, true),
    ("isize", 32, true),
];

/// Rust's methods on an integer type, on the instructions for its width.
/// Narrower types are widened to `u32` first (zero-extended, so the bits
/// above the type's are 0).
fn integer_methods(ty: &str, bits: u32, signed: bool) -> String {
    let (wide, wide_bits) = if bits == 64 { ("u64", 64) } else { ("u32", 32) };
    let unsigned =
        format!("u{bits}").replace("u32", if ty.ends_with("size") { "usize" } else { "u32" });
    // The value's bits, zero-extended to the instruction's width.
    let bits_of = |v: &str| format!("({v} as {unsigned} as {wide})");
    let x = bits_of("self");
    let extra = wide_bits - bits;
    let rotate = if bits == wide_bits {
        format!(
            "    /// The bits shifted left by `n`, with the ones shifted out coming back in on the right.\n\
             pub fn rotate_left(self, n: u32) -> {ty} {{ __rotl({x}, n as {wide}) as {ty} }}\n\
             /// The bits shifted right by `n`, with the ones shifted out coming back in on the left.\n\
             pub fn rotate_right(self, n: u32) -> {ty} {{ __rotr({x}, n as {wide}) as {ty} }}\n"
        )
    } else {
        format!(
            "    /// The bits shifted left by `n`, with the ones shifted out coming back in on the right.\n\
             pub fn rotate_left(self, n: u32) -> {ty} {{ let n = n % {bits}; let x = {x}; ((x << n) | (x >> (({bits} - n) % {bits}))) as {ty} }}\n\
             /// The bits shifted right by `n`, with the ones shifted out coming back in on the left.\n\
             pub fn rotate_right(self, n: u32) -> {ty} {{ let n = n % {bits}; let x = {x}; ((x >> n) | (x << (({bits} - n) % {bits}))) as {ty} }}\n"
        )
    };
    let signed_methods = if signed {
        format!(
            "    /// The value without its sign. `{ty}::MIN.abs()` is `{ty}::MIN` (it wraps, like Rust's release builds).\n\
             pub fn abs(self) -> {ty} {{ if self < 0 {{ -self }} else {{ self }} }}\n\
             /// `-1`, `0` or `1`, by the sign.\n\
             pub fn signum(self) -> {ty} {{ if self < 0 {{ -1 }} else if self == 0 {{ 0 }} else {{ 1 }} }}\n\
             /// Whether it's greater than 0.\n\
             pub fn is_positive(self) -> bool {{ self > 0 }}\n\
             /// Whether it's less than 0.\n\
             pub fn is_negative(self) -> bool {{ self < 0 }}\n"
        )
    } else {
        "    /// Whether it's a power of two (exactly one bit set).\n\
         pub fn is_power_of_two(self) -> bool { self != 0 && (self & (self - 1)) == 0 }\n"
            .to_owned()
    };
    let checked = checked_methods(ty, bits, signed, &unsigned);
    format!(
        "\nimpl {ty} {{\n\
         /// The number of ones in its binary representation.\n\
         pub fn count_ones(self) -> u32 {{ __popcnt({x}) as u32 }}\n\
         /// The number of zeros in its binary representation.\n\
         pub fn count_zeros(self) -> u32 {{ {bits} - self.count_ones() }}\n\
         /// The number of zeros before the first one, from the most significant bit.\n\
         pub fn leading_zeros(self) -> u32 {{ __clz({x}) as u32 - {extra} }}\n\
         /// The number of zeros after the last one, from the least significant bit.\n\
         pub fn trailing_zeros(self) -> u32 {{ if self == 0 {{ {bits} }} else {{ __ctz({x}) as u32 }} }}\n\
         /// The number of ones before the first zero, from the most significant bit.\n\
         pub fn leading_ones(self) -> u32 {{ (!self).leading_zeros() }}\n\
         /// The number of ones after the last zero, from the least significant bit.\n\
         pub fn trailing_ones(self) -> u32 {{ (!self).trailing_zeros() }}\n\
         {rotate}\
         /// `self` to the power `exp`. Overflow wraps, like Rust's release builds.\n\
         pub fn pow(self, exp: u32) -> {ty} {{\n\
             let mut base = self; let mut exp = exp; let mut acc: {ty} = 1;\n\
             while exp > 0 {{ if exp & 1 == 1 {{ acc = acc * base; }} exp = exp >> 1; if exp > 0 {{ base = base * base; }} }}\n\
             acc\n\
         }}\n\
         /// The smaller of the two.\n\
         pub fn min(self, other: {ty}) -> {ty} {{ if other < self {{ other }} else {{ self }} }}\n\
         /// The larger of the two.\n\
         pub fn max(self, other: {ty}) -> {ty} {{ if other < self {{ self }} else {{ other }} }}\n\
         /// The value limited to `min..=max`. Stops the mod (traps) if `min > max`.\n\
         pub fn clamp(self, min: {ty}, max: {ty}) -> {ty} {{ if min > max {{ panic!() }} if self < min {{ min }} else if self > max {{ max }} else {{ self }} }}\n\
         /// Addition that wraps around on overflow.\n\
         pub fn wrapping_add(self, rhs: {ty}) -> {ty} {{ self + rhs }}\n\
         /// Subtraction that wraps around on overflow.\n\
         pub fn wrapping_sub(self, rhs: {ty}) -> {ty} {{ self - rhs }}\n\
         /// Multiplication that wraps around on overflow.\n\
         pub fn wrapping_mul(self, rhs: {ty}) -> {ty} {{ self * rhs }}\n\
         {signed_methods}\
         {checked}\
         }}\n"
    )
}

/// Rust's checked, saturating, overflowing and Euclidean arithmetic, and
/// byte conversions, for an integer type (`unsigned` is the unsigned type
/// of its width). Plain arithmetic wraps, so these find overflow from the
/// wrapped result.
fn checked_methods(ty: &str, bits: u32, signed: bool, unsigned: &str) -> String {
    let n = (bits / 8) as usize;
    let le: Vec<String> = (0..n)
        .map(|i| format!("(self >> {}) as u8", i * 8))
        .collect();
    let be: Vec<String> = (0..n)
        .rev()
        .map(|i| format!("(self >> {}) as u8", i * 8))
        .collect();
    let from_le: Vec<String> = (0..n)
        .map(|i| format!("((bytes[{i}] as {unsigned}) << {})", i * 8))
        .collect();
    let from_be: Vec<String> = (0..n)
        .map(|i| format!("((bytes[{}] as {unsigned}) << {})", n - 1 - i, i * 8))
        .collect();
    let (le, be, from_le, from_be) = (
        le.join(", "),
        be.join(", "),
        from_le.join(" | "),
        from_be.join(" | "),
    );
    let mut out = format!(
        "    /// The bytes, least significant first.\n\
         pub fn to_le_bytes(self) -> [u8; {n}] {{ [{le}] }}\n\
         /// The bytes, most significant first.\n\
         pub fn to_be_bytes(self) -> [u8; {n}] {{ [{be}] }}\n\
         /// The bytes in this machine's order (WebAssembly's: least significant first).\n\
         pub fn to_ne_bytes(self) -> [u8; {n}] {{ self.to_le_bytes() }}\n\
         /// The number whose bytes, least significant first, are `bytes`.\n\
         pub fn from_le_bytes(bytes: [u8; {n}]) -> {ty} {{ ({from_le}) as {ty} }}\n\
         /// The number whose bytes, most significant first, are `bytes`.\n\
         pub fn from_be_bytes(bytes: [u8; {n}]) -> {ty} {{ ({from_be}) as {ty} }}\n\
         /// The number whose bytes, in this machine's order, are `bytes`.\n\
         pub fn from_ne_bytes(bytes: [u8; {n}]) -> {ty} {{ {ty}::from_le_bytes(bytes) }}\n\
         /// The sum, or `None` if it overflows.\n\
         pub fn checked_add(self, rhs: {ty}) -> Option<{ty}> {{ let r = self.wrapping_add(rhs); if {add_over} {{ None }} else {{ Some(r) }} }}\n\
         /// The difference, or `None` if it overflows.\n\
         pub fn checked_sub(self, rhs: {ty}) -> Option<{ty}> {{ let r = self.wrapping_sub(rhs); if {sub_over} {{ None }} else {{ Some(r) }} }}\n\
         /// The product, or `None` if it overflows.\n\
         pub fn checked_mul(self, rhs: {ty}) -> Option<{ty}> {{\n\
             if self == 0 || rhs == 0 {{ return Some(0); }}\n\
             {mul_min}\
             let r = self.wrapping_mul(rhs);\n\
             if r / rhs != self {{ None }} else {{ Some(r) }}\n\
         }}\n\
         /// The quotient, or `None` for a zero divisor{div_note}.\n\
         pub fn checked_div(self, rhs: {ty}) -> Option<{ty}> {{ if rhs == 0 {div_min}{{ None }} else {{ Some(self / rhs) }} }}\n\
         /// The remainder, or `None` for a zero divisor{div_note}.\n\
         pub fn checked_rem(self, rhs: {ty}) -> Option<{ty}> {{ if rhs == 0 {div_min}{{ None }} else {{ Some(self % rhs) }} }}\n\
         /// `self` to the power `exp`, or `None` if it overflows.\n\
         pub fn checked_pow(self, exp: u32) -> Option<{ty}> {{\n\
             let mut acc: {ty} = 1;\n\
             let mut i = 0;\n\
             while i < exp {{ acc = match acc.checked_mul(self) {{ Some(v) => v, None => return None }}; i += 1; }}\n\
             Some(acc)\n\
         }}\n\
         /// The sum, stopping at the type's bounds.\n\
         pub fn saturating_add(self, rhs: {ty}) -> {ty} {{ match self.checked_add(rhs) {{ Some(v) => v, None => {add_sat} }} }}\n\
         /// The difference, stopping at the type's bounds.\n\
         pub fn saturating_sub(self, rhs: {ty}) -> {ty} {{ match self.checked_sub(rhs) {{ Some(v) => v, None => {sub_sat} }} }}\n\
         /// The product, stopping at the type's bounds.\n\
         pub fn saturating_mul(self, rhs: {ty}) -> {ty} {{ match self.checked_mul(rhs) {{ Some(v) => v, None => {mul_sat} }} }}\n\
         /// The wrapped sum, and whether it overflowed.\n\
         pub fn overflowing_add(self, rhs: {ty}) -> ({ty}, bool) {{ (self.wrapping_add(rhs), self.checked_add(rhs).is_none()) }}\n\
         /// The wrapped difference, and whether it overflowed.\n\
         pub fn overflowing_sub(self, rhs: {ty}) -> ({ty}, bool) {{ (self.wrapping_sub(rhs), self.checked_sub(rhs).is_none()) }}\n\
         /// The wrapped product, and whether it overflowed.\n\
         pub fn overflowing_mul(self, rhs: {ty}) -> ({ty}, bool) {{ (self.wrapping_mul(rhs), self.checked_mul(rhs).is_none()) }}\n\
         /// The negation, wrapping around (`MIN` stays `MIN`).\n\
         pub fn wrapping_neg(self) -> {ty} {{ ({ty}::MIN ^ {ty}::MIN).wrapping_sub(self) }}\n\
         /// The distance between the two, always positive.\n\
         pub fn abs_diff(self, other: {ty}) -> {unsigned} {{ if self > other {{ (self as {unsigned}).wrapping_sub(other as {unsigned}) }} else {{ (other as {unsigned}).wrapping_sub(self as {unsigned}) }} }}\n\
         /// The base-2 logarithm, rounded down. Panics for 0{neg_note}.\n\
         pub fn ilog2(self) -> u32 {{ if self <= 0 {{ panic!(\"argument of integer logarithm must be positive\"); }} {bits} - 1 - self.leading_zeros() }}\n\
         /// The base-10 logarithm, rounded down. Panics for 0{neg_note}.\n\
         pub fn ilog10(self) -> u32 {{ if self <= 0 {{ panic!(\"argument of integer logarithm must be positive\"); }} let mut v = self; let mut n = 0; while v >= 10 {{ v = v / 10; n += 1; }} n }}\n\
         /// The quotient rounded so that the remainder is never negative.\n\
         pub fn div_euclid(self, rhs: {ty}) -> {ty} {{ let q = self / rhs; if self % rhs < 0 {{ if rhs > 0 {{ q - 1 }} else {{ q + 1 }} }} else {{ q }} }}\n\
         /// The remainder, never negative: `(-7i32).rem_euclid(3)` is 2.\n\
         pub fn rem_euclid(self, rhs: {ty}) -> {ty} {{ let r = self % rhs; if r < 0 {{ if rhs < 0 {{ r.wrapping_sub(rhs) }} else {{ r.wrapping_add(rhs) }} }} else {{ r }} }}\n",
        add_over = if signed {
            "((self ^ r) & (rhs ^ r)) < 0"
        } else {
            "r < self"
        },
        sub_over = if signed {
            "((self ^ rhs) & (self ^ r)) < 0"
        } else {
            "rhs > self"
        },
        mul_min = if signed {
            format!(
                "if (self == -1 && rhs == {ty}::MIN) || (rhs == -1 && self == {ty}::MIN) {{ return None; }}\n"
            )
        } else {
            String::new()
        },
        div_min = if signed {
            format!("|| (self == {ty}::MIN && rhs == -1) ")
        } else {
            String::new()
        },
        div_note = if signed { " or for `MIN / -1`" } else { "" },
        add_sat = if signed {
            format!("if rhs > 0 {{ {ty}::MAX }} else {{ {ty}::MIN }}")
        } else {
            format!("{ty}::MAX")
        },
        sub_sat = if signed {
            format!("if rhs < 0 {{ {ty}::MAX }} else {{ {ty}::MIN }}")
        } else {
            "0".to_owned()
        },
        mul_sat = if signed {
            format!("if (self < 0) != (rhs < 0) {{ {ty}::MIN }} else {{ {ty}::MAX }}")
        } else {
            format!("{ty}::MAX")
        },
        neg_note = if signed { " and negative numbers" } else { "" },
    );
    if signed {
        out += &format!(
            "    /// The negation, or `None` for `MIN`.\n\
             pub fn checked_neg(self) -> Option<{ty}> {{ if self == {ty}::MIN {{ None }} else {{ Some(-self) }} }}\n\
             /// The absolute value, or `None` for `MIN`.\n\
             pub fn checked_abs(self) -> Option<{ty}> {{ if self == {ty}::MIN {{ None }} else {{ Some(self.abs()) }} }}\n\
             /// The absolute value, as the unsigned type (so `MIN` fits).\n\
             pub fn unsigned_abs(self) -> {unsigned} {{ self.wrapping_abs() as {unsigned} }}\n\
             /// The absolute value, wrapping (`MIN` stays `MIN`).\n\
             pub fn wrapping_abs(self) -> {ty} {{ if self < 0 {{ self.wrapping_neg() }} else {{ self }} }}\n"
        );
    } else {
        out += &format!(
            "    /// The negation, or `None` unless it's 0.\n\
             pub fn checked_neg(self) -> Option<{ty}> {{ if self == 0 {{ Some(0) }} else {{ None }} }}\n\
             /// The smallest power of two at least `self` (wrapping to 0 past the largest).\n\
             pub fn next_power_of_two(self) -> {ty} {{ if self <= 1 {{ return 1; }} let s = {bits} - (self - 1).leading_zeros(); if s >= {bits} {{ 0 }} else {{ (1 as {ty}) << s }} }}\n\
             /// The smallest power of two at least `self`, or `None` if it doesn't fit.\n\
             pub fn checked_next_power_of_two(self) -> Option<{ty}> {{ let p = self.next_power_of_two(); if p == 0 {{ None }} else {{ Some(p) }} }}\n"
        );
    }
    out += &format!(
        "    /// `self << n`, with `n` taken modulo the width.\n\
         pub fn wrapping_shl(self, n: u32) -> {ty} {{ self << (n % {bits}) }}\n\
         /// `self >> n`, with `n` taken modulo the width.\n\
         pub fn wrapping_shr(self, n: u32) -> {ty} {{ self >> (n % {bits}) }}\n"
    );
    out
}

/// Rust's methods on a float type. Where WebAssembly's instruction differs
/// from Rust's method (`min`, `max` and NaN; `round`), the method does what
/// Rust's does. Not here yet: `mul_add` (it must round once, and
/// WebAssembly has no fused multiply-add), and functions that need a math
/// library (`sin`, `exp`, `powf`, ...).
fn float_methods(ty: &str, bits: &str) -> String {
    let (max, min_positive, epsilon) = if ty == "f32" {
        (
            "3.40282347e38_f32",
            "1.17549435e-38_f32",
            "1.1920929e-7_f32",
        )
    } else {
        (
            "1.7976931348623157e308_f64",
            "2.2250738585072014e-308_f64",
            "2.220446049250313e-16_f64",
        )
    };
    format!(
        "\nimpl {ty} {{\n\
         /// The largest finite value.\n\
         pub const MAX: {ty} = {max};\n\
         /// The smallest finite value (the most negative).\n\
         pub const MIN: {ty} = -{max};\n\
         /// The smallest positive normal value.\n\
         pub const MIN_POSITIVE: {ty} = {min_positive};\n\
         /// The difference between 1.0 and the next larger value.\n\
         pub const EPSILON: {ty} = {epsilon};\n\
         /// Infinity (∞).\n\
         pub const INFINITY: {ty} = 1.0 / 0.0;\n\
         /// Negative infinity (−∞).\n\
         pub const NEG_INFINITY: {ty} = -1.0 / 0.0;\n\
         /// Not a number.\n\
         pub const NAN: {ty} = 0.0 / 0.0;\n\
         /// The square root. Negative numbers give NaN.\n\
         pub fn sqrt(self) -> {ty} {{ __sqrt(self) }}\n\
         /// The value without its sign.\n\
         pub fn abs(self) -> {ty} {{ __fabs(self) }}\n\
         /// The largest integer less than or equal to it.\n\
         pub fn floor(self) -> {ty} {{ __floor(self) }}\n\
         /// The smallest integer greater than or equal to it.\n\
         pub fn ceil(self) -> {ty} {{ __ceil(self) }}\n\
         /// The integer part, rounding toward zero.\n\
         pub fn trunc(self) -> {ty} {{ __trunc(self) }}\n\
         /// The part after the point: `self - self.trunc()`.\n\
         pub fn fract(self) -> {ty} {{ self - __trunc(self) }}\n\
         /// The nearest integer, rounding halves away from zero (`2.5` gives `3.0`).\n\
         pub fn round(self) -> {ty} {{ let t = __trunc(self); if __fabs(self - t) >= 0.5 {{ t + __copysign(1.0, self) }} else {{ t }} }}\n\
         /// The nearest integer, rounding halves to the even one (`2.5` gives `2.0`).\n\
         pub fn round_ties_even(self) -> {ty} {{ __nearest(self) }}\n\
         /// The value with the sign of `sign`.\n\
         pub fn copysign(self, sign: {ty}) -> {ty} {{ __copysign(self, sign) }}\n\
         /// `1.0` for positive numbers (and `+0.0`), `-1.0` for negative ones (and `-0.0`), NaN for NaN.\n\
         pub fn signum(self) -> {ty} {{ if self.is_nan() {{ self }} else {{ __copysign(1.0, self) }} }}\n\
         /// The smaller of the two. If one is NaN, the other.\n\
         pub fn min(self, other: {ty}) -> {ty} {{ if self.is_nan() {{ other }} else if other.is_nan() {{ self }} else {{ __fmin(self, other) }} }}\n\
         /// The larger of the two. If one is NaN, the other.\n\
         pub fn max(self, other: {ty}) -> {ty} {{ if self.is_nan() {{ other }} else if other.is_nan() {{ self }} else {{ __fmax(self, other) }} }}\n\
         /// The value limited to `min..=max`. Stops the mod (traps) unless `min <= max`.\n\
         pub fn clamp(self, min: {ty}, max: {ty}) -> {ty} {{ if !(min <= max) {{ panic!() }} let mut x = self; if x < min {{ x = min; }} if x > max {{ x = max; }} x }}\n\
         /// Whether it's NaN.\n\
         pub fn is_nan(self) -> bool {{ self != self }}\n\
         /// Whether it's neither infinite nor NaN.\n\
         pub fn is_finite(self) -> bool {{ self - self == 0.0 }}\n\
         /// Whether it's positive or negative infinity.\n\
         pub fn is_infinite(self) -> bool {{ !self.is_nan() && !self.is_finite() }}\n\
         /// Whether the sign bit is clear (including `+0.0` and some NaNs).\n\
         pub fn is_sign_positive(self) -> bool {{ !self.is_sign_negative() }}\n\
         /// Whether the sign bit is set (including `-0.0` and some NaNs).\n\
         pub fn is_sign_negative(self) -> bool {{ __copysign(1.0, self) < 0.0 }}\n\
         /// `1.0 / self`.\n\
         pub fn recip(self) -> {ty} {{ 1.0 / self }}\n\
         /// `self * a + b`, with the product's rounding error kept (WebAssembly has no\n\
         /// fused multiply-add instruction).\n\
         pub fn mul_add(self, a: {ty}, b: {ty}) -> {ty} {{ {mul_add} }}\n\
         /// Radians to degrees.\n\
         pub fn to_degrees(self) -> {ty} {{ self * (180.0 / 3.14159265358979323846264338327950288) }}\n\
         /// Degrees to radians.\n\
         pub fn to_radians(self) -> {ty} {{ self * (3.14159265358979323846264338327950288 / 180.0) }}\n\
         /// `self` to the integer power `n`.\n\
         pub fn powi(self, n: i32) -> {ty} {{\n\
             let mut base = if n < 0 {{ 1.0 / self }} else {{ self }}; let mut exp = if n < 0 {{ (-(n as i64)) as u32 }} else {{ n as u32 }}; let mut acc: {ty} = 1.0;\n\
             while exp > 0 {{ if exp & 1 == 1 {{ acc = acc * base; }} exp = exp >> 1; if exp > 0 {{ base = base * base; }} }}\n\
             acc\n\
         }}\n\
         /// Its bits, as an integer.\n\
         pub fn to_bits(self) -> {bits} {{ __reinterpret(self) }}\n\
         /// The float with these bits.\n\
         pub fn from_bits(v: {bits}) -> {ty} {{ __reinterpret(v) }}\n\
         /// IEEE 754's total order: `-NaN < -inf < .. < -0.0 < 0.0 < .. < inf < NaN`,\n\
         /// so floats can be sorted with `sort_by(|a, b| a.total_cmp(b))`.\n\
         pub fn total_cmp(&self, other: &{ty}) -> std::cmp::Ordering {{\n\
             let mut l = self.to_bits() as {signed}; let mut r = other.to_bits() as {signed};\n\
             l = l ^ ((((l >> {top}) as {bits}) >> 1) as {signed}); r = r ^ ((((r >> {top}) as {bits}) >> 1) as {signed});\n\
             l.cmp(&r)\n\
         }}\n\
         }}\n",
        mul_add = if ty == "f32" {
            // Exact in `f64`: the product of two `f32`s fits.
            "((self as f64) * (a as f64) + (b as f64)) as f32"
        } else {
            // Dekker's product and Knuth's sum: the product's rounding
            // error, then the sum's.
            "let p = self * a; if !p.is_finite() || !b.is_finite() || p == 0.0 { return p + b; } \
             let c = 134217729.0; let s1 = self * c; let xh = s1 - (s1 - self); let xl = self - xh; \
             let s2 = a * c; let yh = s2 - (s2 - a); let yl = a - yh; \
             let e = ((xh * yh - p) + xh * yl + xl * yh) + xl * yl; \
             let s = p + b; let bb = s - p; let t = (p - (s - bb)) + (b - bb); s + (t + e)"
        },
        signed = if bits == "u32" { "i32" } else { "i64" },
        top = if bits == "u32" { 31 } else { 63 },
    )
}

/// The math functions WebAssembly has no instructions for (`sin`, `exp`,
/// `ln`, `powf`, ...), written in Oxeon for `f64`.
const LIBM: &str = include_str!("libm.ox");

/// The `f32` math functions: computed in `f64`, then rounded.
fn f32_libm() -> String {
    let mut text = String::from("\nimpl f32 {\n");
    for name in [
        "sin", "cos", "tan", "asin", "acos", "atan", "exp", "exp2", "exp_m1", "ln", "log2",
        "log10", "ln_1p", "cbrt", "sinh", "cosh", "tanh", "asinh", "acosh", "atanh",
    ] {
        text.push_str(&format!(
            "    /// Like `f64::{name}`, rounded to `f32`.\n    pub fn {name}(self) -> f32 {{ (self as f64).{name}() as f32 }}\n"
        ));
    }
    for (name, other) in [
        ("atan2", "other"),
        ("powf", "n"),
        ("hypot", "other"),
        ("log", "base"),
    ] {
        text.push_str(&format!(
            "    /// Like `f64::{name}`, rounded to `f32`.\n    pub fn {name}(self, {other}: f32) -> f32 {{ (self as f64).{name}({other} as f64) as f32 }}\n"
        ));
    }
    text.push_str(
        "    /// The sine and the cosine, together.\n    pub fn sin_cos(self) -> (f32, f32) { (self.sin(), self.cos()) }\n}\n",
    );
    text
}

/// Bevy's (glam's) vector type `name` with fields `fields`: the methods and
/// operators glam has, with its names.
// Every line is a `format!` template, those without arguments too, so they
// read the same.
#[allow(clippy::useless_format)]
fn vector(name: &str, fields: &[&str], what: &str) -> String {
    let n = fields.len();
    let each = |f: &dyn Fn(&str) -> String, sep: &str| {
        fields.iter().map(|c| f(c)).collect::<Vec<_>>().join(sep)
    };
    let all = |v: &str| format!("{name} {{ {} }}", each(&|c| format!("{c}: {v}"), ", "));
    let unit = |axis: &str, v: &str| {
        format!(
            "{name} {{ {} }}",
            each(
                &|c| format!("{c}: {}", if c == axis { v } else { "0.0" }),
                ", "
            )
        )
    };
    let params = each(&|c| format!("{c}: f32"), ", ");
    let map = |f: &str| {
        format!(
            "{name} {{ {} }}",
            each(&|c| format!("{c}: self.{c}.{f}()"), ", ")
        )
    };
    let zip = |op: &str| {
        format!(
            "{name} {{ {} }}",
            each(&|c| format!("{c}: self.{c} {op} rhs.{c}"), ", ")
        )
    };
    let zip_scalar = |op: &str| {
        format!(
            "{name} {{ {} }}",
            each(&|c| format!("{c}: self.{c} {op} rhs"), ", ")
        )
    };
    let scalar_zip = |op: &str| {
        format!(
            "{name} {{ {} }}",
            each(&|c| format!("{c}: self {op} rhs.{c}"), ", ")
        )
    };
    let zip_fn = |f: &str| {
        format!(
            "{name} {{ {} }}",
            each(&|c| format!("{c}: self.{c}.{f}(rhs.{c})"), ", ")
        )
    };
    let upper = |c: &str| c.to_uppercase();
    // Its lang item: `vec2`, `vec3`, `vec4`.
    let lang = name.to_lowercase();
    let mut t = format!(
        "\n/// Bevy's `{name}` (glam's): {what}.\n#[derive(Clone, Copy, Debug, PartialEq)]\n#[lang = \"{lang}\"]\npub struct {name} {{ {} }}\n\nimpl {name} {{\n",
        each(&|c| format!("pub {c}: f32"), ", ")
    );
    t += &format!(
        "    /// All zeros.\n    pub const ZERO: {name} = {};\n",
        all("0.0")
    );
    t += &format!(
        "    /// All ones.\n    pub const ONE: {name} = {};\n",
        all("1.0")
    );
    t += &format!(
        "    /// All negative ones.\n    pub const NEG_ONE: {name} = {};\n",
        all("-1.0")
    );
    for c in fields {
        t += &format!(
            "    /// A unit vector along the {c} axis.\n    pub const {}: {name} = {};\n",
            upper(c),
            unit(c, "1.0")
        );
        t += &format!(
            "    /// A unit vector along the negative {c} axis.\n    pub const NEG_{}: {name} = {};\n",
            upper(c),
            unit(c, "-1.0")
        );
    }
    t += &format!(
        "    /// A vector with these components.\n    pub const fn new({params}) -> {name} {{ {name} {{ {} }} }}\n",
        fields.join(", ")
    );
    t += &format!(
        "    /// A vector with every component `v`.\n    pub const fn splat(v: f32) -> {name} {{ {} }}\n",
        all("v")
    );
    t += &format!(
        "    /// The dot product.\n    pub fn dot(self, rhs: {name}) -> f32 {{ {} }}\n",
        each(&|c| format!("self.{c} * rhs.{c}"), " + ")
    );
    t += &format!(
        "    /// The squared length (cheaper than `length`).\n    pub fn length_squared(self) -> f32 {{ self.dot(self) }}\n"
    );
    t += &format!(
        "    /// The length.\n    pub fn length(self) -> f32 {{ self.length_squared().sqrt() }}\n"
    );
    t += &format!(
        "    /// `1.0 / length`.\n    pub fn length_recip(self) -> f32 {{ 1.0 / self.length() }}\n"
    );
    t += &format!(
        "    /// The distance to `rhs`.\n    pub fn distance(self, rhs: {name}) -> f32 {{ (self - rhs).length() }}\n"
    );
    t += &format!(
        "    /// The squared distance to `rhs`.\n    pub fn distance_squared(self, rhs: {name}) -> f32 {{ (self - rhs).length_squared() }}\n"
    );
    t += &format!(
        "    /// The vector with length 1 in the same direction. NaN for a zero vector.\n    pub fn normalize(self) -> {name} {{ self * self.length_recip() }}\n"
    );
    t += &format!(
        "    /// The vector with length 1 in the same direction, or zero if it can't be normalized.\n    pub fn normalize_or_zero(self) -> {name} {{ let r = self.length_recip(); if r.is_finite() && r > 0.0 {{ self * r }} else {{ {name}::ZERO }} }}\n"
    );
    t += &format!(
        "    /// The vector with length 1 in the same direction, or `None` if it can't be normalized.\n    pub fn try_normalize(self) -> Option<{name}> {{ let r = self.length_recip(); if r.is_finite() && r > 0.0 {{ Some(self * r) }} else {{ None }} }}\n"
    );
    t += &format!(
        "    /// Whether the length is 1 (within 2e-4 of its square).\n    pub fn is_normalized(self) -> bool {{ (self.length_squared() - 1.0).abs() <= 2e-4 }}\n"
    );
    t += &format!(
        "    /// The point a fraction `s` of the way to `rhs`.\n    pub fn lerp(self, rhs: {name}, s: f32) -> {name} {{ self + (rhs - self) * s }}\n"
    );
    t += &format!(
        "    /// Moves toward `rhs` by at most `d`.\n    pub fn move_towards(&self, rhs: {name}, d: f32) -> {name} {{ let a = rhs - *self; let len = a.length(); if len <= d || len <= 1e-4 {{ rhs }} else {{ *self + a / len * d }} }}\n"
    );
    t += &format!(
        "    /// The component-wise minimum.\n    pub fn min(self, rhs: {name}) -> {name} {{ {} }}\n",
        zip_fn("min")
    );
    t += &format!(
        "    /// The component-wise maximum.\n    pub fn max(self, rhs: {name}) -> {name} {{ {} }}\n",
        zip_fn("max")
    );
    t += &format!(
        "    /// Each component limited to `min..=max`.\n    pub fn clamp(self, min: {name}, max: {name}) -> {name} {{ self.max(min).min(max) }}\n"
    );
    t += &format!(
        "    /// The vector, shortened to at most `max` long.\n    pub fn clamp_length_max(self, max: f32) -> {name} {{ let l2 = self.length_squared(); if l2 > max * max {{ self * (max / l2.sqrt()) }} else {{ self }} }}\n"
    );
    t += &format!(
        "    /// The vector, with its length limited to `min..=max`.\n    pub fn clamp_length(self, min: f32, max: f32) -> {name} {{ let l2 = self.length_squared(); if l2 < min * min {{ self * (min / l2.sqrt()) }} else if l2 > max * max {{ self * (max / l2.sqrt()) }} else {{ self }} }}\n"
    );
    for f in [
        "abs", "signum", "floor", "ceil", "round", "trunc", "fract", "recip",
    ] {
        t += &format!(
            "    /// `{f}` of each component.\n    pub fn {f}(self) -> {name} {{ {} }}\n",
            map(f)
        );
    }
    t += &format!(
        "    /// The smallest component.\n    pub fn min_element(self) -> f32 {{ {} }}\n",
        fields[1..]
            .iter()
            .fold(format!("self.{}", fields[0]), |acc, c| format!(
                "{acc}.min(self.{c})"
            ))
    );
    t += &format!(
        "    /// The largest component.\n    pub fn max_element(self) -> f32 {{ {} }}\n",
        fields[1..]
            .iter()
            .fold(format!("self.{}", fields[0]), |acc, c| format!(
                "{acc}.max(self.{c})"
            ))
    );
    t += &format!(
        "    /// The sum of the components.\n    pub fn element_sum(self) -> f32 {{ {} }}\n",
        each(&|c| format!("self.{c}"), " + ")
    );
    t += &format!(
        "    /// The product of the components.\n    pub fn element_product(self) -> f32 {{ {} }}\n",
        each(&|c| format!("self.{c}"), " * ")
    );
    t += &format!(
        "    /// Whether each component is within `max_abs_diff` of `rhs`'s.\n    pub fn abs_diff_eq(self, rhs: {name}, max_abs_diff: f32) -> bool {{ {} }}\n",
        each(
            &|c| format!("(self.{c} - rhs.{c}).abs() <= max_abs_diff"),
            " && "
        )
    );
    t += &format!(
        "    /// Whether every component is finite.\n    pub fn is_finite(self) -> bool {{ {} }}\n",
        each(&|c| format!("self.{c}.is_finite()"), " && ")
    );
    t += &format!(
        "    /// Whether any component is NaN.\n    pub fn is_nan(self) -> bool {{ {} }}\n",
        each(&|c| format!("self.{c}.is_nan()"), " || ")
    );
    t += &format!(
        "    /// The part of the vector along `rhs`.\n    pub fn project_onto(self, rhs: {name}) -> {name} {{ rhs * (self.dot(rhs) / rhs.dot(rhs)) }}\n"
    );
    t += &format!(
        "    /// The part of the vector at right angles to `rhs`.\n    pub fn reject_from(self, rhs: {name}) -> {name} {{ self - self.project_onto(rhs) }}\n"
    );
    t += &format!(
        "    /// The vector reflected off a surface with this `normal` (length 1).\n    pub fn reflect(self, normal: {name}) -> {name} {{ self - normal * (2.0 * self.dot(normal)) }}\n"
    );
    t += &format!(
        "    /// The angle to `rhs`, in radians in `[0, pi]`.\n    pub fn angle_between(self, rhs: {name}) -> f32 {{ (self.dot(rhs) / (self.length_squared() * rhs.length_squared()).sqrt()).clamp(-1.0, 1.0).acos() }}\n"
    );
    match n {
        2 => {
            t += "    /// The vector rotated a quarter turn counterclockwise.\n    pub fn perp(self) -> Vec2 { Vec2 { x: -self.y, y: self.x } }\n";
            t += "    /// `self.perp().dot(rhs)`: the signed area of the parallelogram the two span.\n    pub fn perp_dot(self, rhs: Vec2) -> f32 { self.x * rhs.y - self.y * rhs.x }\n";
            t += "    /// The unit vector at `angle` radians from the x axis.\n    pub fn from_angle(angle: f32) -> Vec2 { let (s, c) = angle.sin_cos(); Vec2 { x: c, y: s } }\n";
            t += "    /// The angle from the x axis, in radians in `[-pi, pi]`.\n    pub fn to_angle(self) -> f32 { self.y.atan2(self.x) }\n";
            t += "    /// The signed angle to `rhs`, in radians in `[-pi, pi]`.\n    pub fn angle_to(self, rhs: Vec2) -> f32 { self.perp_dot(rhs).atan2(self.dot(rhs)) }\n";
            t += "    /// The vector rotated by `rhs`, a unit vector (`Vec2::from_angle(a)`).\n    pub fn rotate(self, rhs: Vec2) -> Vec2 { Vec2 { x: self.x * rhs.x - self.y * rhs.y, y: self.y * rhs.x + self.x * rhs.y } }\n";
            t += "    /// A `Vec3` with this and `z`.\n    pub fn extend(self, z: f32) -> Vec3 { Vec3 { x: self.x, y: self.y, z } }\n";
        }
        3 => {
            t += "    /// The cross product.\n    pub fn cross(self, rhs: Vec3) -> Vec3 { Vec3 { x: self.y * rhs.z - rhs.y * self.z, y: self.z * rhs.x - rhs.z * self.x, z: self.x * rhs.y - rhs.x * self.y } }\n";
            t += "    /// The `x` and `y` components.\n    pub fn truncate(self) -> Vec2 { Vec2 { x: self.x, y: self.y } }\n";
            t += "    /// The `x` and `y` components.\n    pub fn xy(self) -> Vec2 { Vec2 { x: self.x, y: self.y } }\n";
            t += "    /// A `Vec4` with this and `w`.\n    pub fn extend(self, w: f32) -> Vec4 { Vec4 { x: self.x, y: self.y, z: self.z, w } }\n";
        }
        _ => {
            t += "    /// The `x`, `y` and `z` components.\n    pub fn truncate(self) -> Vec3 { Vec3 { x: self.x, y: self.y, z: self.z } }\n";
        }
    }
    t += "}\n";
    for (tr, m, op) in [
        ("Add", "add", "+"),
        ("Sub", "sub", "-"),
        ("Mul", "mul", "*"),
        ("Div", "div", "/"),
    ] {
        t += &format!(
            "impl {tr} for {name} {{ type Output = {name}; fn {m}(self, rhs: {name}) -> {name} {{ {} }} }}\n",
            zip(op)
        );
        t += &format!(
            "impl {tr}<f32> for {name} {{ type Output = {name}; fn {m}(self, rhs: f32) -> {name} {{ {} }} }}\n",
            zip_scalar(op)
        );
        t += &format!(
            "impl {tr}<{name}> for f32 {{ type Output = {name}; fn {m}(self, rhs: {name}) -> {name} {{ {} }} }}\n",
            scalar_zip(op)
        );
        t += &format!(
            "impl {tr}Assign for {name} {{ fn {m}_assign(&mut self, rhs: {name}) {{ {} }} }}\n",
            each(&|c| format!("self.{c} = self.{c} {op} rhs.{c};"), " ")
        );
        t += &format!(
            "impl {tr}Assign<f32> for {name} {{ fn {m}_assign(&mut self, rhs: f32) {{ {} }} }}\n",
            each(&|c| format!("self.{c} = self.{c} {op} rhs;"), " ")
        );
    }
    t += &format!(
        "impl Neg for {name} {{ type Output = {name}; fn neg(self) -> {name} {{ {name} {{ {} }} }} }}\n",
        each(&|c| format!("{c}: -self.{c}"), ", ")
    );
    t
}

/// Bevy's (glam's) `Quat`: a rotation.
const QUAT: &str = r#"
/// Bevy's `Quat` (glam's): a rotation, as a unit quaternion.
#[derive(Clone, Copy, Debug, PartialEq)]
#[lang = "quat"]
pub struct Quat { pub x: f32, pub y: f32, pub z: f32, pub w: f32 }

impl Quat {
    /// No rotation.
    pub const IDENTITY: Quat = Quat { x: 0.0, y: 0.0, z: 0.0, w: 1.0 };
    /// A quaternion with these components (normalize it to use it as a rotation).
    pub const fn from_xyzw(x: f32, y: f32, z: f32, w: f32) -> Quat { Quat { x, y, z, w } }
    /// A rotation of `angle` radians around `axis` (length 1).
    pub fn from_axis_angle(axis: Vec3, angle: f32) -> Quat {
        let (s, c) = (angle * 0.5).sin_cos();
        Quat { x: axis.x * s, y: axis.y * s, z: axis.z * s, w: c }
    }
    /// A rotation of `angle` radians around the x axis.
    pub fn from_rotation_x(angle: f32) -> Quat { let (s, c) = (angle * 0.5).sin_cos(); Quat { x: s, y: 0.0, z: 0.0, w: c } }
    /// A rotation of `angle` radians around the y axis.
    pub fn from_rotation_y(angle: f32) -> Quat { let (s, c) = (angle * 0.5).sin_cos(); Quat { x: 0.0, y: s, z: 0.0, w: c } }
    /// A rotation of `angle` radians around the z axis (a 2D rotation).
    pub fn from_rotation_z(angle: f32) -> Quat { let (s, c) = (angle * 0.5).sin_cos(); Quat { x: 0.0, y: 0.0, z: s, w: c } }
    /// The axis and the angle (radians) of the rotation.
    pub fn to_axis_angle(self) -> (Vec3, f32) {
        let scale_sq = (1.0 - self.w * self.w).max(0.0);
        if scale_sq >= 1.4210855e-14 {
            (Vec3 { x: self.x, y: self.y, z: self.z } * scale_sq.sqrt().recip(), 2.0 * self.w.acos())
        } else {
            (Vec3::X, 0.0)
        }
    }
    /// The rotation in the other direction (for a unit quaternion).
    pub fn conjugate(self) -> Quat { Quat { x: -self.x, y: -self.y, z: -self.z, w: self.w } }
    /// The rotation in the other direction.
    pub fn inverse(self) -> Quat { self.conjugate() }
    /// The dot product.
    pub fn dot(self, rhs: Quat) -> f32 { self.x * rhs.x + self.y * rhs.y + self.z * rhs.z + self.w * rhs.w }
    /// The squared length.
    pub fn length_squared(self) -> f32 { self.dot(self) }
    /// The length.
    pub fn length(self) -> f32 { self.length_squared().sqrt() }
    /// The quaternion scaled to length 1.
    pub fn normalize(self) -> Quat { self * (1.0 / self.length()) }
    /// Whether the length is 1 (within 2e-4 of its square).
    pub fn is_normalized(self) -> bool { (self.length_squared() - 1.0).abs() <= 2e-4 }
    /// `rhs` rotated by this.
    pub fn mul_vec3(self, rhs: Vec3) -> Vec3 {
        let b = Vec3 { x: self.x, y: self.y, z: self.z };
        let b2 = b.dot(b);
        rhs * (self.w * self.w - b2) + b * (rhs.dot(b) * 2.0) + b.cross(rhs) * (self.w * 2.0)
    }
    /// This rotation after `rhs`.
    pub fn mul_quat(self, rhs: Quat) -> Quat {
        Quat {
            x: self.w * rhs.x + self.x * rhs.w + self.y * rhs.z - self.z * rhs.y,
            y: self.w * rhs.y - self.x * rhs.z + self.y * rhs.w + self.z * rhs.x,
            z: self.w * rhs.z + self.x * rhs.y - self.y * rhs.x + self.z * rhs.w,
            w: self.w * rhs.w - self.x * rhs.x - self.y * rhs.y - self.z * rhs.z,
        }
    }
    /// The angle between two rotations, in radians.
    pub fn angle_between(self, rhs: Quat) -> f32 { self.dot(rhs).abs().min(1.0).acos() * 2.0 }
    /// The rotation a fraction `s` of the way to `end`, normalized.
    pub fn lerp(self, end: Quat, s: f32) -> Quat {
        let bias = if self.dot(end) >= 0.0 { 1.0 } else { -1.0 };
        (self * (1.0 - s) + end * (bias * s)).normalize()
    }
    /// The rotation a fraction `s` of the way to `end`, at a constant speed.
    pub fn slerp(self, end: Quat, s: f32) -> Quat {
        let mut end = end;
        let mut dot = self.dot(end);
        if dot < 0.0 {
            end = -end;
            dot = -dot;
        }
        if dot > 1.0 - 1e-6 {
            return self.lerp(end, s);
        }
        let theta = dot.acos();
        let scale1 = (theta * (1.0 - s)).sin();
        let scale2 = (theta * s).sin();
        let theta_sin = theta.sin();
        (self * scale1 + end * scale2) * (1.0 / theta_sin)
    }
}
impl Mul for Quat { type Output = Quat; fn mul(self, rhs: Quat) -> Quat { self.mul_quat(rhs) } }
impl Mul<Vec3> for Quat { type Output = Vec3; fn mul(self, rhs: Vec3) -> Vec3 { self.mul_vec3(rhs) } }
impl Mul<f32> for Quat { type Output = Quat; fn mul(self, rhs: f32) -> Quat { Quat { x: self.x * rhs, y: self.y * rhs, z: self.z * rhs, w: self.w * rhs } } }
impl Div<f32> for Quat { type Output = Quat; fn div(self, rhs: f32) -> Quat { Quat { x: self.x / rhs, y: self.y / rhs, z: self.z / rhs, w: self.w / rhs } } }
impl Add for Quat { type Output = Quat; fn add(self, rhs: Quat) -> Quat { Quat { x: self.x + rhs.x, y: self.y + rhs.y, z: self.z + rhs.z, w: self.w + rhs.w } } }
impl Sub for Quat { type Output = Quat; fn sub(self, rhs: Quat) -> Quat { Quat { x: self.x - rhs.x, y: self.y - rhs.y, z: self.z - rhs.z, w: self.w - rhs.w } } }
impl Neg for Quat { type Output = Quat; fn neg(self) -> Quat { Quat { x: -self.x, y: -self.y, z: -self.z, w: -self.w } } }
impl MulAssign for Quat { fn mul_assign(&mut self, rhs: Quat) { *self = self.mul_quat(rhs); } }
"#;

/// The methods mods get on the game's `Transform`, when the game exposes
/// it: in the bindings the game generates, and in those editors generate
/// from the game's source.
pub const TRANSFORM_METHODS: &str = r#"impl Transform {
    /// No translation or rotation, and a scale of 1.
    pub const IDENTITY: Transform = Transform { translation: Vec3::ZERO, rotation: Quat::IDENTITY, scale: Vec3::ONE };
    /// `Transform::IDENTITY`, as Bevy's `Default` gives.
    pub fn default() -> Transform { Transform::IDENTITY }
    /// At this position.
    pub fn from_xyz(x: f32, y: f32, z: f32) -> Transform { Transform::from_translation(Vec3::new(x, y, z)) }
    /// At this position.
    pub fn from_translation(translation: Vec3) -> Transform { Transform { translation, rotation: Quat::IDENTITY, scale: Vec3::ONE } }
    /// With this rotation.
    pub fn from_rotation(rotation: Quat) -> Transform { Transform { translation: Vec3::ZERO, rotation, scale: Vec3::ONE } }
    /// With this scale.
    pub fn from_scale(scale: Vec3) -> Transform { Transform { translation: Vec3::ZERO, rotation: Quat::IDENTITY, scale } }
    /// The same, at another position.
    pub fn with_translation(self, translation: Vec3) -> Transform { Transform { translation, rotation: self.rotation, scale: self.scale } }
    /// The same, with another rotation.
    pub fn with_rotation(self, rotation: Quat) -> Transform { Transform { translation: self.translation, rotation, scale: self.scale } }
    /// The same, with another scale.
    pub fn with_scale(self, scale: Vec3) -> Transform { Transform { translation: self.translation, rotation: self.rotation, scale } }
    /// Rotates by `rotation`, around the transform's origin.
    pub fn rotate(&mut self, rotation: Quat) { self.rotation = rotation * self.rotation; }
    /// Rotates around the x axis.
    pub fn rotate_x(&mut self, angle: f32) { self.rotate(Quat::from_rotation_x(angle)); }
    /// Rotates around the y axis.
    pub fn rotate_y(&mut self, angle: f32) { self.rotate(Quat::from_rotation_y(angle)); }
    /// Rotates around the z axis (a 2D rotation).
    pub fn rotate_z(&mut self, angle: f32) { self.rotate(Quat::from_rotation_z(angle)); }
    /// Rotates by `rotation`, around its own axes.
    pub fn rotate_local(&mut self, rotation: Quat) { self.rotation = self.rotation * rotation; }
    /// Rotates around its own z axis.
    pub fn rotate_local_z(&mut self, angle: f32) { self.rotate_local(Quat::from_rotation_z(angle)); }
    /// Where `point`, in the transform's own space, is.
    pub fn transform_point(&self, point: Vec3) -> Vec3 { self.rotation * (self.scale * point) + self.translation }
    /// Its own x axis (its right).
    pub fn local_x(&self) -> Vec3 { self.rotation * Vec3::X }
    /// Its own y axis (its up).
    pub fn local_y(&self) -> Vec3 { self.rotation * Vec3::Y }
    /// Its own z axis (its back).
    pub fn local_z(&self) -> Vec3 { self.rotation * Vec3::Z }
    /// Its forward direction: its own negative z axis.
    pub fn forward(&self) -> Vec3 { -self.local_z() }
    /// Its back direction.
    pub fn back(&self) -> Vec3 { self.local_z() }
    /// Its up direction.
    pub fn up(&self) -> Vec3 { self.local_y() }
    /// Its down direction.
    pub fn down(&self) -> Vec3 { -self.local_y() }
    /// Its right direction.
    pub fn right(&self) -> Vec3 { self.local_x() }
    /// Its left direction.
    pub fn left(&self) -> Vec3 { -self.local_x() }
}
"#;
