//! The game's events for mods' observers (`app.add_observer(on_hit)` with
//! `fn on_hit(hit: On<Hit>, ..)`): the host calls back into the mod when
//! the game triggers one, as Bevy calls a Rust observer.
//!
//! Bevy keeps observers per event type, which only a typed function can
//! name, so exposing an event type captures one ([`EventFns`]).

use std::any::TypeId;
use std::collections::HashMap;
use std::sync::Arc;

use bevy_ecs::prelude::*;
use bevy_reflect::Reflect;
use oxeon_compiler::SystemInfo;

use crate::bindings::OxeonBindings;
use crate::bridge::LoadedMod;

/// Typed access to the game's events of one type.
#[derive(Clone, Copy)]
pub(crate) struct EventFns {
    /// Spawns a mod's observer of this event type; its entity.
    pub observe: fn(&mut World, &OxeonBindings, &Arc<LoadedMod>, &SystemInfo) -> Entity,
}

impl EventFns {
    pub fn of<E: Event + Reflect>() -> Self {
        EventFns {
            observe: |world, bindings, m, system| {
                let observer = crate::systems::observer::<E>(world, bindings, m, system);
                world.spawn(observer).id()
            },
        }
    }
}

/// The typed functions for each event type the game exposed.
#[derive(Resource, Default)]
pub(crate) struct EventFnsMap(pub HashMap<TypeId, EventFns>);
