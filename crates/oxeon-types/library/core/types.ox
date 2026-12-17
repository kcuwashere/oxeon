
/// Types whose values can move to another thread (Rust's auto trait):
/// what a type is made of decides, unless an impl says otherwise.
#[lang = "send"]
pub unsafe trait Send {}
/// Types that can be shared between threads by reference (`&T: Send`).
#[lang = "sync"]
pub unsafe trait Sync {}
/// What closures, functions and `fn` pointers implement. A bound
/// (`F: Fn(i32) -> i32`) is the type checker's own; these give
/// `dyn Fn(i32) -> i32` its trait.
pub trait FnOnce {}
pub trait FnMut {}
pub trait Fn {}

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
pub fn drop_in_place<T: ?Sized>(to_drop: &mut T) { __drop_glue(to_drop); }
/// Gives back the block a box holds, once what's in it is dropped (the
/// compiler calls it after dropping a `Box<T>`'s value).
/// Memory for the host to put `size` bytes in (text it formats, a caught
/// panic's message): exported as `oxeon_alloc` by a module with the
/// free-list allocator, so what the host puts there can be freed.
#[lang = "host_alloc"]
pub fn __host_alloc(size: usize) -> usize {
    __alloc(size, 1)
}
#[lang = "box_free"]
pub fn __box_free<T>(ptr: usize) {
    __free(ptr, __size_of::<T>(), __align_of::<T>());
}
/// Drops the `T` at `ptr`, then gives back its block: slot 0 of the method
/// table of a `T` as a `dyn Trait`, which dropping a `Box<dyn Trait>` calls.
#[lang = "dyn_box_drop"]
pub fn __dyn_box_drop<T>(ptr: usize) {
    drop_in_place(__mut::<T>(ptr));
    __free(ptr, __size_of::<T>(), __align_of::<T>());
}
/// Drops the `T` at `ptr` where it is: slot 1 of the method table, which
/// dropping an `Rc<dyn Trait>`'s value calls.
#[lang = "dyn_drop_in_place"]
pub fn __dyn_drop_in_place<T>(ptr: usize) {
    drop_in_place(__mut::<T>(ptr));
}
/// The size of a `T`: slot 2 of the method table (`size_of_val` of a
/// `dyn Trait`). It takes the value's address, as every slot does.
#[lang = "dyn_size_of"]
pub fn __dyn_size_of<T>(_ptr: usize) -> usize {
    __size_of::<T>()
}
/// The alignment of a `T`: slot 3 of the method table.
#[lang = "dyn_align_of"]
pub fn __dyn_align_of<T>(_ptr: usize) -> usize {
    __align_of::<T>()
}
/// What calls a `fn` pointer, a `Box<dyn Fn>` or a `&dyn Fn` (`F`) as a
/// `dyn Fn` or `dyn FnMut` (`dyn_call_mut_N`, N arguments), or as a `dyn
/// FnOnce` (`dyn_call_once_N`, which moves it out): a method table's one
/// method for such an `F`. It takes the value's address, as every slot does.
#[lang = "dyn_call_mut_0"]
pub fn __dyn_call_mut_0<F, R>(ptr: usize) -> R
where
    F: FnMut() -> R,
{
    let f = __mut::<F>(ptr);
    f()
}
#[lang = "dyn_call_once_0"]
pub fn __dyn_call_once_0<F, R>(ptr: usize) -> R
where
    F: FnOnce() -> R,
{
    let f = __read::<F>(ptr);
    f()
}
#[lang = "dyn_call_mut_1"]
pub fn __dyn_call_mut_1<F, A0, R>(ptr: usize, a: A0) -> R
where
    F: FnMut(A0) -> R,
{
    let f = __mut::<F>(ptr);
    f(a)
}
#[lang = "dyn_call_once_1"]
pub fn __dyn_call_once_1<F, A0, R>(ptr: usize, a: A0) -> R
where
    F: FnOnce(A0) -> R,
{
    let f = __read::<F>(ptr);
    f(a)
}
#[lang = "dyn_call_mut_2"]
pub fn __dyn_call_mut_2<F, A0, A1, R>(ptr: usize, a: A0, b: A1) -> R
where
    F: FnMut(A0, A1) -> R,
{
    let f = __mut::<F>(ptr);
    f(a, b)
}
#[lang = "dyn_call_once_2"]
pub fn __dyn_call_once_2<F, A0, A1, R>(ptr: usize, a: A0, b: A1) -> R
where
    F: FnOnce(A0, A1) -> R,
{
    let f = __read::<F>(ptr);
    f(a, b)
}
#[lang = "dyn_call_mut_3"]
pub fn __dyn_call_mut_3<F, A0, A1, A2, R>(ptr: usize, a: A0, b: A1, c: A2) -> R
where
    F: FnMut(A0, A1, A2) -> R,
{
    let f = __mut::<F>(ptr);
    f(a, b, c)
}
#[lang = "dyn_call_once_3"]
pub fn __dyn_call_once_3<F, A0, A1, A2, R>(ptr: usize, a: A0, b: A1, c: A2) -> R
where
    F: FnOnce(A0, A1, A2) -> R,
{
    let f = __read::<F>(ptr);
    f(a, b, c)
}
/// The pointers whose pointee can become unsized, Rust's
/// `CoerceUnsized`: an `Rc<T>` (or `Rc<RefCell<T>>`) can become an
/// `Rc<dyn Trait>` (`Rc<RefCell<dyn Trait>>`), as references and boxes can.
#[lang = "coerce_unsized"]
pub trait __CoerceUnsized {}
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

/// A type's default value, as Rust's `Default`: `T::default()`,
/// `Default::default()`, and what `#[derive(Default)]` gives.
#[lang = "default"]
pub trait Default {
    fn default() -> Self;
}

/// The default of a type without an impl of its own: zero, `false`,
/// `'\0'`, `()`, tuples and arrays of defaults, and what `#[derive(Default)]`
/// gives (each field's default, or the enum's `#[default]` variant). The
/// type checker allows it only for those types.
impl<T> Default for T {
    fn default() -> T { __default::<T>() }
}

/// What `#[derive(Default)]` and the built-in defaults are: code
/// generation builds the value for each type.
#[intrinsic]
pub fn __default<T>() -> T;

impl<T> Default for Option<T> {
    fn default() -> Option<T> { None }
}

impl bool {
    /// `Some(t)` if this is `true`, else `None`: `(n > 0).then_some(n)`.
    pub fn then_some<T>(self, t: T) -> Option<T> { if self { Some(t) } else { None } }
    /// `Some(f())` if this is `true`, else `None` (without calling `f`).
    pub fn then<T, F: FnOnce() -> T>(self, f: F) -> Option<T> { if self { Some(f()) } else { None } }
}

