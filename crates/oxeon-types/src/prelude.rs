//! Declarations every mod is compiled with, after its own source (so the
//! mod's spans don't move). The language server analyzes files with them
//! too, so editors know these types.
//!
//! The library is Oxeon source in `library/`: `core` (the built-in types,
//! numbers, iterators, conversions), `alloc` (text), `std` (collections,
//! formatting, `rand`) and `bevy` (Bevy's types and math). The `*.gen.ox`
//! files are generated (see `generate.rs`).

#[cfg(test)]
mod generate;

/// The language's built-in types and the methods of the primitive types,
/// compiled with every mod (after its own source, so the mod's spans are
/// unchanged).
pub fn core_prelude() -> &'static str {
    concat!(
        "#[oxeon_library]\npub mod __oxeon_lib {\n",
        include_str!("../library/core/types.ox"),
        include_str!("../library/core/num.gen.ox"),
        include_str!("../library/core/wide.ox"),
        include_str!("../library/core/libm.ox"),
        include_str!("../library/core/libm_f32.gen.ox"),
        include_str!("../library/std/rand.gen.ox"),
        include_str!("../library/core/iter.ox"),
        include_str!("../library/core/iter_num.gen.ox"),
        include_str!("../library/alloc/text.ox"),
        include_str!("../library/alloc/text_impls.gen.ox"),
        include_str!("../library/alloc/unicode.gen.ox"),
        include_str!("../library/core/convert.ox"),
        include_str!("../library/core/convert_num.gen.ox"),
        include_str!("../library/std/std.ox"),
        include_str!("../library/std/atomic.gen.ox"),
        "}\n",
    )
}

/// The Bevy declarations mods are compiled with: Bevy's types that every
/// game provides to mods (the clock, entities and commands), and Bevy's
/// math types (`Vec2`, `Vec3`, `Vec4`, `Quat`) with glam's methods and
/// operators.
pub fn bevy_prelude() -> &'static str {
    concat!(
        include_str!("../library/bevy/types.ox"),
        include_str!("../library/bevy/math.gen.ox"),
        include_str!("../library/bevy/quat.ox"),
    )
}

/// The methods mods get on the game's `Transform`, when the game exposes
/// it: in the bindings the game generates, and in those editors generate
/// from the game's source.
pub const TRANSFORM_METHODS: &str = include_str!("../library/bevy/transform.ox");
