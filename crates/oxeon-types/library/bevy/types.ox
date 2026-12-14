
/// The game's clock (Bevy's `Time`).
pub struct Time { delta: f32, elapsed: f32 }
impl Time {
    /// Seconds since the previous frame.
    pub fn delta_secs(&self) -> f32 { self.delta }
    /// Seconds since the game started.
    pub fn elapsed_secs(&self) -> f32 { self.elapsed }
}

/// `Default::default()`, shorter (Bevy's `default`): `Sprite { flip_x: true, ..default() }`.
pub fn default<T: Default>() -> T { T::default() }

/// An entity (Bevy's `Entity`). Query it like a component, by value:
/// `Query<(Entity, &Health)>`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[lang = "entity"]
pub struct Entity { bits: u64 }

impl Entity {
    /// An entity that's never in the world: a stand-in until there's a
    /// real one.
    pub const PLACEHOLDER: Entity = Entity { bits: 1 };

    /// Its 64 bits: index, then generation (as Bevy's, and BRP's).
    pub fn to_bits(self) -> u64 { self.bits }

    /// The entity whose bits are `bits` ([`Entity::to_bits`]).
    pub fn from_bits(bits: u64) -> Entity {
        match Entity::try_from_bits(bits) {
            Some(entity) => entity,
            None => panic!("Attempted to initialize invalid bits as an entity"),
        }
    }

    /// The entity whose bits are `bits`, if they can be one's: its index
    /// is never `u32::MAX`.
    pub fn try_from_bits(bits: u64) -> Option<Entity> {
        if bits as u32 == u32::MAX { None } else { Some(Entity { bits }) }
    }
}

/// Why `query.get(entity)` found no row (Bevy's `QueryEntityError`): the
/// query doesn't match the entity. (A mod sees only the rows its query
/// matched, so an entity that isn't spawned is one the query doesn't
/// match, and Bevy's archetype isn't given.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[lang = "query_entity_error"]
pub enum QueryEntityError {
    QueryDoesNotMatch(Entity),
}

impl std::fmt::Display for QueryEntityError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            QueryEntityError::QueryDoesNotMatch(e) => write!(f, "The query does not match entity {}", e),
        }
    }
}

impl std::error::Error for QueryEntityError {}

/// One of the game's assets (Bevy's `Handle<A>`): an image, a sound, a
/// font... The mod holds a number for it; the host keeps the asset. Get one
/// from `AssetServer::load`, or from the game's components, and give it to
/// others (`sprite.image = handle.clone()`). `Handle::default()` is Bevy's
/// default handle.
#[lang = "handle"]
pub struct Handle<A> { id: u64 }

impl<A> Handle<A> {
    /// One of the handles the host gives every mod (Bevy's constant
    /// handles a built-in's default holds: Bevy UI's transparent image),
    /// by the id it has in each mod's table. For the game's declarations
    /// only: a mod naming any other id fails when the handle reaches the
    /// game.
    #[doc(hidden)]
    pub fn __given(id: u64) -> Handle<A> { Handle { id } }
}

impl<A> Clone for Handle<A> {
    fn clone(&self) -> Handle<A> { Handle { id: self.id } }
}

impl<A> PartialEq for Handle<A> {
    fn eq(&self, other: &Handle<A>) -> bool { self.id == other.id }
}

impl<A> Eq for Handle<A> {}

impl<A> Default for Handle<A> {
    fn default() -> Handle<A> { Handle { id: 0 } }
}

impl<A> std::fmt::Debug for Handle<A> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "Handle({})", self.id) }
}

/// A kind of asset (Bevy's `Asset`): the game's types that its exposed
/// components hold handles to (`Image`, ...).
pub trait Asset {}

/// Loads the game's assets from its assets folder (Bevy's `AssetServer`):
/// a system takes `Res<AssetServer>`. It needs the `assets` capability.
pub struct AssetServer { unused: u8 }

impl AssetServer {
    /// Starts loading the asset at `path` (in the game's assets folder),
    /// and gives its handle at once; Bevy loads it in the background. The
    /// same path gives an equal handle.
    pub fn load<A: Asset>(&self, path: &str) -> Handle<A> {
        Handle { id: self.load_id::<A>(path.as_ptr() as usize, path.len()) }
    }
    /// (Done by the host: the handle's id.)
    fn load_id<A>(&self, ptr: usize, len: usize) -> u64 { panic!() }
}

