//! What closures observing entities capture
//! (`commands.entity(e).observe(move |ev: On<E>, ..| ..)`), kept between
//! calls. Each call's heap is freed after it, so a closure value holding a
//! `String`, `Vec` or `Box` would point at memory the next call reuses:
//! the host copies the closure value out of the mod's memory with what
//! its captures own ([`save_within`], following the compiler's [`HeapShape`]),
//! as an [`Image`] laid out as it would be at address 0, and puts it back
//! into the next call's data with its pointers moved there
//! ([`Image::place`]). The host never follows a pointer but through
//! [`Memory`]'s checked reads, and never hands the mod one of its own: the
//! captures live in the mod's memory while it runs.
//!
//! When the observer goes (despawned with its entity, by `uninstall`, on
//! reload) its [`Kept`] queues the closure value for dropping in the mod
//! (its `Drop` impls run: a capture whose `drop` logs, logs), if the
//! compiler exported a drop for it; [`run_drops`] runs the queue after
//! the mod's commands apply, each frame, and when the mod unloads.

use std::sync::{Arc, Mutex};

use bevy_ecs::prelude::*;
use std::collections::HashMap;

use oxeon_compiler::layout::{Field, FieldType, LayoutRef};
use oxeon_compiler::{HeapNode, HeapShape};
use oxeon_runtime::{HostCall, ModInstance, Value};

use crate::bridge::{self, LoadedMod};
use crate::events::{MAX_CAPTURE_BYTES, SharedObserverCounts};
use crate::failures::CallFailure;
use crate::heap::Memory;

/// A closure value and the memory its captures own, as the host keeps
/// it: the value at offset 0, then each block it points to (aligned as
/// its contents need, up to 8), with every pointer an offset in `bytes`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Image {
    pub bytes: Vec<u8>,
    /// Where `bytes` holds a pointer (a 32-bit offset in `bytes`).
    pub relocs: Vec<u32>,
    /// Where `bytes` holds an `Arc`'s pointer (left 0), and the block of
    /// the mod's [`ArcStore`] it points to: blocks aren't copied into the
    /// image, as other kept values may hold clones of the same `Arc`. A
    /// `std::sync::Weak`'s pointer is one too, its offset marked [`WEAK`].
    pub arcs: Vec<(u32, u32)>,
}

/// Marks an [`Image::arcs`] entry as a `std::sync::Weak`'s pointer to
/// the block rather than an `Arc`'s: a bit of its offset, as offsets in
/// an image stay below it ([`walk`] refuses one past). Images are the
/// host's, never read from the mod.
pub(crate) const WEAK: u32 = 1 << 31;

/// An [`Image::arcs`] entry's offset, and whether it's a `Weak`'s.
fn arc_at(entry: u32) -> (usize, bool) {
    ((entry & !WEAK) as usize, entry & WEAK != 0)
}

/// How many `Arc`s and how many `Weak`s point to a block.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Holders {
    strong: u32,
    weak: u32,
}

impl Holders {
    fn add(&mut self, weak: bool, n: u32) {
        let c = if weak {
            &mut self.weak
        } else {
            &mut self.strong
        };
        *c = c.saturating_add(n);
    }

    /// One `Weak` (`weak`), or one `Arc`.
    fn one(weak: bool) -> Holders {
        let mut h = Holders::default();
        h.add(weak, 1);
        h
    }

    fn minus(self, other: Holders) -> Holders {
        Holders {
            strong: self.strong.saturating_sub(other.strong),
            weak: self.weak.saturating_sub(other.weak),
        }
    }
}

impl Image {
    /// Plain bytes, pointing nowhere.
    pub fn plain(bytes: Vec<u8>) -> Image {
        Image {
            bytes,
            ..Image::default()
        }
    }

    /// The room it takes, counted against [`MAX_CAPTURE_BYTES`] (the
    /// `Arc` blocks it points to are counted once, by the [`ArcStore`]).
    pub fn room(&self) -> usize {
        self.bytes
            .len()
            .saturating_add(self.relocs.len().saturating_mul(4))
            .saturating_add(self.arcs.len().saturating_mul(8))
    }

    /// [`Self::place`], with the `Arc` blocks it points to placed after it
    /// (once per call, however many values placed point to one, so they
    /// share it as their clones do): their addresses in `placed`.
    pub fn place_with(
        &self,
        buf: &mut Vec<u8>,
        base: usize,
        store: &ArcStore,
        placed: &mut ArcPlaced,
    ) -> Result<(), String> {
        let at = buf.len();
        self.place(buf, base)?;
        let mut waiting: Vec<(usize, &[(u32, u32)])> = vec![(at, &self.arcs)];
        while let Some((at, arcs)) = waiting.pop() {
            for &(entry, id) in arcs {
                let (off, weak) = arc_at(entry);
                placed.refs.entry(id).or_default().add(weak, 1);
                let addr = match placed.at.get(&id) {
                    Some(&addr) => addr,
                    None => {
                        let block = store
                            .blocks
                            .get(&id)
                            .ok_or("the captures hold an `Arc` the host doesn't keep")?;
                        buf.resize(buf.len().div_ceil(8) * 8, 0);
                        let to = buf.len();
                        block.image.place(buf, base)?;
                        let addr = u32::try_from(base + to)
                            .map_err(|_| "the captures are past the mod's memory")?;
                        placed.at.insert(id, addr);
                        placed.by_addr.insert(addr, id);
                        waiting.push((to, &block.image.arcs));
                        addr
                    }
                };
                set_word(buf, at + off, addr)?;
            }
        }
        buf.resize(buf.len().div_ceil(8) * 8, 0);
        Ok(())
    }

    /// Appends it to `buf` (whose length is `at`, 8-aligned), the mod's
    /// address `base + at`, with its pointers moved there.
    pub fn place(&self, buf: &mut Vec<u8>, base: usize) -> Result<(), String> {
        let at = buf.len();
        let to = u32::try_from(base + at).map_err(|_| "the captures are past the mod's memory")?;
        buf.extend_from_slice(&self.bytes);
        for &r in &self.relocs {
            let r = at + r as usize;
            let word = buf
                .get_mut(r..r + 4)
                .ok_or("the captures point past themselves")?;
            let v = u32::from_le_bytes(word.try_into().expect("4 bytes"))
                .checked_add(to)
                .ok_or("the captures are past the mod's memory")?;
            word.copy_from_slice(&v.to_le_bytes());
        }
        Ok(())
    }
}

/// A mod's `Arc`s held by what the host keeps (closure observers'
/// captures, `Local`s, closure systems' captures): one block per
/// allocation, its `ArcInner` (counts at 0 and 4, then the value) as an
/// [`Image`], shared by every kept value holding a clone, so a write
/// through one is seen through the others and `Arc::strong_count` counts
/// them all, as in Rust. A call places the blocks its values point to
/// once ([`Image::place_with`]) and saves them back by address
/// ([`ArcSave`]); [`ArcStore::commit`] keeps what a call that checked
/// left. A `std::sync::Weak` points to the same block, counted apart:
/// when no kept `Arc` points to a block any more its value goes (dropped
/// in the mod by the last one's drop, or let go with it), and the block
/// stays, its counts only, until no kept `Weak` points to it either.
#[derive(Default)]
pub(crate) struct ArcStore {
    blocks: HashMap<u32, ArcBlock>,
    next: u32,
    /// The room the blocks take, counted once with the mod's kept values
    /// (under [`ArcShared`]'s name in its `KeptBytes`).
    room: usize,
    /// Whether a call holds the store ([`ArcShared::enter`]).
    busy: Busy,
    /// Values the call holding the store had placed and that were let go
    /// while it waited on the machine: let go when it ends without
    /// keeping what it left (its own end decides otherwise).
    lent: Vec<Image>,
    /// How many `Arc`s and `Weak`s to each block were let go while a
    /// call held the store: taken off the counts the call saves for it.
    released: HashMap<u32, Holders>,
}

/// Who holds an [`ArcStore`].
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
enum Busy {
    #[default]
    Free,
    /// A call that runs (bounded by the mod's limits on a call).
    Held,
    /// A call that waits on the machine across frames (an editor
    /// plugin's): the mod's other calls don't run meanwhile.
    Waiting,
}

struct ArcBlock {
    image: Image,
    /// What reads it again: `shape`'s node `inner` for the value.
    shape: Arc<HeapShape>,
    size: u32,
    inner: Option<u32>,
    /// How many `Arc` and `Weak` pointers kept values and other blocks
    /// hold to it.
    holders: Holders,
    /// Whether it holds its value: not once its strong count is 0 (the
    /// image is then its counts, and zeros).
    alive: bool,
}

/// The blocks of an [`ArcStore`] a call placed: their addresses, and how
/// many pointers to each the values placed hold.
#[derive(Default)]
pub(crate) struct ArcPlaced {
    at: HashMap<u32, u32>,
    by_addr: HashMap<u32, u32>,
    refs: HashMap<u32, Holders>,
}

/// A block an [`ArcSave`] has yet to read: its id, address, shape (and
/// node of the value), and size.
type WaitingBlock = (u32, u32, Arc<HeapShape>, u32, Option<u32>);

/// The blocks a call's saved values point to, read from its memory by
/// address (one per allocation): those it placed keep their number, the
/// others are new.
pub(crate) struct ArcSave {
    found: HashMap<u32, u32>,
    blocks: Vec<(u32, ArcBlock)>,
    waiting: Vec<WaitingBlock>,
    next: u32,
    /// The room the blocks read so far take.
    room: usize,
}

impl ArcStore {
    /// What the names the blocks' room is counted under in the mod's
    /// `KeptBytes` start with (one per [`ArcShared`]).
    pub const ROOM_NAME: &'static str = "{arcs}";

    /// Starts saving a call's values (after it ran with `placed`).
    pub fn save(&self) -> ArcSave {
        ArcSave {
            found: HashMap::new(),
            blocks: Vec::new(),
            waiting: Vec::new(),
            next: self.next,
            room: 0,
        }
    }

    /// Reads the blocks the call placed that no saved value reached but
    /// that kept values it didn't place still point to (a value of the
    /// call dropped its clone: the count changed), from where they were
    /// placed. One no one else holds isn't read: its value may have
    /// been dropped and its memory freed in the call.
    pub fn save_left(
        &self,
        placed: &ArcPlaced,
        save: &mut ArcSave,
        mem: &mut dyn Memory,
        room: usize,
        too_much: &dyn Fn() -> String,
    ) -> Result<(), String> {
        save.drain(placed, &self.released, mem, room, too_much)?;
        let mut ids: Vec<_> = placed.at.iter().map(|(&id, &addr)| (id, addr)).collect();
        ids.sort_unstable();
        for (id, addr) in ids {
            let Some(b) = self.blocks.get(&id) else {
                continue;
            };
            let others = b
                .holders
                .minus(placed.refs.get(&id).copied().unwrap_or_default());
            if others == Holders::default() || save.found.contains_key(&addr) {
                continue;
            }
            save.found.insert(addr, id);
            save.waiting
                .push((id, addr, b.shape.clone(), b.size, b.inner));
            save.drain(placed, &self.released, mem, room, too_much)?;
        }
        Ok(())
    }

    /// The room its blocks would take with those `save` read replacing
    /// theirs (at most what [`Self::commit`] leaves: blocks no one holds
    /// any more aren't taken off).
    pub fn room_after(&self, save: &ArcSave) -> usize {
        save.blocks.iter().fold(self.room, |room, (id, b)| {
            room.saturating_sub(self.blocks.get(id).map_or(0, |b| b.image.room()))
                .saturating_add(b.image.room())
        })
    }

