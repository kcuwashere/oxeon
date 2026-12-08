//! `String`s and `Vec`s in values crossing between the game and a mod.
//!
//! Their contents aren't in the value's bytes but elsewhere in the mod's
//! memory, which the value points to. Going into a call, the host copies
//! them into the call's data ([`Heap`]), after its rows: the call's heap
//! starts after the data, so the mod can grow, shrink or drop them as its
//! own. Coming back, the host reads what the value points to now
//! ([`Memory`]), checked: within the mod's memory, no more in all than the
//! mod's memory holds (a `Vec` of `Vec`s all pointing at one block can't
//! make the host copy it again and again), and UTF-8 for a `String`.

use std::collections::HashMap;

use oxeon_runtime::ModInstance;

/// Room for contents in a call's data: appended to it, at addresses in the
/// mod's memory starting at `base`.
pub(crate) struct Heap<'a> {
    pub buf: &'a mut Vec<u8>,
    base: usize,
    /// The most the call's data may take (the mod's memory).
    limit: usize,
}

impl<'a> Heap<'a> {
    pub fn new(buf: &'a mut Vec<u8>, base: usize, limit: usize) -> Heap<'a> {
        Heap { buf, base, limit }
    }

    /// Room for `len` bytes, aligned to `align`, zeroed: their address in
    /// the mod's memory and where they are in the data.
    pub fn alloc(&mut self, len: usize, align: usize) -> Result<(u32, usize), String> {
        let at = self.buf.len().next_multiple_of(align.max(1));
        let end = at
            .checked_add(len)
            .filter(|end| self.base.saturating_add(*end) <= self.limit)
            .ok_or_else(|| {
                format!(
                    "the call's data is more than the mod's memory can hold ({} bytes)",
                    self.limit
                )
            })?;
        self.buf.resize(end, 0);
        let addr = u32::try_from(self.base + at).map_err(|_| "past the mod's memory")?;
        Ok((addr, at))
    }
}

/// The mod's memory, read for what values point to.
pub(crate) trait Memory {
    /// The `len` bytes at `ptr`. `Err` if they're past the mod's memory,
    /// or past what may be read in all.
    fn read(&mut self, ptr: u32, len: usize) -> Result<Vec<u8>, String>;

    /// Counts `n` more against what may be read: each element of a `Vec`
    /// counts too, so one of empty values can't be endless, and one of
    /// bytes can't make the host build far more than the bytes.
    fn charge(&mut self, n: usize) -> Result<(), String>;
}

/// A mod instance's memory, while a call holds it: each read counts
/// against a budget (the mod's memory size), and with `record` set it is
/// kept, so the same reads can be made later from a [`Snapshot`].
pub(crate) struct Live<'a> {
    instance: &'a mut ModInstance,
    left: usize,
    pub record: bool,
    pub snapshot: Snapshot,
}

impl<'a> Live<'a> {
    pub fn new(instance: &'a mut ModInstance, budget: usize) -> Live<'a> {
        Live {
            instance,
            left: budget,
            record: false,
            snapshot: Snapshot::default(),
        }
    }

    pub fn instance(&mut self) -> &mut ModInstance {
        self.instance
    }
}

fn too_much(len: usize) -> String {
    format!("the mod's values point to more than its memory holds ({len} bytes more)")
}

impl Memory for Live<'_> {
    fn read(&mut self, ptr: u32, len: usize) -> Result<Vec<u8>, String> {
        if len > self.left {
            return Err(too_much(len));
        }
        self.left -= len;
        let bytes = self
            .instance
            .read_memory(ptr as usize, len)
            .map_err(|_| format!("a value points past the mod's memory ({len} bytes at {ptr})"))?;
        if self.record {
            self.snapshot.0.insert((ptr, len), bytes.clone());
        }
        Ok(bytes)
    }

    fn charge(&mut self, n: usize) -> Result<(), String> {
        self.left = self.left.checked_sub(n).ok_or_else(|| too_much(n))?;
        Ok(())
    }
}

/// What a call's values pointed to, read while the call held its
/// instance: commands are applied after it gave the instance back.
#[derive(Default)]
pub(crate) struct Snapshot(HashMap<(u32, usize), Vec<u8>>);

impl Memory for Snapshot {
    fn read(&mut self, ptr: u32, len: usize) -> Result<Vec<u8>, String> {
        self.0
            .get(&(ptr, len))
            .cloned()
            .ok_or_else(|| format!("{len} bytes at {ptr} weren't read when the call returned"))
    }

    /// (Charged when the snapshot was taken.)
    fn charge(&mut self, _: usize) -> Result<(), String> {
        Ok(())
    }
}

/// Memory for values with no `String` or `Vec`: never read.
pub(crate) struct NoMemory;

impl Memory for NoMemory {
    fn read(&mut self, _: u32, _: usize) -> Result<Vec<u8>, String> {
        Err("a value without a `String` or `Vec` points into the mod's memory".to_owned())
    }

    fn charge(&mut self, _: usize) -> Result<(), String> {
        Ok(())
    }
}

/// Bytes in memory, for tests: `base` is the first one's address.
#[cfg(test)]
pub(crate) struct Bytes {
    pub base: u32,
    pub bytes: Vec<u8>,
    pub left: usize,
}

#[cfg(test)]
impl Memory for Bytes {
    fn read(&mut self, ptr: u32, len: usize) -> Result<Vec<u8>, String> {
        if len > self.left {
            return Err(too_much(len));
        }
        self.left -= len;
        let start = ptr.checked_sub(self.base).ok_or("before the memory")? as usize;
        self.bytes
            .get(start..start.checked_add(len).ok_or("overflow")?)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| format!("a value points past the mod's memory ({len} bytes at {ptr})"))
    }

    fn charge(&mut self, n: usize) -> Result<(), String> {
        self.left = self.left.checked_sub(n).ok_or_else(|| too_much(n))?;
        Ok(())
    }
}
