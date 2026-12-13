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

/// The `editor` library editor plugins (packages with `[editor]`) are
/// built with, a crate of its own named `editor`: the JSON value,
/// `editor::call` and the typed calls (docs/editor/API.md).
pub const EDITOR_LIBRARY: &str = include_str!("../library/editor/editor.ox");

/// The `editor` library's re-exports of the editor app's own names (its
/// `Theme` and events), which only the app's bindings define: appended to
/// [`EDITOR_LIBRARY`] when the app builds a plugin.
pub const EDITOR_APP_NAMES: &str = include_str!("../library/editor/app.ox");

/// The methods mods get on the game's `Transform`, when the game exposes
/// it: in the bindings the game generates, and in those editors generate
/// from the game's source.
pub const TRANSFORM_METHODS: &str = include_str!("../library/bevy/transform.ox");

/// Bevy's constructors and methods for its built-ins, when the game
/// exposes them (`OxeonAppExt::expose_bevy_to_mods`): `Color`'s and its
/// color spaces' (`Color::srgb`, `Srgba::RED`, `Alpha`), `Sprite`'s
/// (`Sprite::from_color`) and its enums' defaults, `Text2d`'s and
/// `TextColor`'s.
pub mod bevy_builtins {
    /// `Color` and its color spaces.
    pub const COLOR: &str = include_str!("../library/bevy/color.ox");
    /// `Sprite`, and the defaults of the enums its fields use.
    pub const SPRITE: &str = include_str!("../library/bevy/sprite.ox");
    /// `Text2d`.
    pub const TEXT2D: &str = include_str!("../library/bevy/text2d.ox");
    /// `TextColor`.
    pub const TEXT_COLOR: &str = include_str!("../library/bevy/text_color.ox");
    /// Bevy UI's `Val`, and its functions (`px`, `percent`, ...).
    pub const VAL: &str = include_str!("../library/bevy/val.ox");
    /// Bevy UI's `UiRect`.
    pub const UI_RECT: &str = include_str!("../library/bevy/ui_rect.ox");
    /// Bevy UI's `CornerRadius`.
    pub const CORNER_RADIUS: &str = include_str!("../library/bevy/corner_radius.ox");
    /// Bevy UI's `BorderRadius`.
    pub const BORDER_RADIUS: &str = include_str!("../library/bevy/border_radius.ox");
    /// Bevy UI's `BackgroundColor`.
    pub const BACKGROUND_COLOR: &str = include_str!("../library/bevy/background_color.ox");
    /// Bevy UI's `BorderColor`.
    pub const BORDER_COLOR: &str = include_str!("../library/bevy/border_color.ox");
    /// Bevy UI's `Text`.
    pub const TEXT: &str = include_str!("../library/bevy/text.ox");
    /// `ChildOf`, which puts an entity under another (UI nodes in panels).
    pub const CHILD_OF: &str = include_str!("../library/bevy/child_of.ox");
    /// `TextFont`'s constructors.
    pub const TEXT_FONT: &str = include_str!("../library/bevy/text_font.ox");
    /// `FontSource`'s constructors, default and conversions, and
    /// `GenericFontFamily`'s default.
    pub const FONT_SOURCE: &str = include_str!("../library/bevy/font_source.ox");
    /// Bevy UI's `ImageNode`.
    pub const IMAGE_NODE: &str = include_str!("../library/bevy/image_node.ox");
    /// `FontSize`'s and `FontWeight`'s defaults, conversions and constants.
    pub const FONT_SIZE: &str = include_str!("../library/bevy/font_size.ox");
    /// Every built-in's declaration as a game that calls
    /// `expose_bevy_to_mods` gives them, for editors and `oxeon check`,
    /// which don't run the game. The `oxeon` crate's tests generate it from
    /// Bevy's types (`scripts/gen-library.sh` rewrites it).
    pub const DECLARATIONS: &str = include_str!("../library/bevy/builtins.gen.ox");
    /// The components `expose_bevy_to_mods` exposes, by name.
    pub const COMPONENTS: &[&str] = &[
        "Transform",
        "Sprite",
        "Camera2d",
        "Text2d",
        "TextColor",
        "Node",
        "Text",
        "BackgroundColor",
        "BorderColor",
        "ChildOf",
        "Children",
        "TextFont",
        "ImageNode",
    ];
}