/// The methods the game gives mods on its resources (M10's host table).
/// The bindings' declarations of them call `HostTable.call`, with a struct
/// of their arguments; the game checks both against the method's.
#[doc(hidden)]
pub struct HostTable;

impl HostTable {
    /// (Done by the host: calls the game's method `name`, a string
    /// literal, with `args`.)
    pub fn call<A, R>(&self, name: &str, args: &A) -> R { panic!() }
}

/// Queues changes to the world (Bevy's `Commands`). They're applied after
/// the system returns.
pub struct Commands { unused: u8 }

/// Commands for one entity (Bevy's `EntityCommands`).
#[derive(Clone, Copy)]
pub struct EntityCommands { entity: Entity }

impl Commands {
    /// Spawns an entity with a component, or a tuple of components.
    pub fn spawn<B>(&mut self, bundle: B) -> EntityCommands { panic!() }
    /// Commands for an existing entity.
    pub fn entity(&mut self, entity: Entity) -> EntityCommands { EntityCommands { entity } }
    /// Triggers `event`: its observers run when the commands apply (the
    /// game's for an event type it gives mods, and those of every mod
    /// that declares the same event, by name and layout, for a mod's own).
    pub fn trigger<E>(&mut self, event: E) { panic!() }
}

impl EntityCommands {
    /// The entity these commands are for.
    pub fn id(&self) -> Entity { self.entity }
    /// Adds a component, or a tuple of components (replacing ones it has).
    pub fn insert<B>(self, bundle: B) -> EntityCommands { panic!() }
    /// Removes the entity and its components.
    pub fn despawn(self) { panic!() }
    /// Runs `observer`, a function whose first parameter is `On<E>`, each
    /// time an `E` targeting this entity is triggered: one of the game's
    /// events about an entity (an `EntityEvent`), or a lifecycle event
    /// (`On<Remove<Health>>`). The observer is despawned with the entity,
    /// and when the mod unloads or reloads.
    pub fn observe<S>(self, observer: S) -> EntityCommands { panic!() }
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
    /// Runs `observer`, a function whose first parameter is `On<E>`,
    /// each time the game triggers an `E` (`commands.trigger(..)`), when
    /// Bevy runs observers. The game's event types need
    /// `expose_event_to_mods`.
    pub fn add_observer<S>(&mut self, observer: S) -> &mut App { self }
    /// Adds `plugins` (a plugin, a function taking the `App`, or a tuple
    /// of these), building each in turn, now: what its `build` adds comes
    /// before what follows the call. Adding the same plugin twice is
    /// refused, as Bevy panics.
    pub fn add_plugins<P: Plugins>(&mut self, plugins: P) -> &mut App {
        plugins.add_to_app(self);
        self
    }
}

/// Writes a system's `Local<T>` its first value, `T::default()`, at
/// `ptr`: the host calls it (an instance per `T`) before the system's
/// first call, and keeps the value between calls.
#[lang = "local_default"]
pub fn __local_default<T: Default>(ptr: usize) {
    __write::<T>(ptr, T::default());
}

/// A part of a game (Bevy's `Plugin`): `app.add_plugins(MyPlugin)` runs
/// its `build` with the `App`. A function taking `&mut App` is one too.
#[lang = "plugin"]
pub trait Plugin {
    /// Adds the plugin's systems, observers, resources and messages.
    fn build(&self, app: &mut App);
    /// Whether the plugin can be added only once (Bevy's default). A
    /// plugin returning the constant `false` can be added again.
    fn is_unique(&self) -> bool {
        true
    }
}

impl<T: Fn(&mut App)> Plugin for T {
    fn build(&self, app: &mut App) {
        self(app);
    }
}

/// What `App::add_plugins` takes: a plugin, or a tuple of plugins (up to
/// 15, added in order), as Bevy's sealed `Plugins<Marker>` (without its
/// marker, which tells Bevy's impls apart for the trait solver).
pub trait Plugins {
    #[doc(hidden)]
    fn add_to_app(self, app: &mut App);
}

impl<P: Plugin> Plugins for P {
    fn add_to_app(self, app: &mut App) {
        self.build(app);
    }
}

