//! The ports on this machine the editor's sessions and its plugins' TCP
//! listeners hold, by number alone (any address, either family): neither
//! takes one the other holds. A plugin listening on a game's port (on
//! `[::1]` while the game is on `127.0.0.1`, or before the game starts)
//! would otherwise be sent the session's token by `:attach`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// The ports held, shared by the editor ([`crate::Editor::ports`]) and its
/// plugins' runtime (the app gives it to `oxeon_runtime::PluginBounds`).
#[derive(Debug, Default)]
pub struct Ports {
    held: Mutex<Held>,
}

/// How many holders each port has.
#[derive(Debug, Default)]
struct Held {
    sessions: BTreeMap<u16, usize>,
    listeners: BTreeMap<u16, usize>,
}

impl Ports {
    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Holds `port` for a session, from the start of its attach to its
    /// detach (the hold dropped): `None` if a plugin's listener holds it.
    pub fn hold_session(self: &Arc<Self>, port: u16) -> Option<SessionPort> {
        let mut held = self.held();
        if held.listeners.contains_key(&port) {
            return None;
        }
        *held.sessions.entry(port).or_default() += 1;
        Some(SessionPort {
            ports: self.clone(),
            port,
        })
    }

    /// Holds `port` for a plugin's listener: false, refused, if a session
    /// (attached, or attaching) holds it.
    pub fn hold_listener(&self, port: u16) -> bool {
        let mut held = self.held();
        if held.sessions.contains_key(&port) {
            return false;
        }
        *held.listeners.entry(port).or_default() += 1;
        true
    }

    /// Gives back a port [`Ports::hold_listener`] held, its listener closed.
    pub fn release_listener(&self, port: u16) {
        release(&mut self.held().listeners, port);
    }
}

/// A session's hold on its port: given back when dropped.
#[derive(Debug)]
pub struct SessionPort {
    ports: Arc<Ports>,
    port: u16,
}

impl Drop for SessionPort {
    fn drop(&mut self) {
        release(&mut self.ports.held().sessions, self.port);
    }
}

fn release(holders: &mut BTreeMap<u16, usize>, port: u16) {
    if let Some(n) = holders.get_mut(&port) {
        *n -= 1;
        if *n == 0 {
            holders.remove(&port);
        }
    }
}
