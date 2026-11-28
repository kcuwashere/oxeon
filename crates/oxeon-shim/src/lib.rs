//! Native Rust implementation of the Oxeon mod API.
//!
//! The core of Oxeon is a subset of Rust. A mod that sticks to that subset
//! and imports only from `oxeon_shim::prelude` also compiles as a native
//! Bevy plugin, which is useful for debugging, benchmarking, and promoting
//! a mod into the game itself.
//!
//! The prelude grows alongside the Oxeon standard library so that both sides
//! always expose the same names.

pub mod prelude {
    pub use bevy_app::prelude::*;
    pub use bevy_ecs::prelude::*;
    pub use bevy_reflect::prelude::*;
}