    /// Keeps what a call that checked left: the values it placed (their
    /// `Arc`s and `Weak`s no longer count) are replaced by those it saved
    /// and keeps (`new`: their `Arc`s and `Weak`s), and the blocks `save`
    /// read replace theirs. A block no `Arc` points to any more loses its
    /// value (the mod dropped it, or it goes without its `Drop`), and one
    /// no `Weak` points to either goes. `dropped` are values the call left
    /// that the host lets go without their `Drop` (their system went while
    /// the call waited): each of their pointers counts one fewer.
    pub fn commit(
        &mut self,
        placed: &ArcPlaced,
        save: ArcSave,
        new: &[&[(u32, u32)]],
        dropped: &[&[(u32, u32)]],
    ) {
        // Holders after: those of kept values the call didn't place, then
        // the saved values' and saved blocks'.
        let mut holders: HashMap<u32, Holders> = HashMap::new();
        for (&id, refs) in &placed.refs {
            if let Some(b) = self.blocks.get(&id) {
                holders.insert(id, b.holders.minus(*refs));
            }
        }
        let count = |arcs: &[(u32, u32)], holders: &mut HashMap<u32, Holders>| {
            for &(entry, id) in arcs {
                holders.entry(id).or_default().add(arc_at(entry).1, 1);
            }
        };
        for arcs in new {
            count(arcs, &mut holders);
        }
        for (_, b) in &save.blocks {
            count(&b.image.arcs, &mut holders);
        }
        // Blocks read with no holder go too, with what they hold.
        let read: std::collections::HashSet<u32> = save.blocks.iter().map(|(id, _)| *id).collect();
        for id in &read {
            holders.entry(*id).or_default();
        }
        self.room = self.room_after(&save);
        self.next = self.next.max(save.next);
        for (id, b) in save.blocks {
            self.blocks.insert(id, b);
        }
        for (&id, &h) in &holders {
            if let Some(b) = self.blocks.get_mut(&id) {
                b.holders = h;
            }
        }
        // Blocks placed but neither read again nor held go; those only
        // `Weak`s hold lose their value. (What they point to was placed
        // with them, its holders counted above without them: the call
        // dropped their values.)
        let mut gone = Vec::new();
        let mut ids: Vec<_> = holders.into_iter().collect();
        ids.sort_unstable_by_key(|(id, _)| *id);
        for (id, h) in ids {
            if h.strong > 0 {
                continue;
            }
            let held = if h.weak == 0 {
                self.blocks.remove(&id).map(|b| {
                    self.room = self.room.saturating_sub(b.image.room());
                    b.image.arcs
                })
            } else {
                self.empty(id)
            };
            if let Some(arcs) = held.filter(|_| read.contains(&id)) {
                self.unhold(&arcs, &mut gone);
            }
        }
        for arcs in dropped {
            for &(entry, id) in *arcs {
                if let Some(b) = self.blocks.get_mut(&id) {
                    let weak = arc_at(entry).1;
                    counts_less(&mut b.image, Holders::one(weak));
                }
            }
        }
        self.release(gone);
    }

    /// Lets go of `image`'s `Arc`s and `Weak`s without running anything
    /// in the mod (a kept value let go without its `Drop`, or with none):
    /// each block's counts go down as their drops would take them, a
    /// block no kept `Arc` points to any more loses its value (without
    /// its `Drop`), and one no kept `Weak` points to either goes, with
    /// what they held.
    pub fn let_go(&mut self, image: &Image) {
        let mut gone = Vec::new();
        self.unhold(&image.arcs, &mut gone);
        self.release(gone);
    }

    /// Of the blocks `gone`, removes those nothing points to and empties
    /// those only `Weak`s point to; as their values go without their
    /// `Drop`, lets go of what they hold.
    fn release(&mut self, mut gone: Vec<u32>) {
        while let Some(id) = gone.pop() {
            let Some(b) = self.blocks.get(&id) else {
                continue;
            };
            if b.holders.strong > 0 {
                continue;
            }
            let held = if b.holders.weak == 0 {
                self.blocks.remove(&id).map(|b| {
                    self.room = self.room.saturating_sub(b.image.room());
                    b.image.arcs
                })
            } else {
                self.empty(id)
            };
            if let Some(arcs) = held {
                self.unhold(&arcs, &mut gone);
            }
        }
    }

    /// Takes the value out of a block no `Arc` points to any more, as the
    /// last `Arc`'s drop does (strong count 0, the `Arc`s' weak reference
    /// gone), its bytes zeroed: the `Arc`s and `Weak`s it held, or `None`
    /// if it had no value left.
    fn empty(&mut self, id: u32) -> Option<Vec<(u32, u32)>> {
        let b = self.blocks.get_mut(&id).filter(|b| b.alive)?;
        let old = std::mem::take(&mut b.image);
        let before = old.room();
        let mut bytes = old.bytes;
        bytes.resize(b.size as usize, 0);
        let weak = word(&bytes, 4).unwrap_or(0).saturating_sub(1);
        bytes.fill(0);
        let _ = set_word(&mut bytes, 4, weak);
        b.image = Image::plain(bytes);
        b.alive = false;
        self.room = self
            .room
            .saturating_sub(before)
            .saturating_add(b.image.room());
        Some(old.arcs)
    }

    fn unhold(&mut self, arcs: &[(u32, u32)], gone: &mut Vec<u32>) {
        for &(entry, id) in arcs {
            let less = Holders::one(arc_at(entry).1);
            if let Some(b) = self.blocks.get_mut(&id) {
                counts_less(&mut b.image, less);
                b.holders = b.holders.minus(less);
                if b.holders.strong == 0 {
                    gone.push(id);
                }
                if self.busy != Busy::Free {
                    let r = self.released.entry(id).or_default();
                    r.strong = r.strong.saturating_add(less.strong);
                    r.weak = r.weak.saturating_add(less.weak);
                }
            }
        }
    }
}

/// Takes `n`'s counts off those of an `ArcInner`'s image (the strong
/// count at 0, the weak at 4).
fn counts_less(image: &mut Image, n: Holders) {
    for (at, n) in [(0, n.strong), (4, n.weak)] {
        if n > 0
            && let Ok(count) = word(&image.bytes, at)
        {
            let _ = set_word(&mut image.bytes, at, count.saturating_sub(n));
        }
    }
}

/// A mod's [`ArcStore`], shared by its calls (which may run at the same
/// time, on different instances) and the values it keeps. A call whose
/// values may hold an `Arc` holds the store from placing them to saving
/// them back ([`ArcShared::enter`]): with copies placed in two instances
/// at once, one's writes would be lost.
pub(crate) struct ArcShared {
    store: Mutex<ArcStore>,
    free: std::sync::Condvar,
    bytes: crate::components::KeptBytes,
    /// What the blocks' room is counted under in `bytes`.
    name: String,
}

