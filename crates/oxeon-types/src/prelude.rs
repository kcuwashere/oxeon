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
}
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