impl Plugins for () {
    fn add_to_app(self, app: &mut App) {}
}
impl<P0: Plugins> Plugins for (P0,) {
    fn add_to_app(self, app: &mut App) {
        let (p0,) = self;
        p0.add_to_app(app);
    }
}
impl<P0: Plugins, P1: Plugins> Plugins for (P0, P1) {
    fn add_to_app(self, app: &mut App) {
        let (p0, p1) = self;
        p0.add_to_app(app); p1.add_to_app(app);
    }
}
impl<P0: Plugins, P1: Plugins, P2: Plugins> Plugins for (P0, P1, P2) {
    fn add_to_app(self, app: &mut App) {
        let (p0, p1, p2) = self;
        p0.add_to_app(app); p1.add_to_app(app); p2.add_to_app(app);
    }
}
impl<P0: Plugins, P1: Plugins, P2: Plugins, P3: Plugins> Plugins for (P0, P1, P2, P3) {
    fn add_to_app(self, app: &mut App) {
        let (p0, p1, p2, p3) = self;
        p0.add_to_app(app); p1.add_to_app(app); p2.add_to_app(app); p3.add_to_app(app);
    }
}
impl<P0: Plugins, P1: Plugins, P2: Plugins, P3: Plugins, P4: Plugins> Plugins for (P0, P1, P2, P3, P4) {
    fn add_to_app(self, app: &mut App) {
        let (p0, p1, p2, p3, p4) = self;
        p0.add_to_app(app); p1.add_to_app(app); p2.add_to_app(app); p3.add_to_app(app); p4.add_to_app(app);
    }
}
impl<P0: Plugins, P1: Plugins, P2: Plugins, P3: Plugins, P4: Plugins, P5: Plugins> Plugins for (P0, P1, P2, P3, P4, P5) {
    fn add_to_app(self, app: &mut App) {
        let (p0, p1, p2, p3, p4, p5) = self;
        p0.add_to_app(app); p1.add_to_app(app); p2.add_to_app(app); p3.add_to_app(app); p4.add_to_app(app); p5.add_to_app(app);
    }
}
impl<P0: Plugins, P1: Plugins, P2: Plugins, P3: Plugins, P4: Plugins, P5: Plugins, P6: Plugins> Plugins for (P0, P1, P2, P3, P4, P5, P6) {
    fn add_to_app(self, app: &mut App) {
        let (p0, p1, p2, p3, p4, p5, p6) = self;
        p0.add_to_app(app); p1.add_to_app(app); p2.add_to_app(app); p3.add_to_app(app); p4.add_to_app(app); p5.add_to_app(app); p6.add_to_app(app);
    }
}
impl<P0: Plugins, P1: Plugins, P2: Plugins, P3: Plugins, P4: Plugins, P5: Plugins, P6: Plugins, P7: Plugins> Plugins for (P0, P1, P2, P3, P4, P5, P6, P7) {
    fn add_to_app(self, app: &mut App) {
        let (p0, p1, p2, p3, p4, p5, p6, p7) = self;
        p0.add_to_app(app); p1.add_to_app(app); p2.add_to_app(app); p3.add_to_app(app); p4.add_to_app(app); p5.add_to_app(app); p6.add_to_app(app); p7.add_to_app(app);
    }
}
impl<P0: Plugins, P1: Plugins, P2: Plugins, P3: Plugins, P4: Plugins, P5: Plugins, P6: Plugins, P7: Plugins, P8: Plugins> Plugins for (P0, P1, P2, P3, P4, P5, P6, P7, P8) {
    fn add_to_app(self, app: &mut App) {
        let (p0, p1, p2, p3, p4, p5, p6, p7, p8) = self;
        p0.add_to_app(app); p1.add_to_app(app); p2.add_to_app(app); p3.add_to_app(app); p4.add_to_app(app); p5.add_to_app(app); p6.add_to_app(app); p7.add_to_app(app); p8.add_to_app(app);
    }
}
impl<P0: Plugins, P1: Plugins, P2: Plugins, P3: Plugins, P4: Plugins, P5: Plugins, P6: Plugins, P7: Plugins, P8: Plugins, P9: Plugins> Plugins for (P0, P1, P2, P3, P4, P5, P6, P7, P8, P9) {
    fn add_to_app(self, app: &mut App) {
        let (p0, p1, p2, p3, p4, p5, p6, p7, p8, p9) = self;
        p0.add_to_app(app); p1.add_to_app(app); p2.add_to_app(app); p3.add_to_app(app); p4.add_to_app(app); p5.add_to_app(app); p6.add_to_app(app); p7.add_to_app(app); p8.add_to_app(app); p9.add_to_app(app);
    }
}
impl<P0: Plugins, P1: Plugins, P2: Plugins, P3: Plugins, P4: Plugins, P5: Plugins, P6: Plugins, P7: Plugins, P8: Plugins, P9: Plugins, P10: Plugins> Plugins for (P0, P1, P2, P3, P4, P5, P6, P7, P8, P9, P10) {
    fn add_to_app(self, app: &mut App) {
        let (p0, p1, p2, p3, p4, p5, p6, p7, p8, p9, p10) = self;
        p0.add_to_app(app); p1.add_to_app(app); p2.add_to_app(app); p3.add_to_app(app); p4.add_to_app(app); p5.add_to_app(app); p6.add_to_app(app); p7.add_to_app(app); p8.add_to_app(app); p9.add_to_app(app); p10.add_to_app(app);
    }
}
impl<P0: Plugins, P1: Plugins, P2: Plugins, P3: Plugins, P4: Plugins, P5: Plugins, P6: Plugins, P7: Plugins, P8: Plugins, P9: Plugins, P10: Plugins, P11: Plugins> Plugins for (P0, P1, P2, P3, P4, P5, P6, P7, P8, P9, P10, P11) {
    fn add_to_app(self, app: &mut App) {
        let (p0, p1, p2, p3, p4, p5, p6, p7, p8, p9, p10, p11) = self;
        p0.add_to_app(app); p1.add_to_app(app); p2.add_to_app(app); p3.add_to_app(app); p4.add_to_app(app); p5.add_to_app(app); p6.add_to_app(app); p7.add_to_app(app); p8.add_to_app(app); p9.add_to_app(app); p10.add_to_app(app); p11.add_to_app(app);
    }
}
impl<P0: Plugins, P1: Plugins, P2: Plugins, P3: Plugins, P4: Plugins, P5: Plugins, P6: Plugins, P7: Plugins, P8: Plugins, P9: Plugins, P10: Plugins, P11: Plugins, P12: Plugins> Plugins for (P0, P1, P2, P3, P4, P5, P6, P7, P8, P9, P10, P11, P12) {
    fn add_to_app(self, app: &mut App) {
        let (p0, p1, p2, p3, p4, p5, p6, p7, p8, p9, p10, p11, p12) = self;
        p0.add_to_app(app); p1.add_to_app(app); p2.add_to_app(app); p3.add_to_app(app); p4.add_to_app(app); p5.add_to_app(app); p6.add_to_app(app); p7.add_to_app(app); p8.add_to_app(app); p9.add_to_app(app); p10.add_to_app(app); p11.add_to_app(app); p12.add_to_app(app);
    }
}
impl<P0: Plugins, P1: Plugins, P2: Plugins, P3: Plugins, P4: Plugins, P5: Plugins, P6: Plugins, P7: Plugins, P8: Plugins, P9: Plugins, P10: Plugins, P11: Plugins, P12: Plugins, P13: Plugins> Plugins for (P0, P1, P2, P3, P4, P5, P6, P7, P8, P9, P10, P11, P12, P13) {
    fn add_to_app(self, app: &mut App) {
        let (p0, p1, p2, p3, p4, p5, p6, p7, p8, p9, p10, p11, p12, p13) = self;
        p0.add_to_app(app); p1.add_to_app(app); p2.add_to_app(app); p3.add_to_app(app); p4.add_to_app(app); p5.add_to_app(app); p6.add_to_app(app); p7.add_to_app(app); p8.add_to_app(app); p9.add_to_app(app); p10.add_to_app(app); p11.add_to_app(app); p12.add_to_app(app); p13.add_to_app(app);
    }
}
impl<P0: Plugins, P1: Plugins, P2: Plugins, P3: Plugins, P4: Plugins, P5: Plugins, P6: Plugins, P7: Plugins, P8: Plugins, P9: Plugins, P10: Plugins, P11: Plugins, P12: Plugins, P13: Plugins, P14: Plugins> Plugins for (P0, P1, P2, P3, P4, P5, P6, P7, P8, P9, P10, P11, P12, P13, P14) {
    fn add_to_app(self, app: &mut App) {
        let (p0, p1, p2, p3, p4, p5, p6, p7, p8, p9, p10, p11, p12, p13, p14) = self;
        p0.add_to_app(app); p1.add_to_app(app); p2.add_to_app(app); p3.add_to_app(app); p4.add_to_app(app); p5.add_to_app(app); p6.add_to_app(app); p7.add_to_app(app); p8.add_to_app(app); p9.add_to_app(app); p10.add_to_app(app); p11.add_to_app(app); p12.add_to_app(app); p13.add_to_app(app); p14.add_to_app(app);
    }
}

