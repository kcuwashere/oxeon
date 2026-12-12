//! Handles mods hold: the ids the host knows the game's assets by.
//!
//! A mod's `Handle<A>` is a number. Each mod has a table of the handles it
//! was given or loaded: a handle going into a call gets an id there, and an
//! id coming back is looked up, checked to be one the mod was given and of
//! the asset type its field holds. A handle with a path is known by
//! `oxeon_host::asset_id` of the path, so `load("a.png")` in the mod and
//! the game's handle for `a.png` are equal; others are numbered from
//! [`UNNAMED`]. 0 is `Handle::default()`.
//!
//! The table outlives a hot reload (ids in a mod's resources stay good)
//! and is dropped with the mod; it holds the handles strongly, so what a
//! mod was given stays loaded while the mod is.

use std::any::TypeId;
use std::collections::HashMap;
use std::sync::Mutex;

use bevy_asset::{AssetId, UntypedAssetId, UntypedHandle};

/// The most handles one mod's table holds.
pub const MAX_HANDLES: usize = 1 << 16;

/// The first id of handles without a path (the top bit set: never an
/// id from a path).
const UNNAMED: u64 = 1 << 63;

/// The first id of the handles every mod is given (Bevy's constant
/// handles in built-ins' defaults, [`crate::OxeonBindings`]' `given`), by
/// their index there: the top two bits set, above the unnamed ones.
const GIVEN: u64 = 3 << 62;

/// The id of the `index`th handle every mod is given.
pub(crate) fn given_id(index: usize) -> u64 {
    GIVEN | index as u64
}

/// One mod's handles, by id.
#[derive(Default)]
pub(crate) struct HandleTable(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    by_id: HashMap<u64, UntypedHandle>,
    by_asset: HashMap<UntypedAssetId, u64>,
    next: u64,
}

impl Inner {
    fn add(&mut self, id: u64, handle: &UntypedHandle) -> Result<(), String> {
        if self.by_id.len() >= MAX_HANDLES {
            return Err(format!("the mod holds more than {MAX_HANDLES} handles"));
        }
        self.by_id.insert(id, handle.clone());
        self.by_asset.entry(handle.id()).or_insert(id);
        Ok(())
    }
}

/// Whether it's `Handle::default()` (of any asset type).
fn is_default(handle: &UntypedHandle) -> bool {
    matches!(handle, UntypedHandle::Uuid { uuid, .. } if *uuid == AssetId::<()>::DEFAULT_UUID)
}

impl HandleTable {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A table holding `given`, the handles every mod is given, by
    /// [`given_id`].
    pub fn with_given(given: &[UntypedHandle]) -> HandleTable {
        let mut inner = Inner::default();
        for (i, handle) in given.iter().enumerate() {
            inner.by_id.insert(given_id(i), handle.clone());
            inner.by_asset.entry(handle.id()).or_insert(given_id(i));
        }
        HandleTable(Mutex::new(inner))
    }

    /// The id a game's handle crosses into a mod as: the one it has, or a
    /// new one.
    pub fn id_of(&self, handle: &UntypedHandle) -> Result<u64, String> {
        if is_default(handle) {
            return Ok(0);
        }
        let mut t = self.inner();
        if let Some(&id) = t.by_asset.get(&handle.id()) {
            return Ok(id);
        }
        let by_path = handle
            .path()
            .map(|p| oxeon_host::asset_id(p.to_string()))
            .filter(|id| !t.by_id.contains_key(id));
        let id = match by_path {
            Some(id) => id,
            None => {
                t.next += 1;
                UNNAMED | t.next
            }
        };
        t.add(id, handle)?;
        Ok(id)
    }

    /// The handle a mod's id stands for, as a handle to `asset`s: one the
    /// mod was given (or `Handle::default()` for 0).
    pub fn handle(&self, id: u64, asset: TypeId) -> Result<UntypedHandle, String> {
        if id == 0 {
            return Ok(UntypedHandle::Uuid {
                type_id: asset,
                uuid: AssetId::<()>::DEFAULT_UUID,
            });
        }
        let t = self.inner();
        let handle = t
            .by_id
            .get(&id)
            .ok_or_else(|| format!("a handle the mod wasn't given (id {id})"))?;
        if handle.type_id() != asset {
            return Err(format!("a handle to another type of asset (id {id})"));
        }
        Ok(handle.clone())
    }

    /// Whether the table has room for `ids` (those it doesn't hold yet),
    /// before they're loaded.
    pub fn room_for(&self, ids: impl IntoIterator<Item = u64>) -> Result<(), String> {
        let t = self.inner();
        let new: std::collections::HashSet<u64> = ids
            .into_iter()
            .filter(|id| !t.by_id.contains_key(id))
            .collect();
        if t.by_id.len() + new.len() > MAX_HANDLES {
            return Err(format!("the mod holds more than {MAX_HANDLES} handles"));
        }
        Ok(())
    }