impl ArcShared {
    pub fn new(bytes: crate::components::KeptBytes) -> Arc<ArcShared> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Arc::new(ArcShared {
            store: Mutex::default(),
            free: std::sync::Condvar::new(),
            bytes,
            name: format!("{}{n}", ArcStore::ROOM_NAME),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ArcStore> {
        lock(&self.store)
    }

    /// Holds the store for a call, waiting while another call that runs
    /// holds it (bounded by that call's limits). `Err` ([`bridge::BUSY`])
    /// if a call that waits on the machine holds it.
    ///
    /// Taken with an instance in hand, and never held while waiting for
    /// anything else (an instance, another mod's store), so it can't
    /// deadlock.
    pub fn enter(self: &Arc<Self>) -> Result<ArcCall, String> {
        let mut store = self.lock();
        loop {
            match store.busy {
                Busy::Free => break,
                Busy::Waiting => return Err(bridge::BUSY.to_owned()),
                Busy::Held => store = self.free.wait(store).unwrap_or_else(|e| e.into_inner()),
            }
        }
        Ok(self.held(&mut store))
    }

    /// [`Self::enter`] without waiting: `None` if a call holds it.
    pub fn try_enter(self: &Arc<Self>) -> Option<ArcCall> {
        let mut store = self.lock();
        (store.busy == Busy::Free).then(|| self.held(&mut store))
    }

    fn held(self: &Arc<Self>, store: &mut ArcStore) -> ArcCall {
        store.busy = Busy::Held;
        store.lent.clear();
        store.released.clear();
        ArcCall {
            shared: self.clone(),
            placed: ArcPlaced::default(),
            save: None,
            done: false,
        }
    }

    /// [`ArcStore::let_go`]: a kept value goes without its `Drop`.
    pub fn let_go(&self, image: &Image) {
        if image.arcs.is_empty() {
            return;
        }
        let mut store = self.lock();
        store.let_go(image);
        self.recount(&store);
    }

    /// [`Self::let_go`] for a value a call waiting on the machine has
    /// (`in_call`): that call's end decides ([`ArcStore::lent`]).
    pub fn let_go_lent(&self, image: Image) {
        if image.arcs.is_empty() {
            return;
        }
        let mut store = self.lock();
        if store.busy == Busy::Free {
            store.let_go(&image);
            self.recount(&store);
        } else {
            store.lent.push(image);
        }
    }

    /// Lets go of every block (the mod went, its values with `Drop`
    /// dropped): no longer counted with the mod's kept values.
    pub fn clear(&self) {
        let mut store = self.lock();
        store.blocks.clear();
        store.room = 0;
        self.recount(&store);
    }

    fn recount(&self, store: &ArcStore) {
        let _ = self
            .bytes
            .set(&[(self.name.clone(), store.room)], usize::MAX);
    }
}

impl Drop for ArcShared {
    fn drop(&mut self) {
        self.bytes.forget([self.name.clone()]);
    }
}

/// A call's hold on its mod's [`ArcStore`]: the blocks it placed, and
/// those it saves. Dropped without [`ArcCall::commit`] (the call failed,
/// or went), the store keeps what it had.
pub(crate) struct ArcCall {
    shared: Arc<ArcShared>,
    placed: ArcPlaced,
    save: Option<ArcSave>,
    done: bool,
}

impl ArcCall {
    /// [`Image::place_with`] the store's blocks.
    pub fn place(&mut self, image: &Image, buf: &mut Vec<u8>, base: usize) -> Result<(), String> {
        let store = self.shared.lock();
        image.place_with(buf, base, &store, &mut self.placed)
    }

    /// The call waits on the machine across frames: the mod's other
    /// calls don't wait for it ([`ArcShared::enter`] is `Err` meanwhile).
    pub fn waits(&self) {
        self.shared.lock().busy = Busy::Waiting;
        self.shared.free.notify_all();
    }

    /// What [`save_sharing`] takes, saving the call's values.
    pub fn saving(&mut self) -> (&mut ArcSave, &ArcPlaced) {
        if self.save.is_none() {
            self.save = Some(self.shared.lock().save());
        }
        (self.save.as_mut().expect("just made"), &self.placed)
    }

    /// Reads the blocks the saved values point to and those the call
    /// placed that others still hold ([`ArcStore::save_left`]), within
    /// `room` for all of them: the room the store's blocks take after.
    pub fn read_blocks(
        &mut self,
        mem: &mut dyn Memory,
        room: usize,
        too_much: &dyn Fn() -> String,
    ) -> Result<usize, String> {
        let store = self.shared.lock();
        let save = self.save.get_or_insert_with(|| store.save());
        store.save_left(&self.placed, save, mem, room, too_much)?;
        Ok(store.room_after(save))
    }

    /// The store's name for the room it counts in the mod's `KeptBytes`.
    pub fn room_name(&self) -> String {
        self.shared.name.clone()
    }

    /// [`ArcStore::commit`] what the call left (after
    /// [`Self::read_blocks`]): `new` the `Arc`s of the values it saved
    /// that are kept, `dropped` those of values it saved that go without
    /// their `Drop`. It goes on holding the store, having placed nothing.
    pub fn commit(&mut self, new: &[&[(u32, u32)]], dropped: &[&[(u32, u32)]]) {
        let mut store = self.shared.lock();
        let save = self.save.take().unwrap_or_else(|| store.save());
        store.commit(&self.placed, save, new, dropped);
        self.placed = ArcPlaced::default();
    }

    /// Lets the store go after the call's last [`Self::commit`]: what it
    /// placed was kept as it left it, not as lent ([`ArcStore::lent`]).
    pub fn done(mut self) {
        self.done = true;
    }
}

impl Drop for ArcCall {
    fn drop(&mut self) {
        let mut store = self.shared.lock();
        let lent = std::mem::take(&mut store.lent);
        store.busy = Busy::Free;
        store.released.clear();
        if !self.done {
            for image in &lent {
                store.let_go(image);
            }
        }
        self.shared.recount(&store);
        drop(store);
        self.shared.free.notify_all();
    }
}

impl ArcSave {
    /// The block of the `Arc` pointing at `addr` (a new one read from
    /// `mem` once, its value of `shape`'s node `inner`, waiting until
    /// [`Self::drain`]).
    fn block(
        &mut self,
        placed: &ArcPlaced,
        addr: u32,
        shape: &Arc<HeapShape>,
        size: u32,
        inner: Option<u32>,
    ) -> Result<u32, String> {
        if let Some(&id) = self.found.get(&addr) {
            return Ok(id);
        }
        let id = match placed.by_addr.get(&addr) {
            Some(&id) => id,
            None => {
                let id = self.next;
                self.next = self
                    .next
                    .checked_add(1)
                    .ok_or("the mod made too many `Arc`s")?;
                id
            }
        };
        self.found.insert(addr, id);
        self.waiting.push((id, addr, shape.clone(), size, inner));
        Ok(id)
    }

    /// Reads the blocks waiting, and those they point to, each within
    /// what's left of `room` for all of them. The counts of those the
    /// call placed lose what was `released` meanwhile; a block whose
    /// strong count is then 0 is read as its counts only (its value was
    /// dropped, or goes without its `Drop`).
    fn drain(
        &mut self,
        placed: &ArcPlaced,
        released: &HashMap<u32, Holders>,
        mem: &mut dyn Memory,
        room: usize,
        too_much: &dyn Fn() -> String,
    ) -> Result<(), String> {
        while let Some((id, addr, shape, size, inner)) = self.waiting.pop() {
            let left = room.saturating_sub(self.room);
            if size as usize > left {
                return Err(too_much());
            }
            let mut root = mem.read(addr, size as usize)?;
            let (strong, mut weak) = (word(&root, 0)?, word(&root, 4)?);
            let gone = match placed.at.contains_key(&id) {
                true => released.get(&id).copied().unwrap_or_default(),
                false => Holders::default(),
            };
            let alive = strong > gone.strong;
            if strong > 0 && !alive {
                // (The `Arc`s' weak reference went with the last.)
                weak = weak.saturating_sub(1);
            }
            weak = weak.saturating_sub(gone.weak);
            // A value dropped (its memory maybe freed) isn't read: the
            // block keeps its counts, and zeros.
            if !alive {
                root.fill(0);
            }
            let mut image = match inner {
                Some(node) if alive => walk(
                    &shape,
                    Some(shape.clone()),
                    node,
                    root,
                    mem,
                    left,
                    too_much,
                    Some((self, placed)),
                )?,
                _ => Image::plain(root),
            };
            set_word(&mut image.bytes, 0, strong.saturating_sub(gone.strong))?;
            set_word(&mut image.bytes, 4, weak)?;
            self.room = self.room.saturating_add(image.room());
            if self.room > room {
                return Err(too_much());
            }
            self.blocks.push((
                id,
                ArcBlock {
                    image,
                    shape,
                    size,
                    inner,
                    holders: Holders::default(),
                    alive,
                },
            ));
        }
        Ok(())
    }
}

fn too_much() -> String {
    format!(
        "observes entities with more than {MAX_CAPTURE_BYTES} bytes of what closures observing entities capture, at once"
    )
}

fn word(bytes: &[u8], at: usize) -> Result<u32, String> {
    bytes
        .get(at..at + 4)
        .map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")))
        .ok_or_else(|| "the captures' shape is past their value".to_owned())
}

fn set_word(bytes: &mut [u8], at: usize, v: u32) -> Result<(), String> {
    bytes
        .get_mut(at..at + 4)
        .ok_or("the captures' shape is past their value")?
        .copy_from_slice(&v.to_le_bytes());
    Ok(())
}

/// Copies `block` to the end of `bytes`, aligned to `align` (a power of
/// two up to 8): its offset.
fn append(bytes: &mut Vec<u8>, block: &[u8], align: u32) -> Result<usize, String> {
    if !align.is_power_of_two() || align > 8 {
        return Err(format!("the captures hold memory aligned to {align}"));
    }
    let at = bytes.len().div_ceil(align as usize) * align as usize;
    bytes.resize(at, 0);
    bytes.extend_from_slice(block);
    Ok(at)
}

/// What each element of a `Vec` of empty values (`Vec<()>`) counts
/// against a value's room, though it takes no bytes: the host's value for
/// one (a reflected `()`, as the inspector and saving read it) takes about
/// this much ([`crate::bridge::ELEMENT_COST`]). Without it such a `Vec`'s
/// length would be bounded by nothing; with it, a value's room bounds
/// the elements it holds however `Vec`s nest, and the host's reads of
/// them with it. The mod's own writes ([`save_within`]) and the host's
/// (reflection, loading a save) count it alike.
pub(crate) const EMPTY_ELEMENT_COST: usize = crate::bridge::ELEMENT_COST;

/// The values [`save_within`]'s walk has yet to follow: a node and where
/// its value is in the image, 8 bytes each. A walk of a shape that passes
/// [`HeapShape::check`] has at most one waiting per 4 bytes of the image
/// (each holds a pointer or a field around one, and those waiting don't
/// overlap), so at most `room / 4`: past that the shape is a tampered
/// one, refused. The queue grows only up to that bound, so the host's
/// working memory for it stays within twice the room, however the shape
/// and the mod's memory are made.
struct Work {
    items: Vec<(u32, u32)>,
    bound: usize,
}

#[cfg(test)]
thread_local! {
    /// The most values a walk on this thread has had waiting since the
    /// test set it to 0.
    static MOST_WAITING: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Work {
    fn new(room: usize, start: u32) -> Work {
        Work {
            items: vec![(start, 0)],
            bound: (room / 4).max(1),
        }
    }

    fn pop(&mut self) -> Option<(u32, usize)> {
        self.items.pop().map(|(n, at)| (n, at as usize))
    }

    fn push(&mut self, node: u32, at: usize) -> Result<(), String> {
        let at = u32::try_from(at).map_err(|_| "the captures' shape is past their value")?;
        let len = self.items.len();
        if len >= self.bound {
            return Err("the captures' shape doesn't end".to_owned());
        }
        if len == self.items.capacity() {
            self.items.reserve_exact(len.max(4).min(self.bound - len));
        }
        self.items.push((node, at));
        #[cfg(test)]
        MOST_WAITING.with(|m| m.set(m.get().max(self.items.len())));
        Ok(())
    }
}

/// The closure value `root` (its bytes, read from the mod's memory), with
/// what its captures own as `shape` says, as an [`Image`] taking at most
/// `room` bytes (`too_much` says why one that would take more fails).
/// A `Vec`'s capacity becomes its length (an empty one is `Vec::new()`'s),
/// so only what it holds is copied.
///
/// The shape comes from the module (its metadata, for one compiled ahead
/// of time), so it's checked as it's followed: every read is within the
/// value or the mod's memory, and the walk stops past a bound.
pub(crate) fn save_within(
    shape: &HeapShape,
    root: Vec<u8>,
    mem: &mut dyn Memory,
    room: usize,
    too_much: &dyn Fn() -> String,
) -> Result<Image, String> {
    walk(shape, None, 0, root, mem, room, too_much, None)
}

/// [`save_within`], with the `Arc`s it holds read into `arcs`' blocks
/// (by address: one per allocation), after the call that placed
/// `placed`. The blocks wait for [`ArcSave::drain`].
pub(crate) fn save_sharing(
    shape: &HeapShape,
    root: Vec<u8>,
    mem: &mut dyn Memory,
    room: usize,
    too_much: &dyn Fn() -> String,
    arcs: (&mut ArcSave, &ArcPlaced),
) -> Result<Image, String> {
    walk(shape, None, 0, root, mem, room, too_much, Some(arcs))
}

/// The steps a call's walks may take together, having copied `bytes`
/// bytes so far, with `ceiling` bytes the most it may copy (a step is a
/// value at an offset): a few per byte, and some for structs nesting
/// around the first pointer, never more than a few per byte of the
/// ceiling. A walk of the compiler's shapes takes fewer, a value
/// pointing to memory taking 4 bytes at least; a tampered shape naming
/// many nodes over a few bytes stops there, so the host's work stays in
/// proportion to what it copies, which fuel doesn't pay for.
fn walk_steps(bytes: usize, ceiling: usize) -> usize {
    const PER_BYTE: usize = 4;
    const NESTING: usize = 64 << 10;
    bytes
        .saturating_mul(PER_BYTE)
        .saturating_add(NESTING)
        .min(ceiling.saturating_mul(4))
}

/// What a call's walks took so far: the steps, the bytes they copied,
/// and the most they may copy together ([`CallWalks`]).
#[derive(Clone, Copy)]
struct CallSteps {
    steps: usize,
    bytes: usize,
    ceiling: usize,
}

thread_local! {
    static CALL_STEPS: std::cell::Cell<Option<CallSteps>> = const { std::cell::Cell::new(None) };
}

/// One budget for all the walks of a call (the values, `Local`s, kept
/// resources, captures and `Arc` blocks it leaves): while one lives, each
/// walk has the steps and the room the walks before it left, not a
/// budget of its own, so the host's work for a call stays within a few
/// steps per byte of `ceiling` however many values a tampered module
/// gives. One begun while another lives is the same budget.
///
/// Begun by every call whose walks a module's shapes drive: a system's
/// `finish` and `start_locals` (`systems.rs`), `plugin`'s
/// `keep_system_captures` and `keep_inserted` (`bridge.rs`), and each
/// observer drop's [`run_drop`].
pub(crate) struct CallWalks(bool);

impl CallWalks {
    pub(crate) fn begin(ceiling: usize) -> Self {
        CALL_STEPS.with(|c| match c.get() {
            Some(_) => CallWalks(false),
            None => {
                c.set(Some(CallSteps {
                    steps: 0,
                    bytes: 0,
                    ceiling,
                }));
                CallWalks(true)
            }
        })
    }

    /// The steps the call's walks took so far.
    #[cfg(test)]
    fn steps() -> usize {
        CALL_STEPS.with(|c| c.get().map_or(0, |c| c.steps))
    }
}

impl Drop for CallWalks {
    fn drop(&mut self) {
        if self.0 {
            CALL_STEPS.with(|c| c.set(None));
        }
    }
}

/// [`walk_within`], with the steps and room the call's walks left
/// ([`CallWalks`]), or a budget of its own outside one.
#[allow(clippy::too_many_arguments)]
fn walk(
    shape: &HeapShape,
    shared: Option<Arc<HeapShape>>,
    start: u32,
    root: Vec<u8>,
    mem: &mut dyn Memory,
    room: usize,
    too_much: &dyn Fn() -> String,
    arcs: Option<(&mut ArcSave, &ArcPlaced)>,
) -> Result<Image, String> {
    let call = CALL_STEPS.with(|c| c.get());
    let mut budget = call.unwrap_or(CallSteps {
        steps: 0,
        bytes: 0,
        ceiling: room,
    });
    let room = room.min(budget.ceiling.saturating_sub(budget.bytes));
    let image = walk_within(
        shape,
        shared,
        start,
        root,
        mem,
        room,
        too_much,
        arcs,
        &mut budget,
    );
    if call.is_some() {
        if let Ok(image) = &image {
            budget.bytes = budget.bytes.saturating_add(image.room());
        }
        CALL_STEPS.with(|c| c.set(Some(budget)));
    }
    image
}

/// The walk of [`save_within`] from `shape`'s node `start`, taking its
/// steps from `budget`.
#[allow(clippy::too_many_arguments)]
fn walk_within(
    shape: &HeapShape,
    mut shared: Option<Arc<HeapShape>>,
    start: u32,
    root: Vec<u8>,
    mem: &mut dyn Memory,
    room: usize,
    too_much: &dyn Fn() -> String,
    mut arcs: Option<(&mut ArcSave, &ArcPlaced)>,
    budget: &mut CallSteps,
) -> Result<Image, String> {
    if root.len() > room {
        return Err(too_much());
    }
    let mut image = Image::plain(root);
    if shape.is_plain() {
        return Ok(image);
    }
    // Each step is a value at an offset; a struct inside another starts
    // where its first field does, so a few steps per byte at most. The
    // steps are bounded by the bytes the call's walks copied so far, not
    // by the room: a tampered shape over a few bytes stops after a few
    // steps, and so do many of them in one call.
    // What the `Vec`s of empty values hold, counted as
    // [`EMPTY_ELEMENT_COST`] bytes each.
    let mut empty = 0usize;
    let mut work = Work::new(room, start);
    while let Some((node, at)) = work.pop() {
        budget.steps = budget.steps.saturating_add(1);
        let copied = budget.bytes.saturating_add(image.room());
        if budget.steps > walk_steps(copied, budget.ceiling) {
            return Err("the captures' shape doesn't end".to_owned());
        }
        let node = shape
            .nodes
            .get(node as usize)
            .ok_or("the captures' shape names a part it doesn't have")?;
        match node {
            HeapNode::Fields(fields) => {
                for &(offset, n) in fields.iter().rev() {
                    work.push(n, at + offset as usize)?;
                }
            }
            HeapNode::Array { stride, len, elem } => {
                let (stride, len) = (*stride as usize, *len as usize);
                let end = stride
                    .checked_mul(len)
                    .and_then(|n| n.checked_add(at))
                    .filter(|&end| end <= image.bytes.len() && stride > 0)
                    .ok_or("the captures' shape is past their value")?;
                let _ = end;
                for i in (0..len).rev() {
                    work.push(*elem, at + i * stride)?;
                }
            }
            HeapNode::Enum(variants) => {
                let tag = word(&image.bytes, at)?;
                let fields = variants
                    .get(tag as usize)
                    .ok_or("the captures hold an enum of a variant it doesn't have")?;
                for &(offset, n) in fields.iter().rev() {
                    work.push(n, at + offset as usize)?;
                }
            }
            HeapNode::Vec { size, align, elem } => {
                let (ptr, len) = (word(&image.bytes, at)?, word(&image.bytes, at + 4)?);
                word(&image.bytes, at + 8)?;
                if *size == 0 {
                    empty = empty.saturating_add((len as usize).saturating_mul(EMPTY_ELEMENT_COST));
                    if image.room().saturating_add(empty) > room {
                        return Err(too_much());
                    }
                    continue;
                }
                if len == 0 {
                    set_word(&mut image.bytes, at, 0)?;
                    set_word(&mut image.bytes, at + 8, 0)?;
                    continue;
                }
                let n = (len as usize)
                    .checked_mul(*size as usize)
                    .filter(|&n| n <= room)
                    .ok_or_else(too_much)?;
                mem.charge(len as usize)?;
                let block = mem.read(ptr, n)?;
                let to = append(&mut image.bytes, &block, *align)?;
                set_word(&mut image.bytes, at, to as u32)?;
                set_word(&mut image.bytes, at + 8, len)?;
                image.relocs.push(at as u32);
                // Too big is said before the values waiting pass their
                // bound, which only a tampered shape reaches in the room.
                if image.room().saturating_add(empty) > room {
                    return Err(too_much());
                }
                if let Some(elem) = elem {
                    for i in (0..len as usize).rev() {
                        work.push(*elem, to + i * *size as usize)?;
                    }
                }
            }
            HeapNode::Table { key, value } => {
                let field = |offset: u32| at + offset as usize;
                let (states, keys, values, cap_at) = (
                    field(HeapNode::TABLE_STATES),
                    field(HeapNode::TABLE_KEYS),
                    field(HeapNode::TABLE_VALUES),
                    field(HeapNode::TABLE_CAP),
                );
                let (ptr, len) = (word(&image.bytes, states)?, word(&image.bytes, states + 4)?);
                word(&image.bytes, states + 8)?;
                let cap = word(&image.bytes, cap_at)?;
                if len != cap {
                    return Err(format!(
                        "the captures hold a map of {cap} slots with {len} states"
                    ));
                }
                if cap == 0 {
                    for at in [states, states + 8, keys, values] {
                        set_word(&mut image.bytes, at, 0)?;
                    }
                    continue;
                }
                let n = |s: u32| {
                    (cap as usize)
                        .checked_mul(s as usize)
                        .filter(|&n| n <= room)
                        .ok_or_else(too_much)
                };
                let (kn, vn) = (n(key.size)?, n(value.size)?);
                // The states take a byte each: checked before they're read,
                // since keys and values of no bytes bound nothing.
                if (cap as usize) > room.saturating_sub(image.room().saturating_add(empty)) {
                    return Err(too_much());
                }
                mem.charge(cap as usize)?;
                let flags = mem.read(ptr, cap as usize)?;
                let to = append(&mut image.bytes, &flags, 1)?;
                set_word(&mut image.bytes, states, to as u32)?;
                set_word(&mut image.bytes, states + 8, cap)?;
                image.relocs.push(states as u32);
                let mut slots = [(keys, key, kn, 0usize), (values, value, vn, 0usize)];
                for (at, s, n, to) in &mut slots {
                    let block = mem.read(word(&image.bytes, *at)?, *n)?;
                    *to = append(&mut image.bytes, &block, s.align)?;
                    set_word(&mut image.bytes, *at, *to as u32)?;
                    image.relocs.push(*at as u32);
                }
                // Too big is said before the values waiting pass their
                // bound, which only a tampered shape reaches in the room.
                if image.room().saturating_add(empty) > room {
                    return Err(too_much());
                }
                for i in (0..cap as usize).rev() {
                    if flags[i] != 1 {
                        continue;
                    }
                    for (_, s, _, to) in slots.iter().rev() {
                        if let Some(elem) = s.elem {
                            work.push(elem, to + i * s.size as usize)?;
                        }
                    }
                }
            }
            HeapNode::Arc {
                size, inner, weak, ..
            } => {
                let (save, placed) = arcs
                    .as_mut()
                    .ok_or("the captures hold an `Arc` where the host keeps none")?;
                let ptr = word(&image.bytes, at)?;
                // `Weak::new()` points to nothing.
                if *weak && ptr == 0 {
                    continue;
                }
                let entry = u32::try_from(at)
                    .ok()
                    .filter(|at| at & WEAK == 0)
                    .ok_or_else(too_much)?;
                let shape = shared.get_or_insert_with(|| Arc::new(shape.clone()));
                let id = save.block(placed, ptr, shape, *size, *inner)?;
                set_word(&mut image.bytes, at, 0)?;
                image
                    .arcs
                    .push((if *weak { entry | WEAK } else { entry }, id));
            }
            HeapNode::Box { size, align, inner } => {
                let ptr = word(&image.bytes, at)?;
                if *size == 0 {
                    continue;
                }
                let block = mem.read(ptr, *size as usize)?;
                let to = append(&mut image.bytes, &block, *align)?;
                set_word(&mut image.bytes, at, to as u32)?;
                image.relocs.push(at as u32);
                if let Some(inner) = inner {
                    work.push(*inner, to)?;
                }
            }
        }
        if image.room().saturating_add(empty) > room {
            return Err(too_much());
        }
    }
    Ok(image)
}

/// [`save_within`], or [`save_sharing`] with the `Arc`s `arcs` holds if
/// `shape` may hold one.
pub(crate) fn save_kept(
    shape: &HeapShape,
    root: Vec<u8>,
    mem: &mut dyn Memory,
    room: usize,
    too_much: &dyn Fn() -> String,
    arcs: Option<&mut ArcCall>,
) -> Result<Image, String> {
    match arcs {
        Some(arcs) if shape.holds_arc() => {
            save_sharing(shape, root, mem, room, too_much, arcs.saving())
        }
        _ => save_within(shape, root, mem, room, too_much),
    }
}

/// [`save_kept`] for a closure observer's captures, within
/// [`MAX_CAPTURE_BYTES`].
pub(crate) fn save_captures(
    shape: &HeapShape,
    root: Vec<u8>,
    mem: &mut dyn Memory,
    arcs: Option<&mut ArcCall>,
) -> Result<Image, String> {
    save_kept(shape, root, mem, MAX_CAPTURE_BYTES, &too_much, arcs)
}

/// Whether one of `calls`' `observe`s keeps captures that may hold an
/// `Arc` (its call then holds the mod's [`ArcStore`] to save them).
pub(crate) fn observes_arcs(m: &LoadedMod, calls: &[HostCall]) -> bool {
    calls.iter().any(|call| {
        let HostCall::Observe { observer, .. } = call else {
            return false;
        };
        bridge::entity_observer(m, *observer).is_ok_and(|(info, _)| {
            matches!(
                info.params.first(),
                Some(oxeon_compiler::SystemParam::Captures { heap, .. }) if heap.holds_arc()
            )
        })
    })
}

/// Empties the captures of `calls`' `observe`s that hold an `Arc`, their
/// call failing: their `Arc`s were never kept, so they go without their
/// `Drop` ([`drop_unapplied`] then leaves them alone).
pub(crate) fn forget_arcs(calls: &mut [HostCall]) {
    for call in calls {
        if let HostCall::Observe {
            captures,
            relocs,
            arcs,
            ..
        } = call
            && !arcs.is_empty()
        {
            captures.clear();
            relocs.clear();
            arcs.clear();
        }
    }
}

/// Copies whole what the closures a call observes entities with capture
/// (each `observe`'s closure value, read from the mod's memory as the call
/// ended, holds pointers into it): each `observe`'s `captures` becomes its
/// [`Image`]'s bytes, and `relocs` its pointers. Those naming an observer
/// that isn't one are left for `check_commands` to refuse.
///
/// On `Err`, those it didn't copy whole are emptied (their pointers are
/// into the call's memory, gone after it): [`drop_unapplied`] drops only
/// those it did.
pub(crate) fn save_observed(
    m: &LoadedMod,
    calls: &mut [HostCall],
    mem: &mut dyn Memory,
    mut arcs: Option<&mut ArcCall>,
) -> Result<(), String> {
    let mut result = Ok(());
    for call in calls {
        let HostCall::Observe {
            observer,
            captures,
            relocs,
            arcs: held,
            ..
        } = call
        else {
            continue;
        };
        let Ok((info, size)) = bridge::entity_observer(m, *observer) else {
            continue;
        };
        let Some(oxeon_compiler::SystemParam::Captures { heap, .. }) = info.params.first() else {
            continue;
        };
        if heap.is_plain() {
            continue;
        }
        if result.is_err() {
            captures.clear();
            continue;
        }
        if captures.len() != size {
            result = Err(format!(
                "`{}` captures {size} bytes, but the command gives {}",
                info.name,
                captures.len()
            ));
            captures.clear();
            continue;
        }
        match save_captures(heap, std::mem::take(captures), mem, arcs.as_deref_mut()) {
            Ok(image) => {
                *captures = image.bytes;
                *relocs = image.relocs;
                *held = image.arcs;
            }
            Err(e) => result = Err(e),
        }
    }
    result
}

/// Queues the drop of an `observe`'s closure value that no observer
/// keeps (the command didn't apply: its entity was gone, the mod
/// unloaded, the call failed a check), as Bevy drops the closure of a
/// command that fails. Only one copied whole (`save_observed`) is: one
/// it emptied, or one with the wrong size, is left alone.
pub(crate) fn drop_unkept(m: &LoadedMod, observer: u32, image: Image) {
    let export = bridge::entity_observer(m, observer)
        .ok()
        .and_then(|(info, size)| match info.params.first() {
            Some(oxeon_compiler::SystemParam::Captures {
                drop: Some(export), ..
            }) if image.bytes.len() >= size => Some(export.clone()),
            _ => None,
        });
    match export {
        Some(export) => queue_drop(&m.observer_counts, &m.capture_drops, &m.arcs, export, image),
        // (Its `Arc`s, kept since its call checked, go with it.)
        None => m.arcs.let_go(&image),
    }
}

/// [`drop_unkept`] for each `observe` in `calls` (taking its captures):
/// a call's commands that won't apply, after [`save_observed`].
pub(crate) fn drop_unapplied(m: &LoadedMod, calls: &mut [HostCall]) {
    for call in calls {
        if let HostCall::Observe {
            observer,
            captures,
            relocs,
            arcs,
            ..
        } = call
        {
            let image = Image {
                bytes: std::mem::take(captures),
                relocs: std::mem::take(relocs),
                arcs: std::mem::take(arcs),
            };
            drop_unkept(m, *observer, image);
        }
    }
}

/// Queues `image` to be dropped by `export`, its room counted in
/// `counts` until the drop has run (so a mod can't pile up closure
/// values to drop faster than its fuel drops them: its `observe`s are
/// refused while they fill its room).
fn queue_drop(
    counts: &SharedObserverCounts,
    queue: &DropQueue,
    arcs: &Arc<ArcShared>,
    export: String,
    image: Image,
) {
    let room = image.room();
    crate::events::hold_bytes(counts, room);
    lock(queue).push(PendingDrop {
        export,
        image,
        arcs: arcs.clone(),
        held: Held::Observers {
            counts: counts.clone(),
            room,
        },
    });
}

/// A value to drop in the mod: a closure observer's captures (its
/// observer went), or a system's `Local` (the system went). Its room
/// stays counted until it's dropped (run, failed, or let go with its
/// mod).
pub(crate) struct PendingDrop {
    /// The export that drops it (`{closure@id} drop`, `{local T} drop`).
    export: String,
    image: Image,
    /// Its mod's `Arc`s: those `image` holds are let go with it unless
    /// its drop ran.
    arcs: Arc<ArcShared>,
    held: Held,
}

/// Where a [`PendingDrop`]'s room is counted.
enum Held {
    /// With the mod's observers', against [`MAX_CAPTURE_BYTES`].
    Observers {
        counts: SharedObserverCounts,
        room: usize,
    },
    /// With the mod's resources, as the `Local` it was
    /// ([`crate::components::KeptBytes::local_name`]).
    Kept {
        bytes: crate::components::KeptBytes,
        name: String,
    },
}

impl Drop for PendingDrop {
    fn drop(&mut self) {
        self.arcs.let_go(&self.image);
        match &self.held {
            Held::Observers { counts, room } => crate::events::give_bytes(counts, *room),
            Held::Kept { bytes, name } => bytes.forget([name.clone()]),
        }
    }
}

/// A system's `Local`s, by parameter (a closure system's captures are
/// parameter 0), as the host keeps them between calls; `gone` once the
/// mod dropped them ([`drop_locals`]), the system having gone.
#[derive(Default)]
pub(crate) struct LocalSet {
    pub values: HashMap<usize, Image>,
    pub gone: bool,
    /// A call of the system waits on the machine (an editor plugin's):
    /// `values` are as it found them, not as it leaves them.
    pub in_call: bool,
}

/// The `Local`s of one of a mod's systems, at least one of which has an
/// `impl Drop`, for [`drop_locals`]: the host drops them in the mod as it
/// goes, before its `Arc`s do (the systems Bevy drops let go of the rest).
pub(crate) struct SystemLocals {
    /// The system's number (`KeptBytes::local_name`): the order they're
    /// dropped in, systems' in the order they were made.
    pub runner: u64,
    pub values: std::sync::Weak<Mutex<LocalSet>>,
    /// Each droppable `Local`'s parameter and export, in parameter order.
    pub drops: Arc<[(usize, String)]>,
}

/// Queues the drop of each of `set`'s values a drop in `drops` names
/// (in `drops`' order, the parameters', as Bevy drops a system's
/// parameters' state: a closure's captures first, then its `Local`s in
/// the order they're written), each counted as the `Local` it was until
/// it's run; marks `set` gone.
pub(crate) fn queue_local_drops(
    m: &LoadedMod,
    runner: u64,
    drops: &[(usize, String)],
    set: &mut LocalSet,
) {
    set.gone = true;
    // A call waiting on the machine has them: what it may have dropped
    // itself (an `Option::take()`n value) would drop twice from the
    // images it started from, so they're let go without their `Drop`
    // (the call's own changes go with it).
    if set.in_call {
        let mut names = Vec::new();
        for (param, _) in drops {
            if let Some(image) = set.values.remove(param) {
                m.arcs.let_go_lent(image);
                names.push(crate::components::KeptBytes::local_name(runner, *param));
            }
        }
        m.kept_bytes.forget(names);
        return;
    }
    for (param, export) in drops {
        if let Some(image) = set.values.remove(param) {
            lock(&m.capture_drops).push(PendingDrop {
                export: export.clone(),
                image,
                arcs: m.arcs.clone(),
                held: Held::Kept {
                    bytes: m.kept_bytes.clone(),
                    name: crate::components::KeptBytes::local_name(runner, *param),
                },
            });
        }
    }
}

/// Queues the drops of the `Local`s (and closure systems' captures) of
/// `m`'s systems with an `impl Drop`, the systems having gone (`m`
/// unloaded or reloaded): systems in the order they were made.
pub(crate) fn drop_locals(m: &LoadedMod) {
    let mut systems = std::mem::take(&mut *lock(&m.locals));
    systems.sort_by_key(|s| s.runner);
    for s in systems {
        if let Some(values) = s.values.upgrade() {
            queue_local_drops(m, s.runner, &s.drops, &mut lock(&values));
        }
    }
}

/// A mod's closure values to drop, run by [`run_drops`].
pub(crate) type DropQueue = Arc<Mutex<Vec<PendingDrop>>>;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a closure observer keeps: its captures, as the last call that
/// checked left them. The room they take is counted with the mod's other
/// observers': what they took at the `observe` goes with the observer's
/// [`ObserverSlot`](crate::events::ObserverSlot); what they grew by
/// since is held here, and given back when it goes.
pub(crate) struct Kept {
    pub image: Image,
    /// The room its slot holds.
    slot: usize,
    /// The room it holds past that.
    extra: usize,
    counts: SharedObserverCounts,
    /// What drops it, and where it's queued when the observer goes.
    drop: Option<(String, DropQueue)>,
    /// Its mod's `Arc`s, which `image` may hold.
    arcs: Arc<ArcShared>,
    /// A call of the observer waits on the machine (an editor plugin's):
    /// `image` is as it found it, not as it leaves it.
    pub in_call: bool,
}

impl Kept {
    pub fn new(
        image: Image,
        counts: SharedObserverCounts,
        drop: Option<(String, DropQueue)>,
        arcs: Arc<ArcShared>,
    ) -> Kept {
        Kept {
            slot: image.room(),
            image,
            extra: 0,
            counts,
            drop,
            arcs,
            in_call: false,
        }
    }

    /// Makes the room it holds `room`: `Err` (holding what it held) if
    /// that's past the mod's limit.
    pub fn resize(&mut self, room: usize) -> Result<(), String> {
        let want = room.saturating_sub(self.slot);
        if want > self.extra {
            crate::events::take_bytes(&self.counts, want - self.extra)?;
        } else {
            crate::events::give_bytes(&self.counts, self.extra - want);
        }
        self.extra = want;
        Ok(())
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        // Counted again as queued first, so the mod's room never shows
        // it free before its drop has run. Gone while a call has it (the
        // call dropped with it): what the call may have dropped itself
        // (an `Option::take()`n value) would drop twice from the image it
        // started from, so it's let go without its `Drop`, as a system's
        // `Local`s are (`queue_local_drops`).
        let image = std::mem::take(&mut self.image);
        match self.drop.take() {
            _ if self.in_call => self.arcs.let_go_lent(image),
            Some((export, queue)) => queue_drop(&self.counts, &queue, &self.arcs, export, image),
            None => self.arcs.let_go(&image),
        }
        crate::events::give_bytes(&self.counts, self.extra);
    }
}

/// Drops the closure values `m`'s observers left (their captures'
/// `Drop` impls run in the mod, each call under the mod's limits), what
/// they log logged and a failure reported as a call's. Those the frame's
/// fuel doesn't cover wait for the next frame (or, their mod going, are
/// let go: [`let_go_drops`]).
pub(crate) fn run_drops(world: &mut World, m: &LoadedMod) {
    if lock(&m.capture_drops).is_empty() {
        return;
    }
    let frame = world
        .get_resource::<crate::systems::ModFrame>()
        .map_or(0, |f| f.0);
    // (The queue is kept if there's no instance to run them in.)
    let mut instance = match m.take_instance() {
        Ok(instance) => instance,
        // (Its instance is a call's that waits on the machine: next frame.)
        Err(e) if e == bridge::BUSY => return,
        Err(e) => {
            report(world, m, "a closure's captures", e.into());
            return;
        }
    };
    let pending = std::mem::take(&mut *lock(&m.capture_drops));
    let registry = world
        .get_resource::<bevy_ecs::reflect::AppTypeRegistry>()
        .cloned()
        .unwrap_or_default();
    let registry = registry.read();
    let mut lines = Vec::new();
    let mut failed = Vec::new();
    let mut pending = pending.into_iter();
    while let Some(mut p) = pending.next() {
        let (result, calls) = run_drop(m, &mut instance, &mut p, frame, &registry);
        lines.extend(calls.iter().filter_map(|c| match c {
            HostCall::Log { site, args } => bridge::log_line(m, *site, args),
            _ => None,
        }));
        match result {
            Ok(()) => {}
            Err(None) => {
                // Out of the frame's fuel: the rest wait.
                let mut queue = lock(&m.capture_drops);
                let later = std::mem::take(&mut *queue);
                queue.push(p);
                queue.extend(pending);
                queue.extend(later);
                break;
            }
            Err(Some(e)) => failed.push((p.export.clone(), e)),
        }
    }
    m.give_back(instance);
    world.write_message_batch(lines);
    for (export, e) in failed {
        report(world, m, &export, e);
    }
}

/// Lets go of the drops [`run_drops`] left in `m`'s queue (the frame's
/// fuel used up, or its instance a call's that waits on the machine), `m`
/// going (unloaded or reloaded): their room is freed without their `Drop`
/// running, and one warning in `m`'s log says how many.
pub(crate) fn let_go_drops(world: &mut World, m: &LoadedMod) {
    let skipped = std::mem::take(&mut *lock(&m.capture_drops));
    let n = skipped.len();
    drop(skipped);
    if n == 0 {
        return;
    }
    let (s, were) = if n == 1 { ("", "was") } else { ("s", "were") };
    let text = format!(
        "{n} value{s} with `Drop` {were} let go without dropping as the mod went: the frame's fuel didn't cover them, or a call waited on the machine"
    );
    bevy_log::warn!("[{}] {text}", m.path);
    world.write_message(crate::ModLog {
        name: m.path.clone(),
        level: crate::LogLevel::Warn,
        text,
    });
}

/// One drop: `Err(None)` if the frame's fuel is used up (or a call of
/// the mod waiting on the machine holds the `Arc`s it holds).
fn run_drop(
    m: &LoadedMod,
    instance: &mut ModInstance,
    p: &mut PendingDrop,
    frame: u64,
    registry: &bevy_reflect::TypeRegistry,
) -> (Result<(), Option<CallFailure>>, Vec<HostCall>) {
    let host = |e: String| (Err(Some(CallFailure::from(e))), Vec::new());
    let limit = m.runtime.config().max_memory_bytes;
    let base = match crate::bridge::data_base(instance, limit) {
        Ok(base) => base,
        Err(e) => return host(e),
    };
    if p.image.bytes.len() > limit {
        return host("the captures are larger than the mod's memory".into());
    }
    // Its `Arc`s placed with it, and those others still hold saved back
    // after (the drop's own no longer count).
    let mut arcs = None;
    if !p.image.arcs.is_empty() {
        match m.arcs.try_enter() {
            Some(call) => arcs = Some(call),
            None => return (Err(None), Vec::new()),
        }
    }
    let mut buf = Vec::new();
    let placed = match &mut arcs {
        Some(call) => call.place(&p.image, &mut buf, base),
        None => p.image.place(&mut buf, base),
    };
    if let Err(e) = placed {
        return host(e);
    }
    if let Err(e) = instance.write_memory(base, &buf) {
        return host(e.to_string());
    }
    let budget = instance.fuel_budget();
    let fuel = m.draw_fuel(frame, budget);
    if fuel == 0 {
        return (Err(None), Vec::new());
    }
    if let Err(e) = instance.refuel_with(fuel) {
        return host(e.to_string());
    }
    instance.take_host_calls();
    instance.reset_heap(((base + buf.len()).div_ceil(8) * 8) as i32);
    let result = instance.call(&p.export, &[Value::I32(base as i32)]);
    m.return_fuel(frame, instance.remaining_fuel().min(fuel));
    let calls = instance.take_host_calls();
    match result {
        Ok(_) => {
            if let Some(mut call) = arcs {
                let cap = crate::components::KeptBytes::cap(limit);
                // One step budget for the blocks' walks.
                let _walks = CallWalks::begin(cap);
                let too_much = || crate::components::KeptBytes::too_much(cap);
                let mut mem = crate::heap::Live::new(instance, limit, &m.handles, registry);
                let kept = call
                    .read_blocks(&mut mem, cap, &too_much)
                    .and_then(|room| m.kept_bytes.set(&[(call.room_name(), room)], cap).map(drop));
                if let Err(e) = kept {
                    // (Its `Arc`s are let go with it.)
                    return (Err(Some(CallFailure::from(e))), calls);
                }
                call.commit(&[], &[]);
                call.done();
                p.image.arcs.clear();
            }
            (Ok(()), calls)
        }
        Err(e) => {
            let failure = bridge::failure(m, &e, &calls);
            (Err(Some(failure)), calls)
        }
    }
}

/// Reports a failed drop as a failed call of `what`.
fn report(world: &mut World, m: &LoadedMod, what: &str, e: CallFailure) {
    let policy = world.resource::<crate::ModFailurePolicy>().clone();
    let frame = world
        .get_resource::<crate::systems::ModFrame>()
        .map_or(0, |f| f.0);
    match crate::systems::decide(m, what, e, &policy, frame) {
        Ok(failure) => {
            world.write_message(crate::ModReport::Failed(failure));
        }
        Err(panic) => std::panic::panic_any(panic),
    }
}

/// How a `Vec` of `e`s aligns its elements, as the host copies them
/// (1 to 8).
pub(crate) fn elem_align(e: oxeon_compiler::layout::Elem<'_>) -> usize {
    let align = match e.ty() {
        FieldType::Struct(l) | FieldType::Enum(l) => l.align(),
        FieldType::Scalar(s) => s.size(),
        FieldType::String | FieldType::Vec(_) => 4,
        FieldType::Handle(_) => oxeon_compiler::layout::HANDLE_SIZE,
    };
    align.clamp(1, 8)
}

/// The [`HeapShape`] of a value laid out as `layout` (a mod's own type
/// the host keeps between calls, as a resource): its `String`s and `Vec`s,
/// through its structs, enums and `Vec`s' elements. Its node first; empty
/// for plain data.
pub(crate) fn layout_shape(layout: LayoutRef<'_>) -> HeapShape {
    /// A layout's node: being walked (and the node reserved for it if
    /// it was met again, holding itself through a `Vec`), or done.
    enum Seen {
        Walking(Option<u32>),
        Done(Option<u32>),
    }
    fn node(
        ty: FieldType<'_>,
        nodes: &mut Vec<Option<HeapNode>>,
        seen: &mut HashMap<String, Seen>,
    ) -> Option<u32> {
        match ty {
            FieldType::Scalar(_) | FieldType::Handle(_) => None,
            FieldType::String => Some(push(
                nodes,
                HeapNode::Vec {
                    size: 1,
                    align: 1,
                    elem: None,
                },
            )),
            FieldType::Vec(e) => {
                let elem = node(e.ty(), nodes, seen);
                Some(push(
                    nodes,
                    HeapNode::Vec {
                        size: e.size() as u32,
                        align: elem_align(e) as u32,
                        elem,
                    },
                ))
            }
            FieldType::Struct(l) | FieldType::Enum(l) => {
                match seen.get(l.name()) {
                    Some(Seen::Done(n)) => return *n,
                    Some(Seen::Walking(Some(n))) => return Some(*n),
                    // Met inside itself (through a `Vec`, so it owns
                    // memory): a node of its own, filled when its walk ends.
                    Some(Seen::Walking(None)) => {
                        let n = push_none(nodes);
                        seen.insert(l.name().to_owned(), Seen::Walking(Some(n)));
                        return Some(n);
                    }
                    None => {}
                }
                seen.insert(l.name().to_owned(), Seen::Walking(None));
                let made = if l.is_enum() {
                    let variants: Vec<Vec<(u32, u32)>> = l
                        .variants()
                        .map(|v| fields(v.fields(), nodes, seen))
                        .collect();
                    variants
                        .iter()
                        .any(|v| !v.is_empty())
                        .then_some(HeapNode::Enum(variants))
                } else {
                    let fs = fields(l.fields(), nodes, seen);
                    (!fs.is_empty()).then_some(HeapNode::Fields(fs))
                };
                let n = match seen.get(l.name()) {
                    Some(Seen::Walking(Some(n))) => {
                        // (It holds the `Vec` it was met through.)
                        nodes[*n as usize] = Some(made.unwrap_or(HeapNode::Fields(Vec::new())));
                        Some(*n)
                    }
                    _ => made.map(|m| push(nodes, m)),
                };
                seen.insert(l.name().to_owned(), Seen::Done(n));
                n
            }
        }
    }
    fn fields<'a>(
        fs: impl Iterator<Item = Field<'a>>,
        nodes: &mut Vec<Option<HeapNode>>,
        seen: &mut HashMap<String, Seen>,
    ) -> Vec<(u32, u32)> {
        fs.filter_map(|f| node(f.ty(), nodes, seen).map(|n| (f.offset() as u32, n)))
            .collect()
    }
    fn push(nodes: &mut Vec<Option<HeapNode>>, n: HeapNode) -> u32 {
        nodes.push(Some(n));
        nodes.len() as u32 - 1
    }
    fn push_none(nodes: &mut Vec<Option<HeapNode>>) -> u32 {
        nodes.push(None);
        nodes.len() as u32 - 1
    }
    let mut nodes = Vec::new();
    let mut seen = HashMap::new();
    let ty = if layout.is_enum() {
        FieldType::Enum(layout)
    } else {
        FieldType::Struct(layout)
    };
    let Some(root) = node(ty, &mut nodes, &mut seen) else {
        return HeapShape::default();
    };
    let mut nodes: Vec<HeapNode> = nodes.into_iter().map(|n| n.expect("filled")).collect();
    // The root goes first (it's pushed after what it holds, unless it
    // holds itself).
    let swap = |i: u32| match i {
        0 => root,
        i if i == root => 0,
        i => i,
    };
    nodes.swap(0, root as usize);
    for n in &mut nodes {
        match n {
            HeapNode::Fields(fs) => fs.iter_mut().for_each(|f| f.1 = swap(f.1)),
            HeapNode::Enum(vs) => vs.iter_mut().flatten().for_each(|f| f.1 = swap(f.1)),
            HeapNode::Array { elem, .. } => *elem = swap(*elem),
            HeapNode::Vec { elem: Some(e), .. } | HeapNode::Box { inner: Some(e), .. } => {
                *e = swap(*e)
            }
            HeapNode::Vec { .. }
            | HeapNode::Box { .. }
            | HeapNode::Arc { .. }
            | HeapNode::Table { .. } => {}
        }
    }
    HeapShape { nodes }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{Room, SharedObserverCounts, reserve_observers, take_bytes, take_reserved};
    use oxeon_compiler::Slots;

    /// A closure observer's captures waiting for their drop still count
    /// against the mod's room: an `observe` is refused until the drop has
    /// run, so despawning observers faster than their drops run can't
    /// make the host hold more than [`MAX_CAPTURE_BYTES`].
    #[test]
    fn captures_waiting_for_their_drop_keep_their_room() {
        let counts = SharedObserverCounts::default();
        let queue = DropQueue::default();
        let half = MAX_CAPTURE_BYTES / 2 + 1;
        let room = Room {
            key: 1,
            bytes: half,
        };
        reserve_observers(&counts, &[room]).unwrap();
        let slot = take_reserved(&counts, room, Entity::PLACEHOLDER);
        let mut kept = Kept::new(
            Image::plain(vec![0; half]),
            counts.clone(),
            Some(("{closure@0} drop".to_owned(), queue.clone())),
            ArcShared::new(Default::default()),
        );
        // Grown by 100 bytes since.
        kept.resize(half + 100).unwrap();
        assert!(take_bytes(&counts, half).is_err(), "kept");
        // The observer goes (its slot and its captures, in either order).
        drop(slot);
        drop(kept);
        assert_eq!(lock(&queue).len(), 1);
        assert!(
            take_bytes(&counts, half).is_err(),
            "queued, not dropped yet"
        );
        assert!(
            reserve_observers(
                &counts,
                &[Room {
                    key: 2,
                    bytes: half
                }]
            )
            .is_err(),
            "an `observe` is refused meanwhile"
        );
        // Its drop runs (or fails, or the mod goes): its room is free.
        lock(&queue).clear();
        take_bytes(&counts, MAX_CAPTURE_BYTES).unwrap();
    }

    /// A shape from a tampered module whose nodes each name many others
    /// (here one that names itself a thousand times) stops with an error
    /// within a bounded walk, without reading memory.
    #[test]
    fn a_tampered_shape_stops_the_walk() {
        let shape = HeapShape {
            nodes: vec![HeapNode::Fields(vec![(0, 0); 1000])],
        };
        let mut mem = crate::heap::Bytes {
            base: 0,
            bytes: Vec::new(),
            left: 0,
        };
        let e = save_captures(&shape, vec![0; 8], &mut mem, None).unwrap_err();
        assert!(e.contains("doesn't end"), "{e}");
        assert!(shape.check().is_err());
    }

    /// A map's value as the library lays it out: its states at `ptr`, its
    /// keys and values at 0, `cap` slots.
    fn map_root(ptr: u32, cap: u32) -> Vec<u8> {
        let mut root = vec![0u8; 24];
        for (at, w) in [(0, ptr), (4, cap), (8, cap), (20, cap)] {
            root[at..at + 4].copy_from_slice(&u32::to_le_bytes(w));
        }
        root
    }

    fn map_shape(elem: Option<u32>) -> HeapShape {
        let slots = Slots {
            size: 0,
            align: 1,
            elem,
        };
        HeapShape {
            nodes: vec![
                HeapNode::Table {
                    key: slots,
                    value: slots,
                },
                HeapNode::Fields(Vec::new()),
            ],
        }
    }

    /// A tampered module's map of slots of no bytes that still name a
    /// node, every slot holding an entry: the walk stops as its waiting
    /// values pass the room, not after one per slot.
    #[test]
    fn a_tampered_map_of_empty_slots_stops_the_walk() {
        let shape = map_shape(Some(1));
        assert!(shape.check().is_err());
        let cap = MAX_CAPTURE_BYTES - 64;
        let mut mem = crate::heap::Bytes {
            base: 0,
            bytes: vec![1; cap],
            left: usize::MAX,
        };
        let e = save_captures(&shape, map_root(0, cap as u32), &mut mem, None).unwrap_err();
        assert!(e.contains("doesn't end"), "{e}");
    }

    /// A tampered module's shapes whose walks would queue a value per
    /// byte (a map of empty slots naming a node, a `Vec` of bytes each
    /// naming one): the walk stops once a value per 4 bytes of the room
    /// waits, so the host's queue stays within twice the room.
    #[test]
    fn a_tampered_shape_queues_no_more_than_the_room_allows() {
        let room = 4096;
        let bytes = 3000;
        let vec_shape = HeapShape {
            nodes: vec![
                HeapNode::Vec {
                    size: 1,
                    align: 1,
                    elem: Some(1),
                },
                HeapNode::Fields(Vec::new()),
            ],
        };
        let mut vec_root = vec![0u8; 12];
        vec_root[4..8].copy_from_slice(&u32::to_le_bytes(bytes as u32));
        vec_root[8..12].copy_from_slice(&u32::to_le_bytes(bytes as u32));
        for (shape, root) in [
            (map_shape(Some(1)), map_root(0, bytes as u32)),
            (vec_shape, vec_root),
        ] {
            let mut mem = crate::heap::Bytes {
                base: 0,
                bytes: vec![1; bytes],
                left: usize::MAX,
            };
            MOST_WAITING.with(|m| m.set(0));
            let e = save_within(&shape, root, &mut mem, room, &too_much).unwrap_err();
            assert!(e.contains("doesn't end"), "{e}");
            let most = MOST_WAITING.with(|m| m.get());
            assert!(most <= room / 4, "{most} values waited");
        }
    }

    /// A tampered module's shape that passes [`HeapShape::check`] but
    /// names millions of nodes over a value of a few bytes (fields of
    /// fields, none of them reading memory): the walk stops after a few
    /// steps per byte of the value, not after a few per byte of the room,
    /// so the host's work stays in proportion to what it copies.
    #[test]
    fn a_tampered_shape_over_a_few_bytes_stops_in_proportion() {
        let shape = HeapShape {
            nodes: vec![
                HeapNode::Fields(vec![(0, 1); 2000]),
                HeapNode::Fields(vec![(0, 2); 2000]),
                HeapNode::Fields(Vec::new()),
            ],
        };
        shape.check().unwrap();
        let mut mem = crate::heap::Bytes {
            base: 0,
            bytes: Vec::new(),
            left: 0,
        };
        let e =
            save_within(&shape, vec![0; 8], &mut mem, MAX_CAPTURE_BYTES, &too_much).unwrap_err();
        assert!(e.contains("doesn't end"), "{e}");
        assert!(walk_steps(8, MAX_CAPTURE_BYTES) < 70_000);
        // The compiler's shapes walk as before: a `Vec<String>` of many.
        let (n, each) = (100_000usize, 3usize);
        let mut bytes = vec![b'x'; n * each];
        let strings = bytes.len();
        for i in 0..n {
            for w in [(i * each) as u32, each as u32, each as u32] {
                bytes.extend(w.to_le_bytes());
            }
        }
        let shape = HeapShape {
            nodes: vec![
                HeapNode::Vec {
                    size: 12,
                    align: 4,
                    elem: Some(1),
                },
                HeapNode::Vec {
                    size: 1,
                    align: 1,
                    elem: None,
                },
            ],
        };
        let mut root = Vec::new();
        for w in [strings as u32, n as u32, n as u32] {
            root.extend(w.to_le_bytes());
        }
        let mut mem = crate::heap::Bytes {
            base: 0,
            bytes,
            left: usize::MAX,
        };
        let image = save_within(&shape, root, &mut mem, 16 << 20, &too_much).unwrap();
        assert_eq!(image.relocs.len(), n + 1);
    }

    /// Many values in one call, each a tampered shape unfolding many
    /// nodes that copy nothing: the call's walks share one step budget,
    /// so the call's steps stay within a few per byte it copied, not a
    /// budget per value; and each walk has only the room the walks before
    /// it left. A legal large state (two 8 MiB `Vec<u8>`s) still saves.
    #[test]
    fn a_calls_walks_share_one_step_budget() {
        let ceiling = (16 << 20) + 2 * MAX_CAPTURE_BYTES;
        // Fields of fields over 8 bytes, many times.
        let fields = HeapShape {
            nodes: vec![
                HeapNode::Fields(vec![(0, 1); 2000]),
                HeapNode::Fields(vec![(0, 2); 2000]),
                HeapNode::Fields(Vec::new()),
            ],
        };
        fields.check().unwrap();
        {
            let _walks = CallWalks::begin(ceiling);
            let mut mem = crate::heap::Bytes {
                base: 0,
                bytes: Vec::new(),
                left: 0,
            };
            for _ in 0..1000 {
                let e = save_within(&fields, vec![0; 8], &mut mem, ceiling, &too_much).unwrap_err();
                assert!(e.contains("doesn't end"), "{e}");
            }
            let steps = CallWalks::steps();
            assert!(steps <= walk_steps(8, ceiling) + 1000, "{steps} steps");
        }
        // A `Vec<u8>` whose element unfolds 16 nodes per byte, copied
        // in full: stops at a few steps per byte copied.
        let n = 1 << 20;
        let mut nodes = vec![HeapNode::Vec {
            size: 1,
            align: 1,
            elem: Some(1),
        }];
        for i in 1..16 {
            nodes.push(HeapNode::Fields(vec![(0, i + 1)]));
        }
        nodes.push(HeapNode::Fields(Vec::new()));
        let chain = HeapShape { nodes };
        chain.check().unwrap();
        let vec_root = |len: usize| {
            let mut root = Vec::new();
            for w in [0u32, len as u32, len as u32] {
                root.extend(w.to_le_bytes());
            }
            root
        };
        {
            let _walks = CallWalks::begin(ceiling);
            let mut mem = crate::heap::Bytes {
                base: 0,
                bytes: vec![1; n],
                left: usize::MAX,
            };
            for _ in 0..4 {
                let e = save_within(&chain, vec_root(n), &mut mem, ceiling, &too_much).unwrap_err();
                assert!(e.contains("doesn't end"), "{e}");
            }
            let steps = CallWalks::steps();
            assert!(steps <= walk_steps(n + 64, ceiling) + 4, "{steps} steps");
        }
        // Legal: two 8 MiB `Vec<u8>`s in one call save; a third value
        // has only the room they left.
        let plain = HeapShape {
            nodes: vec![HeapNode::Vec {
                size: 1,
                align: 1,
                elem: None,
            }],
        };
        let big = 8 << 20;
        let _walks = CallWalks::begin(ceiling);
        let mut mem = crate::heap::Bytes {
            base: 0,
            bytes: vec![7; big],
            left: usize::MAX,
        };
        for _ in 0..2 {
            let image = save_within(&plain, vec_root(big), &mut mem, 16 << 20, &too_much).unwrap();
            assert_eq!(image.bytes.len(), 12 + big);
        }
        let e = save_within(&plain, vec_root(big), &mut mem, 16 << 20, &too_much).unwrap_err();
        assert_eq!(e, too_much());
    }

    /// Many small `Arc`s (as a `Local`'s `Default` may make), each
    /// block's value a tampered shape unfolding ~60 Ki nodes that copy
    /// nothing: alone, each block's walk passes; in one call's budget the
    /// blocks together stop within a few steps per byte copied.
    #[test]
    fn many_tampered_arc_blocks_share_the_calls_steps() {
        let n = 100u32;
        let shape = HeapShape {
            nodes: vec![
                HeapNode::Array {
                    stride: 4,
                    len: n,
                    elem: 1,
                },
                HeapNode::Arc {
                    size: 12,
                    align: 4,
                    inner: Some(2),
                    weak: false,
                },
                HeapNode::Fields(vec![(8, 3); 250]),
                HeapNode::Fields(vec![(0, 4); 240]),
                HeapNode::Fields(Vec::new()),
            ],
        };
        shape.check().unwrap();
        let mut bytes = Vec::new();
        for _ in 0..n {
            bytes.extend(words(&[1, 1, 0]));
        }
        let root = words(&(0..n).map(|i| 12 * i).collect::<Vec<_>>());
        let cap = 16 << 20;
        let run = |walks: Option<CallWalks>| {
            let mut mem = crate::heap::Bytes {
                base: 0,
                bytes: bytes.clone(),
                left: usize::MAX,
            };
            let (store, placed) = (ArcStore::default(), ArcPlaced::default());
            let mut save = store.save();
            save_sharing(
                &shape,
                root.clone(),
                &mut mem,
                cap,
                &too_much,
                (&mut save, &placed),
            )
            .unwrap();
            let left = store.save_left(&placed, &mut save, &mut mem, cap, &too_much);
            let steps = CallWalks::steps();
            drop(walks);
            (left, steps)
        };
        // Alone, each block has a budget of its own: they all pass.
        run(None).0.unwrap();
        let (left, steps) = run(Some(CallWalks::begin(cap)));
        let e = left.unwrap_err();
        assert!(e.contains("doesn't end"), "{e}");
        assert!(
            steps <= walk_steps(64 * n as usize, cap) + 1,
            "{steps} steps"
        );
    }

    /// A `HashMap<(), ()>` claiming more slots than the room: refused
    /// before its states are read.
    #[test]
    fn a_map_of_more_slots_than_the_room_is_refused_unread() {
        let shape = map_shape(None);
        shape.check().unwrap();
        let cap = 4 * MAX_CAPTURE_BYTES;
        let mut mem = crate::heap::Bytes {
            base: 0,
            bytes: vec![1; cap],
            left: usize::MAX,
        };
        let e = save_captures(&shape, map_root(0, cap as u32), &mut mem, None).unwrap_err();
        assert_eq!(e, too_much());
        assert_eq!(mem.left, usize::MAX, "nothing read");
    }

    fn arc_shape(inner: Option<u32>, size: u32) -> HeapShape {
        let mut nodes = vec![HeapNode::Arc {
            size,
            align: 4,
            inner,
            weak: false,
        }];
        if inner.is_some() {
            // The value after the counts: an `Option<Arc<..>>`-like
            // pointer back to an `ArcInner` of the same shape.
            nodes.push(HeapNode::Fields(vec![(8, 0)]));
        }
        HeapShape { nodes }
    }

    fn words(ws: &[u32]) -> Vec<u8> {
        ws.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    /// Two kept values holding clones of one `Arc` share one block,
    /// counted once; letting them go takes the strong count down as their
    /// drops would, and the block goes with the last.
    #[test]
    fn clones_of_an_arc_share_one_block_until_the_last_goes() {
        let shape = arc_shape(None, 12);
        let mut store = ArcStore::default();
        // `ArcInner` at 64: strong 2, weak 1, value 7.
        let mut bytes = vec![0u8; 64];
        bytes.extend(words(&[2, 1, 7]));
        let mut mem = crate::heap::Bytes {
            base: 0,
            bytes,
            left: usize::MAX,
        };
        let placed = ArcPlaced::default();
        let mut save = store.save();
        let a = save_sharing(
            &shape,
            words(&[64]),
            &mut mem,
            4096,
            &too_much,
            (&mut save, &placed),
        )
        .unwrap();
        let b = save_sharing(
            &shape,
            words(&[64]),
            &mut mem,
            4096,
            &too_much,
            (&mut save, &placed),
        )
        .unwrap();
        store
            .save_left(&placed, &mut save, &mut mem, 4096, &too_much)
            .unwrap();
        assert_eq!(a.arcs, b.arcs);
        assert_eq!(a.bytes, words(&[0]), "the pointer left 0");
        store.commit(&placed, save, &[&a.arcs, &b.arcs], &[]);
        assert_eq!(store.blocks.len(), 1);
        assert_eq!(store.room, 12);
        let id = a.arcs[0].1;
        assert_eq!(store.blocks[&id].holders.strong, 2);

        // A call placing `a` drops its clone; `b` still holds the block,
        // which is read again from where it was placed.
        let mut placed = ArcPlaced::default();
        let mut buf = Vec::new();
        a.place_with(&mut buf, 0, &store, &mut placed).unwrap();
        assert_eq!(word(&buf, 0).unwrap(), 8, "the block after the value");
        assert_eq!(&buf[8..20], words(&[2, 1, 7]));
        buf[8..12].copy_from_slice(&1u32.to_le_bytes());
        let mut mem = crate::heap::Bytes {
            base: 0,
            bytes: buf,
            left: usize::MAX,
        };
        let mut save = store.save();
        store
            .save_left(&placed, &mut save, &mut mem, 4096, &too_much)
            .unwrap();
        store.commit(&placed, save, &[], &[]);
        assert_eq!(store.blocks[&id].holders.strong, 1);
        assert_eq!(word(&store.blocks[&id].image.bytes, 0).unwrap(), 1);

        // `b` let go without its drop: the block goes.
        store.let_go(&b);
        assert!(store.blocks.is_empty());
        assert_eq!(store.room, 0);
    }

    /// An `Arc` and a `Weak` to one block, as two kept values: letting
    /// the `Arc` go takes the value (strong 0, the `Arc`s' weak reference
    /// gone, its bytes zeroed) and keeps the block's counts for the `Weak`,
    /// placed so `upgrade` sees 0; the block goes with the `Weak`.
    #[test]
    fn a_weak_keeps_the_block_not_the_value() {
        let mut shape = arc_shape(None, 12);
        let weak_shape = {
            let HeapNode::Arc { size, align, .. } = shape.nodes[0] else {
                unreachable!()
            };
            HeapShape {
                nodes: vec![HeapNode::Arc {
                    size,
                    align,
                    inner: None,
                    weak: true,
                }],
            }
        };
        // `ArcInner` at 64: strong 1, weak 2 (the `Arc`s', the `Weak`).
        let mut bytes = vec![0u8; 64];
        bytes.extend(words(&[1, 2, 7]));
        let mut mem = crate::heap::Bytes {
            base: 0,
            bytes,
            left: usize::MAX,
        };
        let mut store = ArcStore::default();
        let placed = ArcPlaced::default();
        let mut save = store.save();
        let mut sharing = |shape: &HeapShape, root: Vec<u8>, save: &mut ArcSave| {
            save_sharing(shape, root, &mut mem, 4096, &too_much, (save, &placed)).unwrap()
        };
        let strong = sharing(&shape, words(&[64]), &mut save);
        let weak = sharing(&weak_shape, words(&[64]), &mut save);
        let never = sharing(&weak_shape, words(&[0]), &mut save);
        assert!(never.arcs.is_empty(), "`Weak::new()` points to nothing");
        let id = strong.arcs[0].1;
        assert_eq!(weak.arcs, [(WEAK, id)]);
        store
            .save_left(&placed, &mut save, &mut mem, 4096, &too_much)
            .unwrap();
        store.commit(&placed, save, &[&strong.arcs, &weak.arcs], &[]);
        let b = &store.blocks[&id];
        assert_eq!((b.holders.strong, b.holders.weak, b.alive), (1, 1, true));

        // The `Arc` let go without its drop: the value goes, the block stays.
        store.let_go(&strong);
        let b = &store.blocks[&id];
        assert_eq!((b.holders.strong, b.holders.weak, b.alive), (0, 1, false));
        assert_eq!(b.image.bytes, words(&[0, 1, 0]));
        assert_eq!(store.room, 12);

        // Placed with the `Weak`, its counts only.
        let (mut placed, mut buf) = (ArcPlaced::default(), Vec::new());
        weak.place_with(&mut buf, 0, &store, &mut placed).unwrap();
        assert_eq!(word(&buf, 0).unwrap(), 8);
        assert_eq!(&buf[8..20], words(&[0, 1, 0]));
        assert_eq!(placed.refs[&id], Holders { strong: 0, weak: 1 });

        // Read again from a call where the mod dropped the `Weak` (weak
        // 0): no kept value holds it, so it goes.
        buf[12..16].copy_from_slice(&0u32.to_le_bytes());
        let mut mem = crate::heap::Bytes {
            base: 0,
            bytes: buf,
            left: usize::MAX,
        };
        let mut save = store.save();
        store
            .save_left(&placed, &mut save, &mut mem, 4096, &too_much)
            .unwrap();
        store.commit(&placed, save, &[], &[]);
        assert!(store.blocks.is_empty());
        assert_eq!(store.room, 0);

        // A value whose `Arc` the mod dropped in the call (strong 0, weak
        // 1 left for the `Weak`) is read as the block's counts only.
        shape = weak_shape;
        let mut bytes = vec![0u8; 64];
        bytes.extend(words(&[0, 1, 0xdead]));
        let mut mem = crate::heap::Bytes {
            base: 0,
            bytes,
            left: usize::MAX,
        };
        let placed = ArcPlaced::default();
        let mut save = store.save();
        let weak = save_sharing(
            &shape,
            words(&[64]),
            &mut mem,
            4096,
            &too_much,
            (&mut save, &placed),
        )
        .unwrap();
        store
            .save_left(&placed, &mut save, &mut mem, 4096, &too_much)
            .unwrap();
        store.commit(&placed, save, &[&weak.arcs], &[]);
        let b = &store.blocks[&weak.arcs[0].1];
        assert_eq!((b.holders.weak, b.alive), (1, false));
        assert_eq!(
            b.image.bytes,
            words(&[0, 1, 0]),
            "the dropped value isn't kept"
        );
        store.let_go(&weak);
        assert!(store.blocks.is_empty());
    }

    /// A kept `Weak` naming a block the store doesn't have (an image
    /// tampered with, or a block gone) is refused when placed, not
    /// trusted; one at an offset past its value is refused too, and one
    /// pointing past the mod's memory isn't read.
    #[test]
    fn a_tampered_weak_is_refused_not_trusted() {
        let store = ArcStore::default();
        let image = Image {
            bytes: words(&[0]),
            arcs: vec![(WEAK, 9)],
            ..Image::default()
        };
        let e = image
            .place_with(&mut Vec::new(), 0, &store, &mut ArcPlaced::default())
            .unwrap_err();
        assert!(e.contains("doesn't keep"), "{e}");

        let mut store = ArcStore::default();
        store.blocks.insert(
            9,
            ArcBlock {
                image: Image::plain(words(&[0, 1])),
                shape: Arc::new(HeapShape::default()),
                size: 8,
                inner: None,
                holders: Holders { strong: 0, weak: 1 },
                alive: false,
            },
        );
        let image = Image {
            bytes: words(&[0]),
            arcs: vec![(WEAK | 64, 9)],
            ..Image::default()
        };
        let e = image
            .place_with(&mut Vec::new(), 0, &store, &mut ArcPlaced::default())
            .unwrap_err();
        assert!(e.contains("past their value"), "{e}");

        let shape = HeapShape {
            nodes: vec![HeapNode::Arc {
                size: 12,
                align: 4,
                inner: None,
                weak: true,
            }],
        };
        let mut mem = crate::heap::Bytes {
            base: 0,
            bytes: vec![0; 64],
            left: usize::MAX,
        };
        let placed = ArcPlaced::default();
        let mut save = store.save();
        save_sharing(
            &shape,
            words(&[u32::MAX - 4]),
            &mut mem,
            4096,
            &too_much,
            (&mut save, &placed),
        )
        .unwrap();
        let e = store
            .save_left(&placed, &mut save, &mut mem, 4096, &too_much)
            .unwrap_err();
        assert!(e.contains("past the mod's memory"), "{e}");
    }

    /// A crafted module's `Arc`s: one pointing at itself is read once
    /// (blocks are found by address), one pointing past the memory is
    /// refused, and more blocks than the room allows are refused once
    /// they pass it, each read bounded.
    #[test]
    fn a_tampered_arc_graph_is_read_once_and_within_the_room() {
        // An `ArcInner` at 16 whose value points back at it.
        let shape = arc_shape(Some(1), 12);
        let mut bytes = vec![0u8; 16];
        bytes.extend(words(&[1, 1, 16]));
        let mut mem = crate::heap::Bytes {
            base: 0,
            bytes,
            left: usize::MAX,
        };
        let (store, placed) = (ArcStore::default(), ArcPlaced::default());
        let mut save = store.save();
        let image = save_sharing(
            &shape,
            words(&[16]),
            &mut mem,
            4096,
            &too_much,
            (&mut save, &placed),
        )
        .unwrap();
        store
            .save_left(&placed, &mut save, &mut mem, 4096, &too_much)
            .unwrap();
        assert_eq!(save.blocks.len(), 1);
        assert_eq!(
            save.blocks[0].1.image.arcs,
            [(8, image.arcs[0].1)],
            "itself"
        );

        // Past the memory.
        let mut save = store.save();
        save_sharing(
            &shape,
            words(&[u32::MAX - 4]),
            &mut mem,
            4096,
            &too_much,
            (&mut save, &placed),
        )
        .unwrap();
        let e = store
            .save_left(&placed, &mut save, &mut mem, 4096, &too_much)
            .unwrap_err();
        assert!(e.contains("past the mod's memory"), "{e}");

        // 64 distinct `Arc`s of 8 bytes: the value's room (12 each) fits,
        // the blocks' (8 each) don't.
        let n = 64u32;
        let shape = HeapShape {
            nodes: vec![
                HeapNode::Array {
                    stride: 4,
                    len: n,
                    elem: 1,
                },
                HeapNode::Arc {
                    size: 8,
                    align: 4,
                    inner: None,
                    weak: false,
                },
            ],
        };
        let mut mem = crate::heap::Bytes {
            base: 0,
            bytes: vec![1; 8 * n as usize],
            left: usize::MAX,
        };
        let root = words(&(0..n).map(|i| 8 * i).collect::<Vec<_>>());
        let room = 12 * n as usize;
        let mut save = store.save();
        let image = save_sharing(
            &shape,
            root,
            &mut mem,
            room,
            &too_much,
            (&mut save, &placed),
        )
        .unwrap();
        assert_eq!(image.arcs.len(), n as usize);
        let e = store
            .save_left(&placed, &mut save, &mut mem, room / 2, &too_much)
            .unwrap_err();
        assert_eq!(e, too_much());
        assert!(save.room <= room / 2, "{} read", save.room);
    }
}