impl<T> Option<T> {
    /// The value, leaving `None` in its place.
    pub fn take(&mut self) -> Option<T> {
        let at: usize = __reinterpret::<&mut Option<T>, usize>(self);
        let out: Option<T> = __read(at);
        // Written over, not assigned: the old value is `out` now, not to
        // be dropped.
        __write::<Option<T>>(at, None);
        out
    }
    /// Whether this is `Some`.
    pub fn is_some(&self) -> bool { match self { Some(_) => true, None => false } }
    /// Whether this is `None`.
    pub fn is_none(&self) -> bool { match self { Some(_) => false, None => true } }
    /// The value; stops the mod (traps) if this is `None`.
    #[track_caller]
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
    /// The value, or `T`'s default if this is `None`.
    pub fn unwrap_or_default(self) -> T where T: Default { match self { Some(v) => v, None => T::default() } }
    /// `f(value)`, or `default` if this is `None`.
    pub fn map_or<U, F: FnOnce(T) -> U>(self, default: U, f: F) -> U { match self { Some(v) => f(v), None => default } }
    /// Whether this is `Some` and `f(value)` holds.
    pub fn is_some_and<F: FnOnce(T) -> bool>(self, f: F) -> bool { match self { Some(v) => f(v), None => false } }
    /// This, or `f()` if this is `None`.
    pub fn or_else<F: FnOnce() -> Option<T>>(self, f: F) -> Option<T> { match self { Some(v) => Some(v), None => f() } }
    /// The value; stops the program with `message` if this is `None`.
    #[track_caller]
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
    /// The value through `Deref`, borrowed: an `Option<Box<Node>>` as an
    /// `Option<&Node>`, an `Option<String>` as an `Option<&str>`.
    pub fn as_deref(&self) -> Option<&T::Target> where T: Deref {
        match self { Some(v) => Some(v.deref()), None => None }
    }
    /// The value through `DerefMut`, to change.
    pub fn as_deref_mut(&mut self) -> Option<&mut T::Target> where T: DerefMut {
        match self { Some(v) => Some(v.deref_mut()), None => None }
    }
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
}

impl<T> IntoIterator for Option<T> {
    type Item = T;
    type IntoIter = iter::OptionIter<T>;
    /// An iterator over the value: none or one.
    fn into_iter(self) -> iter::OptionIter<T> { iter::OptionIter { item: self } }
}

/// `for x in &opt`, `options.iter().flatten()`: a reference to the value.
impl<'a, T> IntoIterator for &'a Option<T> {
    type Item = &'a T;
    type IntoIter = iter::OptionIter<&'a T>;
    fn into_iter(self) -> iter::OptionIter<&'a T> { iter::OptionIter { item: self.as_ref() } }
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
    /// The value, or `default` if this is `Err`.
    pub fn unwrap_or(self, default: T) -> T { match self { Ok(v) => v, Err(_) => default } }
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
    /// The value, or `T`'s default if this is `Err`.
    pub fn unwrap_or_default(self) -> T where T: Default { match self { Ok(v) => v, Err(_) => T::default() } }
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
}

impl<T, E> IntoIterator for Result<T, E> {
    type Item = T;
    type IntoIter = iter::OptionIter<T>;
    /// An iterator over the value: none or one.
    fn into_iter(self) -> iter::OptionIter<T> { iter::OptionIter { item: self.ok() } }
}

/// `for x in &res`, `results.iter().flatten()`: a reference to the `Ok` value.
impl<'a, T, E> IntoIterator for &'a Result<T, E> {
    type Item = &'a T;
    type IntoIter = iter::OptionIter<&'a T>;
    fn into_iter(self) -> iter::OptionIter<&'a T> { iter::OptionIter { item: self.as_ref().ok() } }
}


impl<T, E: crate::std::fmt::Debug> Result<T, E> {
    /// The value; stops the program with `message: {error:?}` if this is
    /// `Err`, as Rust says it.
    #[track_caller]
    pub fn expect(self, message: &str) -> T { match self { Ok(v) => v, Err(e) => panic!("{}: {:?}", message, e) } }
    /// The value; stops the program with the error's `Debug` text if this
    /// is `Err`, as Rust says it.
    #[track_caller]
    pub fn unwrap(self) -> T { match self { Ok(v) => v, Err(e) => panic!("called `Result::unwrap()` on an `Err` value: {:?}", e) } }
}

impl<T: crate::std::fmt::Debug, E> Result<T, E> {
    /// The error; stops the program with the value's `Debug` text if this
    /// is `Ok`, as Rust says it.
    #[track_caller]
    pub fn unwrap_err(self) -> E { match self { Ok(v) => panic!("called `Result::unwrap_err()` on an `Ok` value: {:?}", v), Err(e) => e } }
    /// The error; stops the program with `message: {value:?}` if this is
    /// `Ok`.
    #[track_caller]
    pub fn expect_err(self, message: &str) -> E { match self { Ok(v) => panic!("{}: {:?}", message, v), Err(e) => e } }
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

impl<T> IntoIterator for Vec<T> {
    type Item = T;
    type IntoIter = iter::IntoIter<T>;
    /// An iterator over the elements themselves, using up the list.
    fn into_iter(self) -> iter::IntoIter<T> { let end = self.len; iter::IntoIter { v: self, i: 0, end: end } }
}

/// An array as an iterator of its elements, moved out of it (Rust 2021's
/// `IntoIterator for [T; N]`, which `.flatten()` over arrays uses). It's
/// for arrays of any length; code generation calls `__array_into_iter` for
/// it, given the array's type, which has the length.
impl<T> IntoIterator for [T; _] {
    type Item = T;
    type IntoIter = iter::IntoIter<T>;
    fn into_iter(self) -> iter::IntoIter<T> { __array_into_iter(self) }
}
/// `IntoIterator::into_iter` for the array type `A` of `T`s: its elements,
/// moved into a list, byte for byte (the array isn't dropped).
pub fn __array_into_iter<A, T>(array: A) -> iter::IntoIter<T> {
    let n = __array_len::<A>();
    let mut v: Vec<T> = Vec::with_capacity(n);
    if n > 0 {
        __copy(v.ptr, __reinterpret::<&A, usize>(&array), n * __size_of::<T>());
        v.len = n;
    }
    __forget(array);
    v.into_iter()
}
/// `&a` for an array of any length, as an iterator of references.
impl<'a, T> IntoIterator for &'a [T; _] {
    type Item = &'a T;
    type IntoIter = iter::Iter<'a, T>;
    fn into_iter(self) -> iter::Iter<'a, T> { __array_ref_into_iter(self) }
}
/// `&mut a`: references to change the elements through.
impl<'a, T> IntoIterator for &'a mut [T; _] {
    type Item = &'a mut T;
    type IntoIter = iter::IterMut<'a, T>;
    fn into_iter(self) -> iter::IterMut<'a, T> { __array_mut_into_iter(self) }
}
/// `IntoIterator::into_iter` for `&A`, `A` an array of `T`s.
pub fn __array_ref_into_iter<'a, A, T>(array: &'a A) -> iter::Iter<'a, T> {
    iter::Iter { ptr: __reinterpret::<&A, usize>(array), i: 0, end: __array_len::<A>() }
}
/// `IntoIterator::into_iter` for `&mut A`, `A` an array of `T`s.
pub fn __array_mut_into_iter<'a, A, T>(array: &'a mut A) -> iter::IterMut<'a, T> {
    iter::IterMut { ptr: __reinterpret::<&mut A, usize>(array), i: 0, end: __array_len::<A>() }
}

