//! Messages for mods: the game's (Bevy's `Messages<M>`), and messages mods
//! define themselves.
//!
//! Bevy keeps each message type in its own generic `Messages<M>` resource,
//! which reflection can't reach, so exposing a message type captures typed
//! functions for it ([`MessageFns`]). Messages a mod declares itself live in
//! [`ModMessages`], keyed by name and layout, so two mods that declare the
//! same message struct can talk to each other.

use std::any::{Any, TypeId};
use std::collections::{HashMap, HashSet};

use bevy_ecs::component::ComponentId;
use bevy_ecs::message::{Message, MessageCursor, Messages};
use bevy_ecs::prelude::*;
use bevy_ecs::ptr::Ptr;
use bevy_reflect::{FromReflect, PartialReflect, Reflect};
use oxeon_compiler::layout::{FieldType, LayoutRef};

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
    /// The queue for a message type: its name and layout, with the
    /// layouts of the structs and enums it holds, so mods only share
    /// messages that are laid out the same all the way down.
    pub fn key(name: &str, layout: LayoutRef<'_>) -> String {
        // Each layout once, however many fields use it (names are unique
        // in a set).
        fn describe<'a>(layout: LayoutRef<'a>, seen: &mut HashSet<&'a str>, out: &mut String) {
            if !seen.insert(layout.name()) {
                return;
            }
            let l = layout.layout();
            out.push_str(&format!(
                " / {} {} {:?} {:?}",
                l.name, l.size, l.fields, l.variants
            ));
            let fields = layout
                .fields()
                .chain(layout.variants().flat_map(|v| v.fields()));
            for f in fields {
                if let FieldType::Struct(inner) | FieldType::Enum(inner) = f.ty() {
                    describe(inner, seen, out);
                }
            }
        }
        let mut key = name.to_owned();
        describe(layout, &mut HashSet::new(), &mut key);
        key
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

#[cfg(test)]
mod tests {
    use super::*;
    use oxeon_compiler::layout::Layouts;
    use oxeon_compiler::{FieldLayout, Layout, VariantLayout};

    /// `Ping { mode: Mode }` from a mod whose `Mode` has the given variants.
    fn ping(variants: &[&str]) -> Layouts {
        let field = |name: &str, ty: &str, offset| FieldLayout {
            name: name.to_owned(),
            ty: ty.to_owned(),
            offset,
        };
        Layouts::new([
            Layout {
                name: "Ping".to_owned(),
                size: 4,
                align: 4,
                fields: vec![field("mode", "Mode", 0)],
                ..Layout::default()
            },
            Layout {
                name: "Mode".to_owned(),
                size: 4,
                align: 4,
                variants: variants
                    .iter()
                    .map(|v| VariantLayout {
                        name: (*v).to_owned(),
                        fields: Vec::new(),
                    })
                    .collect(),
                ..Layout::default()
            },
        ])
        .unwrap()
    }

    /// Mods share a message type only if it's laid out the same all the
    /// way down: the same top-level fields aren't enough when an enum they
    /// hold has other variants.
    #[test]
    fn message_keys_cover_nested_layouts() {
        let key = |variants: &[&str]| ModMessages::key("Ping", ping(variants).get("Ping").unwrap());
        assert_eq!(key(&["On", "Off"]), key(&["On", "Off"]));
        assert_ne!(key(&["On", "Off"]), key(&["Off", "On"]));
        assert_ne!(key(&["On", "Off"]), key(&["On", "Off", "Broken"]));
    }
}
