//! Declarations every mod is compiled with, after its own source (so the
//! mod's spans don't move). The language server analyzes files with them
//! too, so editors know these types.

/// The language's built-in types, compiled with every mod (after its own
/// source, so the mod's spans are unchanged).
pub const CORE_PRELUDE: &str = r#"
/// An optional value: `Some(value)` or `None`.
pub enum Option<T> { None, Some(T) }
/// The result of something that can fail: `Ok(value)` or `Err(error)`.
pub enum Result<T, E> { Ok(T), Err(E) }
use Option::{None, Some};
use Result::{Ok, Err};

impl<T> Option<T> {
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
}

/// A list that grows (Rust's `Vec`). Its memory lasts for the system call
/// it's made in (mods keep state in components).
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
    /// The elements, for `for x in v.iter()`.
    pub fn iter(&self) -> &Vec<T> { self }
    /// The elements to change, for `for x in v.iter_mut()`.
    pub fn iter_mut(&mut self) -> &mut Vec<T> { self }
    fn grow(&mut self) {
        let cap = if self.cap == 0 { 4 } else { self.cap * 2 };
        let ptr = __alloc(__array_bytes::<T>(cap), __align_of::<T>());
        __copy(ptr, self.ptr, self.len * __size_of::<T>());
        self.ptr = ptr;
        self.cap = cap;
    }
}

// Memory intrinsics, for the prelude's own types. Code generation does
// these directly; their bodies never run.
pub fn __alloc(size: usize, align: usize) -> usize { panic!() }
pub fn __size_of<T>() -> usize { panic!() }
pub fn __align_of<T>() -> usize { panic!() }
/// The size of `count` values of `T`; too many to address traps.
pub fn __array_bytes<T>(count: usize) -> usize { panic!() }
pub fn __write<T>(addr: usize, value: T) { panic!() }
pub fn __read<T>(addr: usize) -> T { panic!() }
pub fn __ref<'a, T>(addr: usize) -> &'a T { panic!() }
pub fn __mut<'a, T>(addr: usize) -> &'a mut T { panic!() }
pub fn __copy(dst: usize, src: usize, len: usize) { panic!() }
"#;

/// Bevy's types that every game provides to mods: the clock (filled from
/// Bevy's `Time` before each call), entities and commands. The plugin adds
/// these to the bindings it generates for the game's own types.
pub const BEVY_PRELUDE: &str = r#"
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
#[derive(Clone, Copy)]
pub struct Entity { bits: u64 }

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
"#;