/// What a collection of `T` can be extended with: a `T`, or a reference to
/// a `Copy` one (Rust's `Extend<T>` and `Extend<&'a T>`).
pub trait ExtendItem<T> { fn __item(self) -> T; }
impl<T> ExtendItem<T> for T { fn __item(self) -> T { self } }
impl<'a, T: Copy> ExtendItem<T> for &'a T { fn __item(self) -> T { *self } }

/// A collection that takes more values from an iterator, as Rust's
/// `Extend`: generic code (`C: Extend<u8>`) and `partition` fill one
/// through it. Collections also have `extend` as a method of their own.
pub trait Extend<A> {
    /// Adds the values `iter` gives.
    fn extend<I: IntoIterator<Item = A>>(&mut self, iter: I);
}
impl<T, A: ExtendItem<T>> Extend<A> for Vec<T> {
    fn extend<I: IntoIterator<Item = A>>(&mut self, iter: I) {
        for x in iter.into_iter() { self.push(x.__item()); }
    }
}

/// `&v` as an iterator of references (`for x in &v`, `.flatten()` over
/// `&Vec`s, `zip(&v)`).
impl<'a, T> IntoIterator for &'a Vec<T> {
    type Item = &'a T;
    type IntoIter = iter::Iter<'a, T>;
    fn into_iter(self) -> iter::Iter<'a, T> { self.iter() }
}
/// `&mut v`: references to change the elements through.
impl<'a, T> IntoIterator for &'a mut Vec<T> {
    type Item = &'a mut T;
    type IntoIter = iter::IterMut<'a, T>;
    fn into_iter(self) -> iter::IterMut<'a, T> { self.iter_mut() }
}
/// `&s` for a slice.
impl<'a, T> IntoIterator for &'a [T] {
    type Item = &'a T;
    type IntoIter = iter::Iter<'a, T>;
    fn into_iter(self) -> iter::Iter<'a, T> { self.iter() }
}
/// `&mut s` for a slice.
impl<'a, T> IntoIterator for &'a mut [T] {
    type Item = &'a mut T;
    type IntoIter = iter::IterMut<'a, T>;
    fn into_iter(self) -> iter::IterMut<'a, T> { self.iter_mut() }
}

impl<T> Deref for Vec<T> {
    type Target = [T];
    fn deref(&self) -> &[T] { self.as_slice() }
}

impl<T> DerefMut for Vec<T> {
    fn deref_mut(&mut self) -> &mut [T] { self.as_mut_slice() }
}

/// A `Vec` drops its elements, in order, and gives back its buffer when
/// it's dropped (one with `cap` 0, which the compiler makes to view an
/// array's or slice's elements, owns neither).
impl<T> Drop for Vec<T> {
    fn drop(&mut self) {
        if self.cap > 0 {
            let len = self.len;
            self.__drop_range(0, len);
            __free(self.ptr, __array_bytes::<T>(self.cap), __align_of::<T>());
        }
    }
}

impl<T> Default for Vec<T> {
    fn default() -> Vec<T> { Vec::new() }
}