    /// Records `handle`, which the mod loaded from `path` and holds as `id`;
    /// whether it's new to the table.
    pub fn loaded(&self, id: u64, path: &str, handle: &UntypedHandle) -> Result<bool, String> {
        let mut t = self.inner();
        match t.by_id.get(&id) {
            Some(known) if known.id() == handle.id() => Ok(false),
            Some(_) => Err(format!(
                "`{path}` was loaded as another type of asset, or shares its id with another path"
            )),
            None => t.add(id, handle).map(|()| true),
        }
    }

    /// Drops the handles of `ids`, loaded by a call that then failed: the
    /// assets aren't kept for it (Bevy frees them once no handle is left).
    pub fn forget(&self, ids: &[u64]) {
        let mut t = self.inner();
        for id in ids {
            if let Some(handle) = t.by_id.remove(id)
                && t.by_asset.get(&handle.id()) == Some(id)
            {
                t.by_asset.remove(&handle.id());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Picture;
    struct Sound;

    fn uuid_handle<A: 'static>(n: u128) -> UntypedHandle {
        UntypedHandle::Uuid {
            type_id: TypeId::of::<A>(),
            uuid: bevy_asset::uuid::Uuid::from_u128(n),
        }
    }

    /// An id comes back only as the handle it was given for, as a handle
    /// to its asset type; ids the mod wasn't given are refused.
    #[test]
    fn ids_are_checked_coming_back() {
        let table = HandleTable::default();
        let pic = uuid_handle::<Picture>(7);
        let id = table.id_of(&pic).unwrap();
        assert_eq!(id >> 63, 1, "no path: numbered");
        assert_eq!(
            table.id_of(&pic).unwrap(),
            id,
            "the same handle, the same id"
        );
        assert_ne!(table.id_of(&uuid_handle::<Picture>(8)).unwrap(), id);
        assert_eq!(
            table.handle(id, TypeId::of::<Picture>()).unwrap().id(),
            pic.id()
        );
        let err = table.handle(id, TypeId::of::<Sound>()).unwrap_err();
        assert!(err.contains("another type of asset"), "{err}");
        let err = table.handle(id + 100, TypeId::of::<Picture>()).unwrap_err();
        assert!(err.contains("wasn't given"), "{err}");
        // 0 is the default handle, of the type asked for.
        let default = table.handle(0, TypeId::of::<Sound>()).unwrap();
        assert!(is_default(&default) && default.type_id() == TypeId::of::<Sound>());
        assert_eq!(table.id_of(&default).unwrap(), 0);
    }

    /// A loaded handle is known by its path's id; the same id for another
    /// asset is refused.
    #[test]
    fn loads_are_kept_by_their_path() {
        let table = HandleTable::default();
        let id = oxeon_host::asset_id("a.png");
        let pic = uuid_handle::<Picture>(1);
        table.loaded(id, "a.png", &pic).unwrap();
        table.loaded(id, "a.png", &pic).unwrap();
        assert_eq!(table.id_of(&pic).unwrap(), id);
        let err = table
            .loaded(id, "a.png", &uuid_handle::<Sound>(2))
            .unwrap_err();
        assert!(err.contains("another type of asset"), "{err}");
    }

    /// The handles every mod is given come back as themselves, and the
    /// game's equal handles cross in with their ids; they're apart from
    /// the unnamed and the loaded ones.
    #[test]
    fn given_handles_have_fixed_ids() {
        let clear = uuid_handle::<Picture>(9);
        let table = HandleTable::with_given(std::slice::from_ref(&clear));
        let id = given_id(0);
        assert_eq!(table.handle(id, TypeId::of::<Picture>()).unwrap(), clear);
        assert_eq!(table.id_of(&clear).unwrap(), id);
        let other = table.id_of(&uuid_handle::<Picture>(10)).unwrap();
        assert!(other != id && other >> 62 == 2, "{other:x}");
        assert!(oxeon_host::asset_id("a.png") >> 63 == 0);
        let err = table
            .handle(given_id(1), TypeId::of::<Picture>())
            .unwrap_err();
        assert!(err.contains("wasn't given"), "{err}");
    }

    /// A mod holds at most `MAX_HANDLES`.
    #[test]
    fn the_table_is_bounded() {
        let table = HandleTable::default();
        for n in 0..MAX_HANDLES as u128 {
            table.id_of(&uuid_handle::<Picture>(n + 1)).unwrap();
        }
        let err = table
            .id_of(&uuid_handle::<Picture>(0xFFFF_FFFF))
            .unwrap_err();
        assert!(err.contains("more than"), "{err}");
    }
}