/// The event an observer runs for (Bevy's `On`): it derefs to the event,
/// so `damage.amount` reads its field, as `damage.event().amount` does.
pub struct On<E> { event: E }

impl<E> On<E> {
    /// The event that was triggered.
    pub fn event(&self) -> &E { &self.event }
}

impl<E> std::ops::Deref for On<E> {
    type Target = E;
    fn deref(&self) -> &E { &self.event }
}

/// Bevy's query filters: `Query<&mut Health, With<Boss>>` matches only
/// the entities that have a `Boss`. The checker knows them by these lang
/// items, so a mod's own `With<T>` isn't one.
#[lang = "query_with"]
pub struct With<T> { components: std::marker::PhantomData<T> }
/// Only the entities without a `T`.
#[lang = "query_without"]
pub struct Without<T> { components: std::marker::PhantomData<T> }
/// Only the entities whose `T` changed since the system last ran.
#[lang = "query_changed"]
pub struct Changed<T> { components: std::marker::PhantomData<T> }
/// Only the entities whose `T` was added since the system last ran.
#[lang = "query_added"]
pub struct Added<T> { components: std::marker::PhantomData<T> }
/// Bevy's `Or<(F1, F2, ..)>`: mods can't filter by it yet, and a system
/// that does isn't compiled (with a note).
#[lang = "query_or"]
pub struct Or<T> { filters: std::marker::PhantomData<T> }

