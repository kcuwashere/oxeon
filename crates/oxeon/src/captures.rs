//! What closures observing entities capture
//! (`commands.entity(e).observe(move |ev: On<E>, ..| ..)`), kept between
//! calls. Each call's heap is freed after it, so a closure value holding a
//! `String`, `Vec` or `Box` would point at memory the next call reuses:
//! the host copies the closure value out of the mod's memory with what
//! its captures own ([`save`], following the compiler's [`HeapShape`]),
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
}

impl Image {
    /// Plain bytes, pointing nowhere.
    pub fn plain(bytes: Vec<u8>) -> Image {
        Image {
            bytes,
            relocs: Vec::new(),
        }
    }

    /// The room it takes, counted against [`MAX_CAPTURE_BYTES`].
    pub fn room(&self) -> usize {
        self.bytes
            .len()
            .saturating_add(self.relocs.len().saturating_mul(4))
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

/// The closure value `root` (its bytes, read from the mod's memory), with
/// what its captures own as `shape` says, as an [`Image`] of at most
/// [`MAX_CAPTURE_BYTES`]. A `Vec`'s capacity becomes its length (an empty
/// one is `Vec::new()`'s), so only what it holds is copied.
///
/// The shape comes from the module (its metadata, for one compiled ahead
/// of time), so it's checked as it's followed: every read is within the
/// value or the mod's memory, and the walk stops past a bound.
pub(crate) fn save(
    shape: &HeapShape,
    root: Vec<u8>,
    mem: &mut dyn Memory,
) -> Result<Image, String> {
    save_within(shape, root, mem, MAX_CAPTURE_BYTES, &too_much)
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
    fn new(room: usize) -> Work {
        Work {
            items: vec![(0, 0)],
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

/// [`save`], into an [`Image`] taking at most `room` bytes (`too_much`
/// says why one that would take more fails).
pub(crate) fn save_within(
    shape: &HeapShape,
    root: Vec<u8>,
    mem: &mut dyn Memory,
    room: usize,
    too_much: &dyn Fn() -> String,
) -> Result<Image, String> {
    if root.len() > room {
        return Err(too_much());
    }
    let mut image = Image::plain(root);
    if shape.is_plain() {
        return Ok(image);
    }
    // Each step is a value at an offset; a struct inside another starts
    // where its first field does, so a few steps per byte at most.
    let mut steps = 4 * room;
    // What the `Vec`s of empty values hold, counted as
    // [`EMPTY_ELEMENT_COST`] bytes each.
    let mut empty = 0usize;
    let mut work = Work::new(room);
    while let Some((node, at)) = work.pop() {
        steps = steps
            .checked_sub(1)
            .ok_or("the captures' shape doesn't end")?;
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
) -> Result<(), String> {
    let mut result = Ok(());
    for call in calls {
        let HostCall::Observe {
            observer,
            captures,
            relocs,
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
        match save(heap, std::mem::take(captures), mem) {
            Ok(image) => {
                *captures = image.bytes;
                *relocs = image.relocs;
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
    let Ok((info, size)) = bridge::entity_observer(m, observer) else {
        return;
    };
    let Some(oxeon_compiler::SystemParam::Captures {
        drop: Some(export), ..
    }) = info.params.first()
    else {
        return;
    };
    if image.bytes.len() < size {
        return;
    }
    queue_drop(&m.observer_counts, &m.capture_drops, export.clone(), image);
}

/// [`drop_unkept`] for each `observe` in `calls` (taking its captures):
/// a call's commands that won't apply, after [`save_observed`].
pub(crate) fn drop_unapplied(m: &LoadedMod, calls: &mut [HostCall]) {
    for call in calls {
        if let HostCall::Observe {
            observer,
            captures,
            relocs,
            ..
        } = call
        {
            let image = Image {
                bytes: std::mem::take(captures),
                relocs: std::mem::take(relocs),
            };
            drop_unkept(m, *observer, image);
        }
    }
}

/// Queues `image` to be dropped by `export`, its room counted in
/// `counts` until the drop has run (so a mod can't pile up closure
/// values to drop faster than its fuel drops them: its `observe`s are
/// refused while they fill its room).
fn queue_drop(counts: &SharedObserverCounts, queue: &DropQueue, export: String, image: Image) {
    let room = image.room();
    crate::events::hold_bytes(counts, room);
    lock(queue).push(PendingDrop {
        export,
        image,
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
/// `impl Drop`, for [`drop_locals`]: Bevy keeps a system its schedule
/// let go until the app ends, so the host drops them itself.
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
        m.kept_bytes.forget(
            drops
                .iter()
                .filter(|(param, _)| set.values.remove(param).is_some())
                .map(|(param, _)| crate::components::KeptBytes::local_name(runner, *param)),
        );
        return;
    }
    for (param, export) in drops {
        if let Some(image) = set.values.remove(param) {
            lock(&m.capture_drops).push(PendingDrop {
                export: export.clone(),
                image,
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
    /// A call of the observer waits on the machine (an editor plugin's):
    /// `image` is as it found it, not as it leaves it.
    pub in_call: bool,
}

impl Kept {
    pub fn new(
        image: Image,
        counts: SharedObserverCounts,
        drop: Option<(String, DropQueue)>,
    ) -> Kept {
        Kept {
            slot: image.room(),
            image,
            extra: 0,
            counts,
            drop,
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
        if let Some((export, queue)) = self.drop.take()
            && !self.in_call
        {
            queue_drop(
                &self.counts,
                &queue,
                export,
                std::mem::take(&mut self.image),
            );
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
    let mut lines = Vec::new();
    let mut failed = Vec::new();
    let mut pending = pending.into_iter();
    while let Some(p) = pending.next() {
        let (result, calls) = run_drop(m, &mut instance, &p, frame);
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

/// One drop: `Err(None)` if the frame's fuel is used up.
fn run_drop(
    m: &LoadedMod,
    instance: &mut ModInstance,
    p: &PendingDrop,
    frame: u64,
) -> (Result<(), Option<CallFailure>>, Vec<HostCall>) {
    let host = |e: String| (Err(Some(CallFailure::from(e))), Vec::new());
    let base = instance.global_i32("oxeon_data_base").unwrap_or(0) as usize;
    if p.image.bytes.len() > m.runtime.config().max_memory_bytes {
        return host("the captures are larger than the mod's memory".into());
    }
    let mut buf = Vec::new();
    if let Err(e) = p.image.place(&mut buf, base) {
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
        Ok(_) => (Ok(()), calls),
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
    fn node(
        ty: FieldType<'_>,
        nodes: &mut Vec<Option<HeapNode>>,
        seen: &mut HashMap<String, Option<u32>>,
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
                if let Some(n) = seen.get(l.name()) {
                    return *n;
                }
                let n = if l.is_enum() {
                    let variants: Vec<Vec<(u32, u32)>> = l
                        .variants()
                        .map(|v| fields(v.fields(), nodes, seen))
                        .collect();
                    variants
                        .iter()
                        .any(|v| !v.is_empty())
                        .then(|| push(nodes, HeapNode::Enum(variants)))
                } else {
                    let fs = fields(l.fields(), nodes, seen);
                    (!fs.is_empty()).then(|| push(nodes, HeapNode::Fields(fs)))
                };
                seen.insert(l.name().to_owned(), n);
                n
            }
        }
    }
    fn fields<'a>(
        fs: impl Iterator<Item = Field<'a>>,
        nodes: &mut Vec<Option<HeapNode>>,
        seen: &mut HashMap<String, Option<u32>>,
    ) -> Vec<(u32, u32)> {
        fs.filter_map(|f| node(f.ty(), nodes, seen).map(|n| (f.offset() as u32, n)))
            .collect()
    }
    fn push(nodes: &mut Vec<Option<HeapNode>>, n: HeapNode) -> u32 {
        nodes.push(Some(n));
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
    // The root goes first: it's pushed last, after what it holds.
    let last = nodes.len() as u32 - 1;
    debug_assert_eq!(root, last);
    let swap = |i: u32| match i {
        0 => last,
        i if i == last => 0,
        i => i,
    };
    nodes.swap(0, last as usize);
    for n in &mut nodes {
        match n {
            HeapNode::Fields(fs) => fs.iter_mut().for_each(|f| f.1 = swap(f.1)),
            HeapNode::Enum(vs) => vs.iter_mut().flatten().for_each(|f| f.1 = swap(f.1)),
            HeapNode::Array { elem, .. } => *elem = swap(*elem),
            HeapNode::Vec { elem: Some(e), .. } | HeapNode::Box { inner: Some(e), .. } => {
                *e = swap(*e)
            }
            HeapNode::Vec { .. } | HeapNode::Box { .. } | HeapNode::Table { .. } => {}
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
        let e = save(&shape, vec![0; 8], &mut mem).unwrap_err();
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
        let e = save(&shape, map_root(0, cap as u32), &mut mem).unwrap_err();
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
        let e = save(&shape, map_root(0, cap as u32), &mut mem).unwrap_err();
        assert_eq!(e, too_much());
        assert_eq!(mem.left, usize::MAX, "nothing read");
    }
}