impl<T> Vec<T> {
    /// Where the elements start (of a slice too: it's a view of a list),
    /// for the library's host calls that read or write them in place.
    pub fn __addr(&self) -> usize { self.ptr }
    /// Its length, set by the library once it has written that many
    /// elements in its capacity.
    pub fn __set_len(&mut self, len: usize) { self.len = len; }
    /// An empty list.
    pub fn new() -> Vec<T> { Vec { ptr: 0, len: 0, cap: 0 } }
    /// `vec![elem; n]` of a type that isn't `Copy`: `n - 1` clones of
    /// `elem`, then `elem` itself (and none, dropping it, for 0), as Rust's.
    pub fn __from_elem(elem: T, n: usize) -> Vec<T> where T: Clone {
        let mut v = Vec::with_capacity(n);
        if n == 0 { return v; }
        let mut i = 1;
        while i < n { v.push(elem.clone()); i += 1; }
        v.push(elem);
        v
    }
    /// `vec![elem; n]` of a `Copy` type: `elem`, copied byte for byte.
    pub fn __from_copy(elem: T, n: usize) -> Vec<T> {
        let mut v = Vec::with_capacity(n);
        if n == 0 { return v; }
        __write(v.ptr, elem);
        v.__spread(0, n);
        v.len = n;
        v
    }
    /// `Vec::from(array)`: the elements of an array moved out of it (the
    /// compiler doesn't drop the array), copied byte for byte.
    pub fn __from_moved(elements: &[T]) -> Vec<T> {
        let n = elements.len();
        let mut v = Vec::with_capacity(n);
        if n > 0 {
            __copy(v.ptr, elements.__addr(), n * __size_of::<T>());
            v.len = n;
        }
        v
    }
    /// `[T; N]::map(f)` as the type checker sees it: `f` takes an element
    /// and gives one of the new array. (The compiler calls `__array_map`.)
    pub fn __array_map_type<U, F: FnMut(T) -> U>(&self, f: F) -> Vec<U> { panic!() }
    /// `[T; N]::map(f)`: each element, moved out of the array (which the
    /// compiler doesn't drop), given to `f`, and what it gives written at
    /// `dst`, the new array.
    pub fn __array_map<U, F: FnMut(T) -> U>(elements: &[T], mut f: F, dst: usize) {
        let from = elements.__addr();
        let size = __size_of::<T>();
        let out = __size_of::<U>();
        let n = elements.len();
        let mut i = 0;
        while i < n {
            let x: T = __read(from + i * size);
            __write(dst + i * out, f(x));
            i += 1;
        }
    }
    /// `std::array::from_fn(f)`: `f(0)`, `f(1)`, .. up to `n`, written at
    /// `dst`, the array.
    pub fn __array_from_fn<F: FnMut(usize) -> T>(mut f: F, dst: usize, n: usize) {
        let size = __size_of::<T>();
        let mut i = 0;
        while i < n {
            __write(dst + i * size, f(i));
            i += 1;
        }
    }
    /// An empty list with room for `capacity` elements.
    pub fn with_capacity(capacity: usize) -> Vec<T> {
        if capacity == 0 { return Vec::new(); }
        Vec { ptr: __alloc(__array_bytes::<T>(capacity), __align_of::<T>()), len: 0, cap: capacity }
    }
    /// How many elements fit before it needs more memory.
    pub fn capacity(&self) -> usize { self.cap }
    /// The number of elements.
    pub fn len(&self) -> usize { self.len }
    /// Where the elements are: a raw pointer to the first (see
    /// [`__ConstPtr`]).
    pub fn as_ptr(&self) -> *const T { __ConstPtr { __addr: self.ptr } }
    /// Where the elements are, to change them.
    pub fn as_mut_ptr(&mut self) -> *mut T { __MutPtr { __addr: self.ptr } }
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
    /// The elements in a range (`1..`, `..2`, `a..=b`), if it's in the list.
    /// Rust's `get` takes a `SliceIndex`, an index or a range: the compiler
    /// calls this one for a range.
    pub fn __get_range<R: RangeBounds<usize>>(&self, range: R) -> Option<&[T]> {
        match range.checked_positions_in(self.len) {
            Some((a, b)) => Some(__slice_from(self.ptr + a * __size_of::<T>(), b - a)),
            None => None,
        }
    }
    /// The elements in a range, to change, if it's in the list (`get_mut`
    /// with a range).
    pub fn __get_range_mut<R: RangeBounds<usize>>(&mut self, range: R) -> Option<&mut [T]> {
        match range.checked_positions_in(self.len) {
            Some((a, b)) => Some(__slice_from_mut(self.ptr + a * __size_of::<T>(), b - a)),
            None => None,
        }
    }
    /// The element at `index`, which must be in the list. Rust leaves one
    /// that isn't undefined; here it panics, as `v[index]` does.
    #[track_caller]
    pub unsafe fn get_unchecked(&self, index: usize) -> &T {
        if index >= self.len { panic!("index out of bounds: the len is {} but the index is {}", self.len, index); }
        __ref(self.ptr + index * __size_of::<T>())
    }
    /// The element at `index`, to change, which must be in the list (it
    /// panics if it isn't).
    #[track_caller]
    pub unsafe fn get_unchecked_mut(&mut self, index: usize) -> &mut T {
        if index >= self.len { panic!("index out of bounds: the len is {} but the index is {}", self.len, index); }
        __mut(self.ptr + index * __size_of::<T>())
    }
    /// `get_unchecked` with a range, which must be in the list (it panics
    /// if it isn't, as `&v[a..b]` does).
    #[track_caller]
    pub unsafe fn __get_unchecked_range<R: RangeBounds<usize>>(&self, range: R) -> &[T] {
        let (a, b) = range.positions_in(self.len);
        __slice_from(self.ptr + a * __size_of::<T>(), b - a)
    }
    /// `get_unchecked_mut` with a range.
    #[track_caller]
    pub unsafe fn __get_unchecked_range_mut<R: RangeBounds<usize>>(&mut self, range: R) -> &mut [T] {
        let (a, b) = range.positions_in(self.len);
        __slice_from_mut(self.ptr + a * __size_of::<T>(), b - a)
    }
    /// The first element, if there is one.
    pub fn first(&self) -> Option<&T> { self.get(0) }
    /// The last element, if there is one.
    pub fn last(&self) -> Option<&T> { if self.len == 0 { None } else { self.get(self.len - 1) } }
    /// Removes every element.
    pub fn clear(&mut self) { self.truncate(0); }
    /// Drops the elements from `from` up to `to`, in order (which the list
    /// no longer counts).
    pub fn __drop_range(&mut self, from: usize, to: usize) {
        if !__needs_drop::<T>() { return; }
        let size = __size_of::<T>();
        let mut i = from;
        while i < to {
            __drop_glue(__mut::<T>(self.ptr + i * size));
            i += 1;
        }
    }
    /// An iterator over references to the elements.
    pub fn iter(&self) -> iter::Iter<T> { iter::Iter { ptr: self.ptr, i: 0, end: self.len } }
    /// The element at `index`, read out (for `IntoIter`).
    fn read_at(&self, index: usize) -> T { __read(self.ptr + index * __size_of::<T>()) }
    /// Mutable references to the elements: `for x in v.iter_mut()`, or
    /// `v.iter_mut().for_each(|x| *x += 1)`.
    pub fn iter_mut(&mut self) -> iter::IterMut<T> { iter::IterMut { ptr: self.ptr, i: 0, end: self.len } }
    /// The elements, as a slice.
    pub fn as_slice(&self) -> &[T] { __slice_from(self.ptr, self.len) }
    /// The elements, as a slice to change.
    pub fn as_mut_slice(&mut self) -> &mut [T] { __slice_from_mut(self.ptr, self.len) }
    /// A new `Vec` with clones of the elements (as on a slice).
    pub fn to_vec(&self) -> Vec<T> where T: Clone { self.clone() }
    /// The elements before `mid`, and the rest.
    #[track_caller]
    pub fn split_at(&self, mid: usize) -> (&[T], &[T]) {
        if mid > self.len { panic!("mid > len"); }
        let size = __size_of::<T>();
        (__slice_from(self.ptr, mid), __slice_from(self.ptr + mid * size, self.len - mid))
    }
    /// [`split_at`](Self::split_at), each part to change: they don't
    /// overlap.
    pub fn split_at_mut(&mut self, mid: usize) -> (&mut [T], &mut [T]) {
        if mid > self.len { panic!("mid > len"); }
        let size = __size_of::<T>();
        (__slice_from_mut(self.ptr, mid), __slice_from_mut(self.ptr + mid * size, self.len - mid))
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
    /// [`chunks`](Self::chunks), each piece to change: they don't overlap.
    pub fn chunks_mut(&mut self, size: usize) -> iter::ChunksMut<T> {
        if size == 0 { panic!("chunk size must be non-zero"); }
        iter::ChunksMut { ptr: self.ptr, len: self.len, size: size, i: 0 }
    }
    /// A copy of the list, cloning each element (copying them all at once
    /// when they're `Copy`).
    pub fn clone(&self) -> Vec<T> where T: Clone {
        let mut out = Vec::with_capacity(self.len);
        let size = __size_of::<T>();
        if __is_copy::<T>() {
            if self.len > 0 {
                __copy(out.ptr, self.ptr, self.len * size);
                out.len = self.len;
            }
            return out;
        }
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
    pub fn last_mut(&mut self) -> Option<&mut T> { let n = self.len; if n == 0 { None } else { self.get_mut(n - 1) } }
    /// The first element, to change, if there is one.
    pub fn first_mut(&mut self) -> Option<&mut T> { self.get_mut(0) }
    /// Inserts `value` at `index`, moving the elements after it along.
    #[track_caller]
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
    #[track_caller]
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
    #[track_caller]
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
    pub fn truncate(&mut self, len: usize) {
        if len < self.len {
            let old = self.len;
            self.len = len;
            self.__drop_range(len, old);
        }
    }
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
            } else {
                self.__drop_range(i, i + 1);
            }
            i += 1;
        }
        self.len = kept;
    }
    /// Adds every value of an iterator at the end.
    /// Adds the values `iter` gives: values, or references to `Copy`
    /// values, copied (`v.extend(&other)`), as Rust's `Extend<T>` and
    /// `Extend<&T>` for `Vec` do.
    pub fn extend<A: ExtendItem<T>, I: IntoIterator<Item = A>>(&mut self, iter: I) {
        for x in iter.into_iter() { self.push(x.__item()); }
    }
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
            } else {
                self.__drop_range(i, i + 1);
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
        self.sort_by_key::<K, F>(f);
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
    #[track_caller]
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
        if new_len <= self.len { self.truncate(new_len); return; }
        if __is_copy::<T>() {
            self.reserve(new_len - self.len);
            __write(self.ptr + self.len * __size_of::<T>(), value);
            self.__spread(self.len, new_len);
            self.len = new_len;
            return;
        }
        while self.len < new_len { self.push(value.clone()); }
    }
    /// Copies the element at `at` over the room up to `end` (`T` is `Copy`):
    /// `memory.fill` for single bytes, else copies that double each time.
    fn __spread(&mut self, at: usize, end: usize) {
        let size = __size_of::<T>();
        if size == 0 || end <= at + 1 { return; }
        let base = self.ptr + at * size;
        let total = (end - at) * size;
        if size == 1 {
            let byte: u8 = __read(base);
            __fill(base + 1, byte, total - 1);
            return;
        }
        let mut done = size;
        while done < total {
            let n = if done < total - done { done } else { total - done };
            __copy(base + done, base, n);
            done += n;
        }
    }
    /// Makes the list `new_len` long, with what `f` makes for new elements.
    pub fn resize_with<F: FnMut() -> T>(&mut self, new_len: usize, mut f: F) {
        if new_len <= self.len { self.truncate(new_len); return; }
        while self.len < new_len { self.push(f()); }
    }
    /// Adds clones of a slice's elements at the end (copies of them all at
    /// once when they're `Copy`).
    pub fn extend_from_slice(&mut self, other: &[T]) where T: Clone {
        if __is_copy::<T>() {
            let n = other.len();
            if n == 0 { return; }
            self.reserve(n);
            let size = __size_of::<T>();
            __copy(self.ptr + self.len * size, other.__addr(), n * size);
            self.len += n;
            return;
        }
        for x in other.iter() { self.push(x.clone()); }
    }
    /// Sets every element to a clone of `value`.
    pub fn fill(&mut self, value: T) where T: Clone {
        if __is_copy::<T>() {
            if self.len > 0 {
                __write(self.ptr, value);
                self.__spread(0, self.len);
            }
            return;
        }
        let size = __size_of::<T>();
        let mut i = 0;
        while i < self.len {
            let new = value.clone();
            self.__drop_range(i, i + 1);
            __write(self.ptr + i * size, new);
            i += 1;
        }
    }
    /// Sets every element to what `f` makes.
    pub fn fill_with<F: FnMut() -> T>(&mut self, mut f: F) {
        let size = __size_of::<T>();
        let mut i = 0;
        while i < self.len {
            let new = f();
            self.__drop_range(i, i + 1);
            __write(self.ptr + i * size, new);
            i += 1;
        }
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
            } else {
                self.__drop_range(i, i + 1);
            }
            i += 1;
        }
        self.len = kept;
    }
    /// The elements `size` at a time, leaving out a last piece that's
    /// shorter: `[1, 2, 3]` by 2 gives `[1, 2]`.
    pub fn chunks_exact(&self, size: usize) -> iter::ChunksExact<T> {
        if size == 0 { panic!("chunk size must be non-zero"); }
        iter::ChunksExact { ptr: self.ptr, len: self.len - self.len % size, size: size, i: 0, rem: self.len % size }
    }
    /// The address of the first element (the library's, for code that
    /// reads the elements' bytes).
    pub fn __addr(&self) -> usize { self.ptr }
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
    /// Removes each element `same(element, previous kept one)` says is the
    /// same as the one before it, keeping the first.
    pub fn dedup_by<F: FnMut(&mut T, &mut T) -> bool>(&mut self, mut same: F) {
        if self.len < 2 { return; }
        let size = __size_of::<T>();
        let mut kept = 1;
        let mut i = 1;
        while i < self.len {
            if same(__mut(self.ptr + i * size), __mut(self.ptr + (kept - 1) * size)) {
                self.__drop_range(i, i + 1);
            } else {
                if kept != i { __copy(self.ptr + kept * size, self.ptr + i * size, size); }
                kept += 1;
            }
            i += 1;
        }
        self.len = kept;
    }
    /// Sorts by a key computed once for each element (stable).
    pub fn sort_by_cached_key<K: Ord, F: FnMut(&T) -> K>(&mut self, mut f: F) {
        if self.len < 2 { return; }
        let size = __size_of::<T>();
        let mut keyed: Vec<(K, usize)> = Vec::with_capacity(self.len);
        let mut i = 0;
        while i < self.len {
            keyed.push((f(__ref(self.ptr + i * size)), i));
            i += 1;
        }
        keyed.merge_sort(|a: &(K, usize), b: &(K, usize)| a.0 < b.0);
        let mut out: Vec<T> = Vec::with_capacity(self.len);
        let mut k = 0;
        while k < keyed.len {
            let j = keyed[k].1;
            __copy(out.ptr + k * size, self.ptr + j * size, size);
            k += 1;
        }
        __copy(self.ptr, out.ptr, self.len * size);
    }
    /// Where the elements stop meeting `pred`, for a list that meets it
    /// up to some point and not after (a binary search).
    pub fn partition_point<P: FnMut(&T) -> bool>(&self, mut pred: P) -> usize {
        let size = __size_of::<T>();
        let mut lo = 0;
        let mut hi = self.len;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if pred(__ref(self.ptr + mid * size)) { lo = mid + 1; } else { hi = mid; }
        }
        lo
    }
    /// The elements reordered so the one at `index` is where sorting would
    /// put it, the ones before it no greater and the ones after no less
    /// (here by sorting them all): those before, it, and those after.
    pub fn select_nth_unstable(&mut self, index: usize) -> (&mut [T], &mut T, &mut [T]) where T: Ord {
        if index >= self.len {
            panic!("partition_at_index index {} greater than length of slice {}", index, self.len);
        }
        self.sort_unstable();
        let size = __size_of::<T>();
        (__slice_from_mut(self.ptr, index), __mut(self.ptr + index * size), __slice_from_mut(self.ptr + (index + 1) * size, self.len - index - 1))
    }
    /// Whether the elements are in order.
    pub fn is_sorted(&self) -> bool where T: PartialOrd {
        let size = __size_of::<T>();
        let mut i = 1;
        while i < self.len {
            let (a, b): (&T, &T) = (__ref(self.ptr + (i - 1) * size), __ref(self.ptr + i * size));
            if !(a <= b) { return false; }
            i += 1;
        }
        true
    }
    /// Whether the elements' keys are in order.
    pub fn is_sorted_by_key<K: PartialOrd, F: FnMut(&T) -> K>(&self, mut f: F) -> bool {
        let size = __size_of::<T>();
        if self.len < 2 { return true; }
        let mut last = f(__ref(self.ptr));
        let mut i = 1;
        while i < self.len {
            let k = f(__ref(self.ptr + i * size));
            if !(last <= k) { return false; }
            last = k;
            i += 1;
        }
        true
    }
    /// The elements `size` at a time from the end, the last piece (the
    /// list's start) maybe shorter.
    pub fn rchunks(&self, size: usize) -> iter::RChunks<T> {
        if size == 0 { panic!("chunk size must be non-zero"); }
        iter::RChunks { ptr: self.ptr, end: self.len, size: size }
    }
    /// Runs of elements that `same` says belong together, each pair of
    /// neighbours.
    pub fn chunk_by<F: FnMut(&T, &T) -> bool>(&self, same: F) -> iter::ChunkBy<T, F> {
        iter::ChunkBy { ptr: self.ptr, len: self.len, i: 0, same: same }
    }
    /// The pieces between the elements `pred` matches.
    pub fn split<F: FnMut(&T) -> bool>(&self, pred: F) -> iter::SliceSplit<T, F> {
        iter::SliceSplit { ptr: self.ptr, len: self.len, i: 0, pred: pred, done: false }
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
            } else {
                self.__drop_range(i, i + 1);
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
    /// [`split_first`](Self::split_first), both parts to change.
    pub fn split_first_mut(&mut self) -> Option<(&mut T, &mut [T])> {
        if self.len == 0 { return None; }
        let size = __size_of::<T>();
        Some((__mut(self.ptr), __slice_from_mut(self.ptr + size, self.len - 1)))
    }
    /// [`split_last`](Self::split_last), both parts to change.
    pub fn split_last_mut(&mut self) -> Option<(&mut T, &mut [T])> {
        if self.len == 0 { return None; }
        let size = __size_of::<T>();
        Some((__mut(self.ptr + (self.len - 1) * size), __slice_from_mut(self.ptr, self.len - 1)))
    }
    /// Copies `src`'s elements over these; the lengths must be the same.
    #[track_caller]
    pub fn copy_from_slice(&mut self, src: &[T]) where T: Copy {
        if src.len() != self.len {
            panic!("source slice length ({}) does not match destination slice length ({})", src.len(), self.len);
        }
        let size = __size_of::<T>();
        let mut i = 0;
        while i < self.len { __write(self.ptr + i * size, src[i]); i += 1; }
    }
    /// Copies the elements in `src` (a range of positions) to `dest` and
    /// on; the two may overlap.
    #[track_caller]
    pub fn copy_within<R: RangeBounds<usize>>(&mut self, src: R, dest: usize) where T: Copy {
        let (a, b) = src.positions_in(self.len);
        if dest > self.len - (b - a) { panic!("dest is out of bounds"); }
        let size = __size_of::<T>();
        __copy(self.ptr + dest * size, self.ptr + a * size, (b - a) * size);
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
        __free(buf, __array_bytes::<T>(n), __align_of::<T>());
    }
    /// Makes room for at least `additional` more elements (more, so that
    /// adding one at a time stays cheap).
    pub fn reserve(&mut self, additional: usize) {
        let need = self.len + additional;
        if need <= self.cap { return; }
        let doubled = if self.cap == 0 { 4 } else { self.cap * 2 };
        self.grow_to(if need > doubled { need } else { doubled });
    }
    /// Makes room for `additional` more elements, and no more.
    pub fn reserve_exact(&mut self, additional: usize) {
        let need = self.len + additional;
        if need > self.cap { self.grow_to(need); }
    }
    fn grow(&mut self) {
        let cap = if self.cap == 0 { 4 } else { self.cap * 2 };
        self.grow_to(cap);
    }
    fn grow_to(&mut self, cap: usize) {
        let ptr = if self.cap == 0 {
            __alloc(__array_bytes::<T>(cap), __align_of::<T>())
        } else {
            __realloc(self.ptr, __array_bytes::<T>(self.cap), __array_bytes::<T>(cap), __align_of::<T>())
        };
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
    /// Its value's hash, which the compiler calls for a box in a type it
    /// hashes, so a type that holds itself is hashed call by call.
    pub fn __hash_boxed(&self) -> u64 { __hash(&**self) }
}

/// `*b` as a trait: what generic code over `T: Deref` (`opt.as_deref()`)
/// reaches a box's value by. (`*b` itself the compiler does.)
impl<T: ?Sized> Deref for Box<T> {
    type Target = T;
    fn deref(&self) -> &T { &**self }
}
impl<T: ?Sized> DerefMut for Box<T> {
    fn deref_mut(&mut self) -> &mut T { &mut **self }
}

/// A reference as a `Deref` type (`get(&node)` for `get<T: Deref<Target =
/// Node>>(t: T)`), as in Rust; `*r` itself the compiler does.
impl<'a, T: ?Sized> Deref for &'a T {
    type Target = T;
    fn deref(&self) -> &T { *self }
}
impl<'a, T: ?Sized> Deref for &'a mut T {
    type Target = T;
    fn deref(&self) -> &T { &**self }
}
impl<'a, T: ?Sized> DerefMut for &'a mut T {
    fn deref_mut(&mut self) -> &mut T { &mut **self }
}

/// `*const T`: the address of a `T` in the program's memory, as Rust's raw
/// pointers are. Oxeon's go as far as taking one (`v.as_ptr()`,
/// `s.as_ptr()`), comparing them and reading the address (`p as usize`,
/// `p.addr()`), which is what handing a buffer to a host extension takes;
/// reading or writing through one (`unsafe { *p }`) isn't there yet.
#[lang = "const_ptr"]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct __ConstPtr<T: ?Sized> { __addr: usize }

/// `*mut T`: as [`__ConstPtr`], for a place that may be changed.
#[lang = "mut_ptr"]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct __MutPtr<T: ?Sized> { __addr: usize }

impl<T: ?Sized> __ConstPtr<T> {
    /// The address.
    pub fn addr(self) -> usize { self.__addr }
    /// Whether it's the null pointer.
    pub fn is_null(self) -> bool { self.__addr == 0 }
    /// The same address, as a pointer to another type.
    pub fn cast<U>(self) -> *const U { __ConstPtr { __addr: self.__addr } }
    /// The same address, as a `*mut T`.
    pub fn cast_mut(self) -> *mut T { __MutPtr { __addr: self.__addr } }
}

impl<T: ?Sized> __MutPtr<T> {
    /// The address.
    pub fn addr(self) -> usize { self.__addr }
    /// Whether it's the null pointer.
    pub fn is_null(self) -> bool { self.__addr == 0 }
    /// The same address, as a pointer to another type.
    pub fn cast<U>(self) -> *mut U { __MutPtr { __addr: self.__addr } }
    /// The same address, as a `*const T`.
    pub fn cast_const(self) -> *const T { __ConstPtr { __addr: self.__addr } }
}

/// `std::ptr::null()`.
pub fn __null<T>() -> *const T { __ConstPtr { __addr: 0 } }
/// `std::ptr::null_mut()`.
pub fn __null_mut<T>() -> *mut T { __MutPtr { __addr: 0 } }

/// `b.as_ref()`: the value, borrowed (`&dyn Shape` from a `Box<dyn Shape>`).
impl<T: ?Sized> AsRef<T> for Box<T> {
    fn as_ref(&self) -> &T { &**self }
}
/// `b.as_mut()`: the value, to change.
impl<T: ?Sized> AsMut<T> for Box<T> {
    fn as_mut(&mut self) -> &mut T { &mut **self }
}

/// `b.clone()`: a box of its own, with a clone of the value. The compiler
/// calls it for a box in a `#[derive(Clone)]` type too, so a type that
/// holds itself (`Add(Box<Expr>, Box<Expr>)`) is cloned call by call.
impl<T: Clone> Clone for Box<T> {
    fn clone(&self) -> Box<T> { Box::new((**self).clone()) }
}
/// `a == b`: the values compared (and for a box in a
/// `#[derive(PartialEq)]` type).
impl<T: ?Sized + PartialEq> PartialEq for Box<T> {
    fn eq(&self, other: &Box<T>) -> bool { **self == **other }
}

impl<T> From<T> for Box<T> {
    /// `value`, moved to the heap.
    fn from(value: T) -> Box<T> { Box::new(value) }
}

impl<T> From<T> for Option<T> {
    /// `Some(value)`.
    fn from(value: T) -> Option<T> { Some(value) }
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
/// `*x` (and methods called through `x`) for a type that holds or points
/// to a `Target`: smart pointers and guards.
#[lang = "deref"]
pub trait Deref { type Target; fn deref(&self) -> &Self::Target; }
/// `*x = ..` and `&mut *x` through `Deref`.
#[lang = "deref_mut"]
pub trait DerefMut: Deref { fn deref_mut(&mut self) -> &mut Self::Target; }
/// `!a`.
pub trait Not { type Output; fn not(self) -> Self::Output; }
/// `c[i]` on your own type: `*c.index(i)`. (`Vec`s, slices, arrays, text
/// and maps are indexed by the compiler.)
pub trait Index<Idx> { type Output; fn index(&self, index: Idx) -> &Self::Output; }
/// `c[i] = x`, `c[i] += x` and `&mut c[i]` on your own type:
/// `*c.index_mut(i)`.
pub trait IndexMut<Idx>: Index<Idx> { fn index_mut(&mut self, index: Idx) -> &mut Self::Output; }

// Memory intrinsics, for the prelude's own types. Code generation does
// these directly; their bodies never run.
#[intrinsic]
pub fn __alloc(size: usize, align: usize) -> usize;
/// Gives back the `size` bytes at `ptr` that `__alloc(size, align)` gave.
/// Under the per-call arena, only the last block given out is reused (the
/// arena's top moves back); the rest is freed when the call ends.
#[intrinsic]
pub fn __free(ptr: usize, size: usize, align: usize);
/// The `old` bytes at `ptr` (from `__alloc(old, align)`) in a block of
/// `new` bytes: the same block grown where it can be (under the arena, if
/// it's the last), or a new one they're copied to.
#[intrinsic]
pub fn __realloc(ptr: usize, old: usize, new: usize, align: usize) -> usize;
/// 64 random bits from the host.
#[intrinsic]
pub fn __random() -> u64;
/// Atomic operations on the `T` (a whole number of 8 to 64 bits) at
/// `addr`, for `std::sync::atomic`: sequentially consistent, as every
/// WebAssembly atomic is. The read-modify-writes return the old value.
#[intrinsic]
pub fn __atomic_load<T>(addr: usize) -> T;
#[intrinsic]
pub fn __atomic_store<T>(addr: usize, value: T);
#[intrinsic]
pub fn __atomic_swap<T>(addr: usize, value: T) -> T;
#[intrinsic]
pub fn __atomic_add<T>(addr: usize, value: T) -> T;
#[intrinsic]
pub fn __atomic_sub<T>(addr: usize, value: T) -> T;
#[intrinsic]
pub fn __atomic_and<T>(addr: usize, value: T) -> T;
#[intrinsic]
pub fn __atomic_or<T>(addr: usize, value: T) -> T;
#[intrinsic]
pub fn __atomic_xor<T>(addr: usize, value: T) -> T;
/// The value at `addr`, which becomes `new` if it was `expected`.
#[intrinsic]
pub fn __atomic_cmpxchg<T>(addr: usize, expected: T, new: T) -> T;
#[intrinsic]
pub fn __atomic_fence();
/// Waits while the `u32` at `addr` is `expected`, until `__notify` wakes
/// it or `timeout` nanoseconds pass (negative: no limit): 0 when woken, 1
/// when the value wasn't `expected`, 2 when the time ran out. Where no
/// other thread could change the value, a wait without a limit is a
/// deadlock, and the program stops.
#[intrinsic]
pub fn __wait(addr: usize, expected: u32, timeout: i64) -> u32;
/// Wakes at most `count` threads waiting at `addr`: how many it woke.
#[intrinsic]
pub fn __notify(addr: usize, count: u32) -> u32;
/// Whether a panic is unwinding (`std::thread::panicking`).
#[intrinsic]
pub fn __panicking() -> bool;
/// The address of the value a `&dyn Trait` points to (`D` is the
/// `dyn Trait`).
#[intrinsic]
pub fn __dyn_data<D: ?Sized>(r: &D) -> usize;
/// A number for the type `T`, the same for the same type (`TypeId::of`).
#[intrinsic]
pub fn __type_id<T: ?Sized>() -> u64;
/// The message of the panic `__catch` caught, put on the heap by the
/// host: its address, its length shifted 32, and the top bit if it had
/// arguments.
#[intrinsic]
pub fn __panic_message() -> u64;
// WASI Preview 1, for programs' operating system (`std::env`, `std::io`'s
// standard streams, `std::time`, `std::fs`). A mod can't use them: the
// game refuses a module that imports them.
#[wasi]
pub fn __wasi_args_sizes_get(argc: usize, buf_size: usize) -> i32;
#[wasi]
pub fn __wasi_args_get(argv: usize, buf: usize) -> i32;
#[wasi]
pub fn __wasi_environ_sizes_get(count: usize, buf_size: usize) -> i32;
#[wasi]
pub fn __wasi_environ_get(environ: usize, buf: usize) -> i32;
#[wasi]
pub fn __wasi_fd_write(fd: i32, iovs: usize, iovs_len: usize, written: usize) -> i32;
#[wasi]
pub fn __wasi_fd_read(fd: i32, iovs: usize, iovs_len: usize, read: usize) -> i32;
#[wasi]
pub fn __wasi_fd_fdstat_get(fd: i32, stat: usize) -> i32;
#[wasi]
pub fn __wasi_clock_time_get(id: u32, precision: u64, time: usize) -> i32;
#[wasi]
pub fn __wasi_sched_yield() -> i32;
#[wasi]
pub fn __wasi_poll_oneoff(subscriptions: usize, events: usize, count: usize, written: usize) -> i32;
#[wasi]
pub fn __wasi_fd_prestat_get(fd: i32, prestat: usize) -> i32;
#[wasi]
pub fn __wasi_fd_prestat_dir_name(fd: i32, path: usize, len: usize) -> i32;
#[wasi]
pub fn __wasi_path_open(dirfd: i32, dirflags: u32, path: usize, path_len: usize, oflags: u32, rights_base: u64, rights_inheriting: u64, fdflags: u32, fd: usize) -> i32;
#[wasi]
pub fn __wasi_fd_close(fd: i32) -> i32;
#[wasi]
pub fn __wasi_fd_readdir(fd: i32, buf: usize, buf_len: usize, cookie: u64, bufused: usize) -> i32;
#[wasi]
pub fn __wasi_path_create_directory(dirfd: i32, path: usize, path_len: usize) -> i32;
#[wasi]
pub fn __wasi_path_remove_directory(dirfd: i32, path: usize, path_len: usize) -> i32;
#[wasi]
pub fn __wasi_path_unlink_file(dirfd: i32, path: usize, path_len: usize) -> i32;
#[wasi]
pub fn __wasi_path_rename(dirfd: i32, path: usize, path_len: usize, new_dirfd: i32, new_path: usize, new_path_len: usize) -> i32;
#[wasi]
pub fn __wasi_path_filestat_get(dirfd: i32, flags: u32, path: usize, path_len: usize, filestat: usize) -> i32;
/// The programs a program runs (`std::process::Command`): Oxeon's own
/// functions, imported from `oxeon_process`, as WASI has no processes.
/// Each returns a WASI error number, or one of Oxeon's (1001 and up).
#[process]
pub fn __process_spawn(program: usize, len: usize, args: usize, args_len: usize, env: usize, env_len: usize, dir: usize, dir_len: i32, stdio: i32, out: usize) -> i32;
#[process]
pub fn __process_wait(child: u32, out: usize) -> i32;
#[process]
pub fn __process_try_wait(child: u32, out: usize) -> i32;
#[process]
pub fn __process_kill(child: u32) -> i32;
#[process]
pub fn __process_id(child: u32, out: usize) -> i32;
#[process]
pub fn __process_read(pipe: u32, buf: usize, len: usize, out: usize) -> i32;
#[process]
pub fn __process_write(pipe: u32, buf: usize, len: usize, out: usize) -> i32;
#[process]
pub fn __process_close(handle: u32) -> i32;
#[process]
pub fn __process_wait_output(child: u32, out: u32, err: u32, result: usize) -> i32;
#[process]
pub fn __process_take(handle: u32, buf: usize) -> i32;
/// The program's own process id (`std::process::id`): its runner's. It
/// needs no grant.
#[process]
pub fn __process_self_id() -> u32;
/// The terminal (`crossterm::terminal`): Oxeon's own functions, imported
/// from `oxeon_term`. Each returns a WASI error number but `is_raw`.
#[term]
pub fn __term_raw(on: i32) -> i32;
#[term]
pub fn __term_is_raw() -> i32;
#[term]
pub fn __term_size(out: usize) -> i32;
/// Reads standard input into `len` bytes at `buf` (empty without the
/// `stdin` grant), writing how many at `read`. Not WASI's `fd_read`: a
/// program's threads share WASI, and one waiting for input there would
/// keep the others from printing or reading the clock.
#[term]
pub fn __term_read(buf: usize, len: usize, read: usize) -> i32;
/// A program's connections (`std::net`): Oxeon's own functions, imported
/// from `oxeon_net`, as WASI Preview 1 can't open a connection. Each
/// returns a WASI error number.
#[net]
pub fn __net_tcp_connect(addr: usize, len: usize, out: usize) -> i32;
#[net]
pub fn __net_tcp_read(handle: u32, buf: usize, len: usize, out: usize) -> i32;
#[net]
pub fn __net_tcp_write(handle: u32, buf: usize, len: usize, out: usize) -> i32;
#[net]
pub fn __net_tcp_shutdown(handle: u32, how: i32) -> i32;
#[net]
pub fn __net_tcp_close(handle: u32) -> i32;
#[net]
pub fn __net_tcp_set_timeout(handle: u32, which: i32, nanos: u64) -> i32;
#[net]
pub fn __net_tcp_addr(handle: u32, peer: i32, buf: usize, len: usize, out: usize) -> i32;
#[net]
pub fn __net_tcp_listen(addr: usize, len: usize, out: usize) -> i32;
#[net]
pub fn __net_tcp_clone(handle: u32, out: usize) -> i32;
#[net]
pub fn __net_tcp_accept(handle: u32, out: usize, buf: usize, len: usize, out_len: usize) -> i32;
#[net]
pub fn __net_udp_bind(addr: usize, len: usize, out: usize) -> i32;
#[net]
pub fn __net_udp_connect(handle: u32, addr: usize, len: usize) -> i32;
#[net]
pub fn __net_udp_send(handle: u32, buf: usize, len: usize, addr: usize, addr_len: usize, out: usize) -> i32;
#[net]
pub fn __net_udp_send_addr(handle: u32, buf: usize, len: usize, addr: usize, out: usize) -> i32;
#[net]
pub fn __net_udp_recv(handle: u32, buf: usize, len: usize, peek: i32, out: usize, from: usize) -> i32;
#[net]
pub fn __net_udp_set(handle: u32, which: i32, value: u64) -> i32;
#[net]
pub fn __net_udp_get(handle: u32, which: i32, out: usize) -> i32;
/// TLS over the connection `handle` (`native_tls`): the host does the
/// handshake, and reading and writing go through `__net_tcp_read` and
/// `__net_tcp_write` with the handle it gives.
#[net]
pub fn __net_tls_connect(handle: u32, domain: usize, len: usize, roots: usize, roots_len: usize, flags: i32, out: usize, msg: usize, msg_len: usize, out_len: usize) -> i32;
/// Threads (`std::thread`): Oxeon's own functions, imported from
/// `oxeon_thread`. `spawn` starts a thread that calls `f(env)`, with a
/// stack of `stack` bytes (0, or a WASI error number); `current` is the
/// `thread` it was started with (0 in `main`'s), and `next_id` a new
/// thread's id.
#[thread]
pub fn __thread_spawn(f: fn(usize), env: usize, stack: usize, thread: usize) -> i32;
#[thread]
pub fn __thread_current() -> usize;
#[thread]
pub fn __thread_next_id() -> u64;
/// Calls `f`; `false` if it panicked (`std::panic::catch_unwind`).
#[intrinsic]
pub fn __catch<F: FnOnce()>(f: F) -> bool;
/// Ends the program with `code` (`std::process::exit`); the call traps.
#[intrinsic]
pub fn __exit(code: i32);
/// Ends the program abnormally (`std::process::abort`); the call traps.
#[intrinsic]
pub fn __abort();
#[intrinsic]
pub fn __size_of<T>() -> usize;
/// The size of what `r` points to: for a `dyn Trait`, or a struct ending
/// in one, from its method table.
#[intrinsic]
pub fn __size_of_val<T: ?Sized>(r: &T) -> usize;
/// The alignment of what `r` points to, the same way.
#[intrinsic]
pub fn __align_of_val<T: ?Sized>(r: &T) -> usize;
/// Whether dropping a `T` does anything (it, or something in it, has an
/// `impl Drop`), known when compiling.
#[intrinsic]
pub fn __needs_drop<T>() -> bool;
/// Whether `T` is `Copy`: its values can be copied byte for byte.
#[intrinsic]
pub fn __is_copy<T>() -> bool;
/// Whether the program's arithmetic panics on overflow (Rust's debug
/// builds) rather than wrapping (`[profile] overflow-checks = false`):
/// for the library's `pow`, which says so in its own words.
#[intrinsic]
pub fn __overflow_checks() -> bool;
#[intrinsic]
pub fn __align_of<T>() -> usize;
/// The size of `count` values of `T`; too many to address traps.
#[intrinsic]
pub fn __array_bytes<T>(count: usize) -> usize;
/// The length of the array type `A` (`N` of `[T; N]`), known when compiling.
#[intrinsic]
pub fn __array_len<A>() -> usize;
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
/// `memory.fill`: `len` bytes at `dst` set to `byte`.
#[intrinsic]
pub fn __fill(dst: usize, byte: u8, len: usize);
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
