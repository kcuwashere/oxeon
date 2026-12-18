//! A program's handle tables (its connections; its children and their
//! pipes): handles from 1, a closed handle's slot given out again, and
//! a cap on how many are open at once, so neither the host's descriptors
//! nor the table's memory grow with what the program opens and closes.

use std::sync::Arc;

/// How many handles a program may hold open in one table (connections,
/// or children and their pipes): Linux's usual limit on a process's open
/// files, which the program would meet built natively (256 children with
/// three pipes each fill it exactly).
pub(crate) const MAX_HANDLES: usize = 1024;

/// The same for an editor plugin: the editor's descriptors are shared by
/// all its plugins and its own files and sockets.
pub(crate) const PLUGIN_MAX_HANDLES: usize = 256;

enum Slot<T> {
    Open(Arc<T>),
    /// Taken out ([`Handles::take`]): neither given out again nor open,
    /// until it's put back or released.
    Taken,
    Free,
}

/// One table: by handle, less one.
pub(crate) struct Handles<T> {
    slots: Vec<Slot<T>>,
    /// The free slots' indices, the last freed given out first.
    free: Vec<usize>,
}

impl<T> Default for Handles<T> {
    fn default() -> Self {
        Handles {
            slots: Vec::new(),
            free: Vec::new(),
        }
    }
}

fn index(handle: i32) -> Option<usize> {
    (handle as u32 as usize).checked_sub(1)
}

impl<T> Handles<T> {
    /// How many are open or taken out.
    pub(crate) fn len(&self) -> usize {
        self.slots.len() - self.free.len()
    }

    /// A new handle for `item`; `None` (and `item` dropped) when `max`
    /// are already open.
    pub(crate) fn add(&mut self, item: T, max: usize) -> Option<u32> {
        if self.len() >= max {
            return None;
        }
        Some(self.add_arc(Arc::new(item)))
    }

    /// A new handle for `item` whatever the cap (its room was checked
    /// before).
    pub(crate) fn add_arc(&mut self, item: Arc<T>) -> u32 {
        match self.free.pop() {
            Some(i) => {
                self.slots[i] = Slot::Open(item);
                i as u32 + 1
            }
            None => {
                self.slots.push(Slot::Open(item));
                self.slots.len() as u32
            }
        }
    }

    /// The open `handle`.
    pub(crate) fn get(&self, handle: i32) -> Option<Arc<T>> {
        match self.slots.get(index(handle)?)? {
            Slot::Open(item) => Some(item.clone()),
            _ => None,
        }
    }

    /// Closes `handle`: what it held, its slot free again.
    pub(crate) fn remove(&mut self, handle: i32) -> Option<Arc<T>> {
        let i = index(handle)?;
        let slot = self.slots.get_mut(i)?;
        if !matches!(slot, Slot::Open(_)) {
            return None;
        }
        let Slot::Open(item) = std::mem::replace(slot, Slot::Free) else {
            unreachable!()
        };
        self.free.push(i);
        Some(item)
    }

    /// Takes the open `handle` out when `keep` says so: its slot stays
    /// its own until [`Handles::put`] or [`Handles::release`].
    pub(crate) fn take_if(&mut self, handle: i32, keep: impl Fn(&T) -> bool) -> Option<Arc<T>> {
        let slot = self.slots.get_mut(index(handle)?)?;
        match slot {
            Slot::Open(item) if keep(item) => {}
            _ => return None,
        }
        let Slot::Open(item) = std::mem::replace(slot, Slot::Taken) else {
            unreachable!()
        };
        Some(item)
    }

    /// Puts `item` in the taken-out `handle`.
    pub(crate) fn put(&mut self, handle: i32, item: Arc<T>) {
        if let Some(i) = index(handle)
            && let Some(slot @ Slot::Taken) = self.slots.get_mut(i)
        {
            *slot = Slot::Open(item);
        }
    }

    /// Frees the taken-out `handle`.
    pub(crate) fn release(&mut self, handle: i32) {
        if let Some(i) = index(handle)
            && let Some(slot @ Slot::Taken) = self.slots.get_mut(i)
        {
            *slot = Slot::Free;
            self.free.push(i);
        }
    }

    /// The open ones.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &Arc<T>> {
        self.slots.iter().filter_map(|s| match s {
            Slot::Open(item) => Some(item),
            _ => None,
        })
    }

    /// Empties the table: the open ones.
    pub(crate) fn drain(&mut self) -> impl Iterator<Item = Arc<T>> + '_ {
        self.free.clear();
        self.slots.drain(..).filter_map(|s| match s {
            Slot::Open(item) => Some(item),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capped_and_reused() {
        let mut t = Handles::default();
        let hs: Vec<u32> = (0..4).map(|i| t.add(i, 4).unwrap()).collect();
        assert_eq!(hs, [1, 2, 3, 4]);
        assert_eq!(t.add(9, 4), None);
        assert_eq!(t.remove(2).as_deref(), Some(&1));
        assert_eq!(t.remove(2), None);
        assert_eq!(t.get(2), None);
        // The closed slot is given out again: the table doesn't grow.
        assert_eq!(t.add(5, 4), Some(2));
        assert_eq!(t.slots.len(), 4);
        assert_eq!(t.get(0), None);
        assert_eq!(t.get(-1), None);
    }

    #[test]
    fn taken_slots_stay_reserved() {
        let mut t = Handles::default();
        let h = t.add(1, 2).unwrap() as i32;
        assert!(t.take_if(h, |&v| v == 2).is_none());
        let item = t.take_if(h, |&v| v == 1).unwrap();
        // Still counted, and not given to another while taken.
        assert_eq!(t.len(), 1);
        assert_eq!(t.add(2, 2), Some(2));
        assert_eq!(t.add(3, 2), None);
        t.put(h, item);
        assert_eq!(t.get(h).as_deref(), Some(&1));
        t.take_if(h, |_| true).unwrap();
        t.release(h);
        assert_eq!(t.len(), 1);
        assert_eq!(t.add(4, 2), Some(h as u32));
    }
}
