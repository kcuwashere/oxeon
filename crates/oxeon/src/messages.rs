//! Messages for mods: the game's (Bevy's `Messages<M>`), and messages mods
//! define themselves.
//!
//! Bevy keeps each message type in its own generic `Messages<M>` resource,
//! which reflection can't reach, so exposing a message type captures typed
//! functions for it ([`MessageFns`]). Messages a mod declares itself live in
//! [`ModMessages`], keyed by name and layout, so two mods that declare the
//! same message struct can talk to each other.

use std::any::{Any, TypeId};
use std::collections::HashMap;

use bevy_ecs::component::ComponentId;
use bevy_ecs::message::{Message, MessageCursor, Messages};
use bevy_ecs::prelude::*;
use bevy_ecs::ptr::Ptr;
use bevy_reflect::{FromReflect, PartialReflect, Reflect};
use oxeon_compiler::Layout;

/// A reader's position in the game's messages of one type.
pub(crate) type Cursor = Box<dyn Any + Send + Sync>;

/// Typed access to the game's messages of one type.
#[derive(Clone, Copy)]
pub(crate) struct MessageFns {
    pub new_cursor: fn() -> Cursor,
    /// The component id of the `Messages<M>` resource (a component on its
    /// own entity), if the game added the message type.
    pub resource: fn(&World) -> Option<ComponentId>,
    /// The messages after the cursor, as reflected values.
    ///
    /// # Safety
    ///
    /// `messages` points at the `Messages<M>` resource of this type.
    pub read: unsafe fn(Ptr<'_>, &mut Cursor) -> Vec<Box<dyn PartialReflect>>,
    /// Sends a message built from a reflected value; false if it doesn't
    /// convert.
    pub write: fn(&mut World, &dyn PartialReflect) -> bool,
    /// Whether `write` would work: the value makes a message.
    pub check: fn(&dyn PartialReflect) -> bool,
}

impl MessageFns {
    pub fn of<M: Message + Reflect + FromReflect>() -> Self {
        MessageFns {
            new_cursor: || Box::new(MessageCursor::<M>::default()),
            resource: |world| {
                world
                    .components()
                    .get_id(std::any::TypeId::of::<Messages<M>>())
            },
            read: |messages, cursor| {
                // SAFETY: the caller passes a `Messages<M>`.
                let messages = unsafe { messages.deref::<Messages<M>>() };
                let cursor = cursor
                    .downcast_mut::<MessageCursor<M>>()
                    .expect("a cursor for this message type");
                cursor
                    .read(messages)
                    .filter_map(|m| m.reflect_clone().ok())
                    .map(|m| m.into_partial_reflect())
                    .collect()
            },
            check: |value| M::from_reflect(value).is_some(),
            write: |world, value| match M::from_reflect(value) {
                Some(message) => {
                    world.write_message(message);
                    true
                }
                None => false,
            },
        }
    }
}

/// The typed functions for each message type the game exposed.
#[derive(Resource, Default)]
pub(crate) struct MessageFnsMap(pub HashMap<TypeId, MessageFns>);

/// Messages mods declared themselves. Like Bevy's, a message can be read
/// during the frame it's sent and the next one.
#[derive(Resource, Default)]
pub(crate) struct ModMessages {
    frame: u64,
    next_id: u64,
    /// By [`ModMessages::key`]: (id, frame sent, bytes).
    queues: HashMap<String, Vec<(u64, u64, Vec<u8>)>>,
}

impl ModMessages {
    /// The queue for a message type: its name and layout, so mods only
    /// share messages that are laid out the same.
    pub fn key(name: &str, layout: &Layout) -> String {
        format!("{name} {:?}", layout.fields)
    }

    /// Starts a frame: messages older than the previous frame are dropped.
    pub fn new_frame(&mut self) {
        self.frame += 1;
        let frame = self.frame;
        for queue in self.queues.values_mut() {
            queue.retain(|(_, sent, _)| sent + 1 >= frame);
        }
    }

    pub fn write(&mut self, key: String, bytes: Vec<u8>) {
        self.next_id += 1;
        let entry = (self.next_id, self.frame, bytes);
        self.queues.entry(key).or_default().push(entry);
    }

    /// The messages after id `last`, and the newest id seen.
    pub fn read_since(&self, key: &str, last: u64) -> (Vec<Vec<u8>>, u64) {
        let Some(queue) = self.queues.get(key) else {
            return (Vec::new(), last);
        };
        let new: Vec<&(u64, u64, Vec<u8>)> = queue.iter().filter(|(id, ..)| *id > last).collect();
        let newest = new.last().map_or(last, |(id, ..)| *id);
        (new.into_iter().map(|(_, _, b)| b.clone()).collect(), newest)
    }
}
