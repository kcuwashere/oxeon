//! A light theme: the editor's colours for daylight, every panel at once
//! (docs/editor/API.md, "Theme").
//!
//! An example plugin, written against the API every plugin gets, to copy
//! and change. It shows what a theme plugin does:
//!
//! - it defines its theme with `theme.define`, from a system (a call from
//!   `plugin` is `unavailable`), once, at `Startup`; the name `light` is
//!   put in the plugin's namespace, so the theme is `light_theme.light`
//!   (a copy in a package of another name gets that name instead);
//! - it gives a value to every token (one missing is refused): colours as
//!   `#rrggbb`, four spacing steps, three font sizes and a line height;
//! - the editor checks contrast as it defines the theme, and refuses one
//!   with `low_contrast`, naming the pair: then the plugin says why and
//!   leaves the theme as it was, so a mistake in a copy never makes the
//!   editor unreadable;
//! - it chooses its theme with `theme.set`. The user goes back with
//!   `:theme core.default`, and back again with `:theme light_theme.light`.
//!
//! Panels follow on their own: they read `Res<editor::Theme>` and restyle on
//! `core.theme_changed`, and the core's frame does the same.
//!
//! It needs no grant.

use bevy::prelude::*;

/// The theme's name, in the plugin's namespace: `light_theme.light`.
const NAME: &str = "light";
/// The full name, as `theme.set` and `:theme` take it.
const FULL_NAME: &str = "light_theme.light";

/// The tokens. Every text pair the editor checks is at least 7:1, as in
/// `core.default` (the rule is 4.5:1): `text` on `surface` 16.7:1,
/// `text_muted` 7.9:1, `accent` 7.8:1, `warning` 8.0:1, `error` 7.8:1, `text`
/// on `surface_raised` 14.6:1 and on `selection` 12.6:1. `border` is 3.3:1
/// on `surface`, enough to see an edge.
///
/// The sizes are `core.default`'s: dense, in logical pixels.
const TOKENS: &str = r##"{
    "surface": "#fafafa",
    "surface_raised": "#ebebeb",
    "text": "#1a1a1a",
    "text_muted": "#4f4f4f",
    "accent": "#0a4f99",
    "selection": "#c8ddf7",
    "warning": "#6e4500",
    "error": "#a3001b",
    "border": "#8a8a8a",
    "space": [2.0, 4.0, 8.0, 16.0],
    "font_size_small": 12.0,
    "font_size": 14.0,
    "font_size_large": 18.0,
    "line_height": 1.4
}"##;

fn define_and_choose() {
    let tokens = match editor::json::parse(TOKENS) {
        Ok(tokens) => tokens,
        Err(e) => {
            warn!("light theme: the tokens aren't JSON: {}", e);
            return;
        }
    };
    if let Err(e) = editor::theme::define(NAME, tokens) {
        // `low_contrast` names the pair and its ratio; `bad_argument` a
        // colour or size; `bad_call` a token missing or extra.
        warn!("light theme: not defined: {}: {}", e.code, e.message);
        return;
    }
    if let Err(e) = editor::theme::set(FULL_NAME) {
        warn!("light theme: not chosen: {}: {}", e.code, e.message);
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, define_and_choose);
}