/// Bevy's lifecycle events, for `On<Add<T>>` and the others: `T` (a
/// component, or a tuple of them, any of which) was added to `entity`.
/// Runs before `Insert`.
#[lang = "lifecycle_add"]
pub struct Add<B> { pub entity: Entity, components: std::marker::PhantomData<B> }
/// A `T` was inserted into `entity`, whether or not it had one.
#[lang = "lifecycle_insert"]
pub struct Insert<B> { pub entity: Entity, components: std::marker::PhantomData<B> }
/// `entity`'s `T` is about to be replaced or removed: still there.
#[lang = "lifecycle_discard"]
pub struct Discard<B> { pub entity: Entity, components: std::marker::PhantomData<B> }
/// `entity`'s `T` is about to be removed: still there.
#[lang = "lifecycle_remove"]
pub struct Remove<B> { pub entity: Entity, components: std::marker::PhantomData<B> }
/// `entity`, holding a `T`, is about to be despawned.
#[lang = "lifecycle_despawn"]
pub struct Despawn<B> { pub entity: Entity, components: std::marker::PhantomData<B> }

/// Any error, as a system returns it (Bevy's `BevyError`): `?` converts
/// one, and `"text".into()` makes one. It prints as the error it holds.
pub struct BevyError { error: Box<dyn std::error::Error> }

impl<E: std::error::Error> From<E> for BevyError {
    fn from(error: E) -> BevyError { BevyError { error: Box::new(error) } }
}

impl From<&str> for BevyError {
    fn from(text: &str) -> BevyError { BevyError { error: text.into() } }
}

impl From<String> for BevyError {
    fn from(text: String) -> BevyError { BevyError { error: text.into() } }
}

impl std::fmt::Display for BevyError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "{}", self.error) }
}

impl std::fmt::Debug for BevyError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "{:?}", self.error) }
}

/// What a system that can fail returns (Bevy's `Result`): `-> Result`
/// for `Result<(), BevyError>`. An `Err` is reported to the game. It's
/// `bevy::prelude::Result`: a mod has it with `use bevy::prelude::*`.
#[oxeon_host_only]
pub type Result<T = (), E = BevyError> = std::result::Result<T, E>;
