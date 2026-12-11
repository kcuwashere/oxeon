impl ChildOf {
    /// The parent entity.
    pub fn parent(&self) -> Entity { self.0 }
}

impl Children {
    /// A bundle that gives its entity these children (what `children!`
    /// makes): `list`, a `Spawn(bundle)` or a tuple of them, is spawned
    /// child by child when the bundle is inserted. Its `Children` replace
    /// those the entity had, which lose their `ChildOf`.
    pub fn spawn<L>(list: L) -> SpawnRelatedBundle<ChildOf, L> {
        SpawnRelatedBundle { list, target: Children::default(), relationship: std::marker::PhantomData }
    }
    /// The children, in order.
    pub fn iter(&self) -> std::iter::Copied<std::slice::Iter<'_, Entity>> { self.0.iter().copied() }
}

impl std::ops::Deref for Children {
    type Target = [Entity];
    fn deref(&self) -> &[Entity] { self.0.as_slice() }
}

/// A bundle `Children::spawn` spawns as a child.
#[lang = "bevy_spawn"]
pub struct Spawn<B>(pub B);

/// What `children!` makes (see `Children::spawn`).
#[lang = "spawn_related_bundle"]
pub struct SpawnRelatedBundle<R, L> { list: L, target: Children, relationship: std::marker::PhantomData<R> }

/// Spawns children of an entity, for `EntityCommands::with_children`.
pub struct ChildSpawnerCommands { target: Entity, commands: Commands }

impl ChildSpawnerCommands {
    /// Spawns an entity with `bundle`, as a child of the target.
    pub fn spawn<B>(&mut self, bundle: B) -> EntityCommands {
        self.commands.spawn((bundle, ChildOf(self.target)))
    }
    /// The entity the children are spawned under.
    pub fn target_entity(&self) -> Entity { self.target }
}

impl EntityCommands {
    /// Spawns children of this entity: `func` spawns each, in order, with
    /// the `ChildSpawnerCommands` it's given.
    pub fn with_children<F: FnOnce(&mut ChildSpawnerCommands)>(self, func: F) -> EntityCommands {
        let mut spawner = ChildSpawnerCommands { target: self.entity, commands: Commands { unused: 0 } };
        func(&mut spawner);
        self
    }
    /// Spawns one child of this entity, with `bundle`.
    pub fn with_child<B>(self, bundle: B) -> EntityCommands {
        let mut commands = Commands { unused: 0 };
        commands.spawn((bundle, ChildOf(self.entity)));
        self
    }
}
