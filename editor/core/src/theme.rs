//! The theme's calls (`docs/editor/API.md`, "Theme"): themes are named
//! sets of tokens, each checked for contrast when it's defined; one is the
//! current theme. The core keeps them as text (`#rrggbb`); the editor's app
//! gives the current one to plugins as a Bevy resource, `editor::Theme`
//! ([`Editor::theme_generation`] says when to read it again).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{ApiError, Editor, Event, grants, line, to_json};

/// A theme's values: colours as `#rrggbb`, sizes in logical pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tokens {
    /// A panel's background.
    pub surface: String,
    /// The title rows' and the command line's background.
    pub surface_raised: String,
    pub text: String,
    pub text_muted: String,
    pub accent: String,
    /// The background of what is selected.
    pub selection: String,
    pub warning: String,
    pub error: String,
    pub border: String,
    /// Four spacing steps, smallest first.
    pub space: [f32; 4],
    pub font_size_small: f32,
    pub font_size: f32,
    pub font_size_large: f32,
    /// A multiple of the font size.
    pub line_height: f32,
}

/// A theme: `namespace.name` and its tokens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Theme {
    pub name: String,
    pub tokens: Tokens,
}

/// The core's theme, the editor's with nothing installed: dark, high
/// contrast (`text` on `surface` 15:1, every checked pair at least 7:1).
pub const DEFAULT_THEME: &str = "core.default";

/// The least contrast a checked pair may have (WCAG's ratio, AA for body
/// text).
pub const MIN_CONTRAST: f64 = 4.5;

/// The longest name a theme may have (`namespace.name`), in bytes.
pub const MAX_THEME_NAME: usize = 64;

/// The largest size a token takes, in logical pixels: no theme can make the
/// editor's layout unusable.
pub const MAX_SIZE: f32 = 1000.0;

/// The largest `line_height`, a multiple of the font size.
pub const MAX_LINE_HEIGHT: f32 = 10.0;

/// The most themes a plugin may define (the user's aren't limited).
pub const MAX_THEMES: usize = 16;

/// The pairs `theme.define` checks, foreground first.
pub const CONTRAST_PAIRS: [(&str, &str); 7] = [
    ("text", "surface"),
    ("text_muted", "surface"),
    ("accent", "surface"),
    ("warning", "surface"),
    ("error", "surface"),
    ("text", "surface_raised"),
    ("text", "selection"),
];

impl Tokens {
    /// `core.default`'s.
    pub fn default_dark() -> Tokens {
        let c = |s: &str| s.to_owned();
        Tokens {
            surface: c("#181818"),
            surface_raised: c("#262626"),
            text: c("#ececec"),
            text_muted: c("#b0b0b0"),
            accent: c("#6cb6ff"),
            selection: c("#264f78"),
            warning: c("#e5c07b"),
            error: c("#ff8a80"),
            border: c("#4a4a4a"),
            space: [2.0, 4.0, 8.0, 16.0],
            font_size_small: 12.0,
            font_size: 14.0,
            font_size_large: 18.0,
            line_height: 1.4,
        }
    }

    /// The colour token `name`.
    pub fn color(&self, name: &str) -> Option<&str> {
        Some(match name {
            "surface" => &self.surface,
            "surface_raised" => &self.surface_raised,
            "text" => &self.text,
            "text_muted" => &self.text_muted,
            "accent" => &self.accent,
            "selection" => &self.selection,
            "warning" => &self.warning,
            "error" => &self.error,
            "border" => &self.border,
            _ => return None,
        })
    }

