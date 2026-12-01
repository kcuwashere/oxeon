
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