    fn colors_mut(&mut self) -> [(&'static str, &mut String); 9] {
        [
            ("surface", &mut self.surface),
            ("surface_raised", &mut self.surface_raised),
            ("text", &mut self.text),
            ("text_muted", &mut self.text_muted),
            ("accent", &mut self.accent),
            ("selection", &mut self.selection),
            ("warning", &mut self.warning),
            ("error", &mut self.error),
            ("border", &mut self.border),
        ]
    }

    /// `bad_argument` for a colour that isn't `#rrggbb` or a size that
    /// isn't positive or is past [`MAX_SIZE`] ([`MAX_LINE_HEIGHT`]); `low_contrast` for a checked pair below
    /// [`MIN_CONTRAST`]. Colours come back lowercase.
    fn check(&mut self) -> Result<(), ApiError> {
        for (name, value) in self.colors_mut() {
            if parse_color(value).is_none() {
                return Err(ApiError::new(
                    "bad_argument",
                    format!("the token `{name}` is `{value}`, not a colour `#rrggbb`"),
                ));
            }
            *value = value.to_ascii_lowercase();
        }
        let sizes = self
            .space
            .iter()
            .enumerate()
            .map(|(i, &v)| (format!("space[{i}]"), v))
            .chain([
                ("font_size_small".to_owned(), self.font_size_small),
                ("font_size".to_owned(), self.font_size),
                ("font_size_large".to_owned(), self.font_size_large),
            ])
            .map(|(name, value)| (name, value, MAX_SIZE))
            .chain([("line_height".to_owned(), self.line_height, MAX_LINE_HEIGHT)]);
        for (name, value, max) in sizes {
            if !(value.is_finite() && value > 0.0 && value <= max) {
                return Err(ApiError::new(
                    "bad_argument",
                    format!(
                        "the token `{name}` is {value}: a size is a positive number, at most {max}"
                    ),
                ));
            }
        }
        for (front, back) in CONTRAST_PAIRS {
            let color = |n| parse_color(self.color(n).expect("a token")).expect("checked");
            let ratio = contrast(color(front), color(back));
            if ratio < MIN_CONTRAST {
                return Err(ApiError::new(
                    "low_contrast",
                    format!(
                        "`{front}` against `{back}` has a contrast of {:.2}:1, under {MIN_CONTRAST}:1 (WCAG's ratio)",
                        // Rounded down, so a refused ratio never shows as 4.50.
                        (ratio * 100.0).floor() / 100.0
                    ),
                ));
            }
        }
        Ok(())
    }
}

/// `#rrggbb` (either case) as its three channels.
pub fn parse_color(text: &str) -> Option<[u8; 3]> {
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some([channel(0)?, channel(2)?, channel(4)?])
}

/// WCAG 2's relative luminance of an sRGB colour, 0 (black) to 1 (white).
pub fn luminance([r, g, b]: [u8; 3]) -> f64 {
    let linear = |c: u8| {
        let c = f64::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

/// WCAG 2's contrast ratio of two colours, 1 to 21, in either order.
pub fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The themes, and which is current.
pub(crate) struct Themes {
    /// By name, with their definer (`None`: the core's or the user's).
    themes: BTreeMap<String, Entry>,
    current: String,
    /// Counts changes to the current theme (set, or redefined).
    generation: u64,
}

struct Entry {
    theme: Theme,
    /// The plugin's name; `None`: the core's (`core.default`) or the
    /// user's.
    owner: Option<String>,
}

impl Default for Themes {
    fn default() -> Self {
        let theme = Theme {
            name: DEFAULT_THEME.to_owned(),
            tokens: Tokens::default_dark(),
        };
        Themes {
            themes: BTreeMap::from([(theme.name.clone(), Entry { theme, owner: None })]),
            current: DEFAULT_THEME.to_owned(),
            generation: 0,
        }
    }
}

impl Editor {
    /// The current theme (`theme.get`).
    pub fn theme(&self) -> &Theme {
        &self.themes.themes[&self.themes.current].theme
    }

    /// The themes' names, sorted (`theme.list`).
    pub fn themes(&self) -> Vec<String> {
        self.themes.themes.keys().cloned().collect()
    }

    /// Grows each time the current theme changes, chosen or redefined: the
    /// app reads [`Editor::theme`] again when it has.
    pub fn theme_generation(&self) -> u64 {
        self.themes.generation
    }

    /// `name` in the caller's namespace (a name alone is put in it):
    /// `bad_name` outside it, or not `namespace.name`. The user may name
    /// any but the core's.
    fn theme_name(&self, name: &str) -> Result<String, ApiError> {
        let plugin = self.callers.last().map(|p| p.name().to_owned());
        let name = match &plugin {
            Some(plugin) if !name.contains('.') => {
                format!("{}.{name}", grants::namespace(plugin))
            }
            _ => name.to_owned(),
        };
        if name.len() > MAX_THEME_NAME {
            return Err(ApiError::new(
                "bad_name",
                format!(
                    "a theme's name takes at most {MAX_THEME_NAME} bytes, and this one {}",
                    name.len()
                ),
            ));
        }
        if !line::valid_name(&name) {
            return Err(ApiError::new(
                "bad_name",
                format!("`{name}` isn't `namespace.name` (lowercase letters, digits and `_`)"),
            ));
        }
        let (given, _) = name.split_once('.').expect("valid");
        if let Some(plugin) = plugin {
            let namespace = grants::namespace(&plugin);
            if given != namespace || namespace == "core" {
                return Err(ApiError::new(
                    "bad_name",
                    format!(
                        "plugin `{plugin}` names its themes in its own namespace, `{namespace}.`, never another's or `core.`: `{name}` isn't in it"
                    ),
                ));
            }
        }
        Ok(name)
    }

    /// `theme.define`: checks `tokens` and keeps them as `name`, replacing
    /// the caller's own theme of that name.
    pub fn define_theme(&mut self, name: &str, mut tokens: Tokens) -> Result<(), ApiError> {
        let name = self.theme_name(name)?;
        let owner = self.callers.last().map(|p| p.name().to_owned());
        if let Some(entry) = self.themes.themes.get(&name)
            && (entry.owner != owner || name == DEFAULT_THEME)
        {
            return Err(ApiError::new(
                "taken",
                format!(
                    "the theme `{name}` is {}",
                    match &entry.owner {
                        Some(o) => format!("plugin `{o}`'s"),
                        None if name == DEFAULT_THEME => "the core's".to_owned(),
                        None => "the user's".to_owned(),
                    }
                ),
            ));
        }
        if let Some(plugin) = &owner
            && !self.themes.themes.contains_key(&name)
            && self
                .themes
                .themes
                .values()
                .filter(|e| e.owner.as_ref() == Some(plugin))
                .count()
                >= MAX_THEMES
        {
            return Err(ApiError::new(
                "too_many_themes",
                format!("plugin `{plugin}` has defined {MAX_THEMES} themes, the most it may"),
            ));
        }
        tokens.check()?;
        if self.themes.current == name {
            self.not_in_event("`theme.define` of the current theme")?;
            self.themes.generation += 1;
            self.events.push(Event::ThemeChanged);
        }
        self.themes.themes.insert(
            name.clone(),
            Entry {
                theme: Theme { name, tokens },
                owner,
            },
        );
        Ok(())
    }

    /// `theme.set` and `core.theme`: `name` becomes the current theme.
    pub fn set_theme(&mut self, name: &str) -> Result<&Theme, ApiError> {
        if !self.themes.themes.contains_key(name) {
            return Err(ApiError::new(
                "no_theme",
                format!(
                    "there's no theme `{name}`; there are {}",
                    self.themes
                        .themes
                        .keys()
                        .map(|n| format!("`{n}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        }
        if self.themes.current != name {
            self.not_in_event("`theme.set`")?;
            name.clone_into(&mut self.themes.current);
            self.themes.generation += 1;
            self.events.push(Event::ThemeChanged);
        }
        Ok(self.theme())
    }

    /// The `core.theme` command.
    pub(crate) fn theme_command(&mut self, name: &str) -> Result<Value, ApiError> {
        Ok(to_json(self.set_theme(name)?))
    }
}
