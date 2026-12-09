impl Color {
    /// Linear white (Bevy's `Color::WHITE` is `LinearRgba`).
    pub const WHITE: Color = Color::LinearRgba(LinearRgba { red: 1.0, green: 1.0, blue: 1.0, alpha: 1.0 });
    /// Linear black.
    pub const BLACK: Color = Color::LinearRgba(LinearRgba { red: 0.0, green: 0.0, blue: 0.0, alpha: 1.0 });
    /// Fully transparent.
    pub const NONE: Color = Color::LinearRgba(LinearRgba { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.0 });
    /// An sRGB color, each part from 0.0 to 1.0.
    pub const fn srgb(red: f32, green: f32, blue: f32) -> Color { Color::Srgba(Srgba { red, green, blue, alpha: 1.0 }) }
    /// An sRGB color with an alpha.
    pub const fn srgba(red: f32, green: f32, blue: f32, alpha: f32) -> Color { Color::Srgba(Srgba { red, green, blue, alpha }) }
    /// An sRGB color from `[red, green, blue]`.
    pub const fn srgb_from_array(array: [f32; 3]) -> Color { Color::Srgba(Srgba { red: array[0], green: array[1], blue: array[2], alpha: 1.0 }) }
    /// An sRGB color, each part from 0 to 255.
    pub const fn srgb_u8(red: u8, green: u8, blue: u8) -> Color {
        Color::Srgba(Srgba { red: red as f32 / 255.0, green: green as f32 / 255.0, blue: blue as f32 / 255.0, alpha: 1.0 })
    }
    /// An sRGB color with an alpha, each part from 0 to 255.
    pub const fn srgba_u8(red: u8, green: u8, blue: u8, alpha: u8) -> Color {
        Color::Srgba(Srgba { red: red as f32 / 255.0, green: green as f32 / 255.0, blue: blue as f32 / 255.0, alpha: alpha as f32 / 255.0 })
    }
    /// A linear RGB color.
    pub const fn linear_rgb(red: f32, green: f32, blue: f32) -> Color { Color::LinearRgba(LinearRgba { red, green, blue, alpha: 1.0 }) }
    /// A linear RGB color with an alpha.
    pub const fn linear_rgba(red: f32, green: f32, blue: f32, alpha: f32) -> Color { Color::LinearRgba(LinearRgba { red, green, blue, alpha }) }
    /// An HSL color (`hue` in degrees, 0.0 to 360.0).
    pub const fn hsl(hue: f32, saturation: f32, lightness: f32) -> Color { Color::Hsla(Hsla { hue, saturation, lightness, alpha: 1.0 }) }
    /// An HSL color with an alpha.
    pub const fn hsla(hue: f32, saturation: f32, lightness: f32, alpha: f32) -> Color { Color::Hsla(Hsla { hue, saturation, lightness, alpha }) }
    /// An HSV color (`hue` in degrees).
    pub const fn hsv(hue: f32, saturation: f32, value: f32) -> Color { Color::Hsva(Hsva { hue, saturation, value, alpha: 1.0 }) }
    /// An HSV color with an alpha.
    pub const fn hsva(hue: f32, saturation: f32, value: f32, alpha: f32) -> Color { Color::Hsva(Hsva { hue, saturation, value, alpha }) }
    /// An HWB color (`hue` in degrees).
    pub const fn hwb(hue: f32, whiteness: f32, blackness: f32) -> Color { Color::Hwba(Hwba { hue, whiteness, blackness, alpha: 1.0 }) }
    /// An HWB color with an alpha.
    pub const fn hwba(hue: f32, whiteness: f32, blackness: f32, alpha: f32) -> Color { Color::Hwba(Hwba { hue, whiteness, blackness, alpha }) }
    /// A CIE L*a*b* color.
    pub const fn lab(lightness: f32, a: f32, b: f32) -> Color { Color::Laba(Laba { lightness, a, b, alpha: 1.0 }) }
    /// A CIE L*a*b* color with an alpha.
    pub const fn laba(lightness: f32, a: f32, b: f32, alpha: f32) -> Color { Color::Laba(Laba { lightness, a, b, alpha }) }
    /// A CIE LCH color.
    pub const fn lch(lightness: f32, chroma: f32, hue: f32) -> Color { Color::Lcha(Lcha { lightness, chroma, hue, alpha: 1.0 }) }
    /// A CIE LCH color with an alpha.
    pub const fn lcha(lightness: f32, chroma: f32, hue: f32, alpha: f32) -> Color { Color::Lcha(Lcha { lightness, chroma, hue, alpha }) }
    /// An Oklab color.
    pub const fn oklab(lightness: f32, a: f32, b: f32) -> Color { Color::Oklaba(Oklaba { lightness, a, b, alpha: 1.0 }) }
    /// An Oklab color with an alpha.
    pub const fn oklaba(lightness: f32, a: f32, b: f32, alpha: f32) -> Color { Color::Oklaba(Oklaba { lightness, a, b, alpha }) }
    /// An Oklch color.
    pub const fn oklch(lightness: f32, chroma: f32, hue: f32) -> Color { Color::Oklcha(Oklcha { lightness, chroma, hue, alpha: 1.0 }) }
    /// An Oklch color with an alpha.
    pub const fn oklcha(lightness: f32, chroma: f32, hue: f32, alpha: f32) -> Color { Color::Oklcha(Oklcha { lightness, chroma, hue, alpha }) }
    /// A CIE 1931 XYZ color.
    pub const fn xyz(x: f32, y: f32, z: f32) -> Color { Color::Xyza(Xyza { x, y, z, alpha: 1.0 }) }
    /// A CIE 1931 XYZ color with an alpha.
    pub const fn xyza(x: f32, y: f32, z: f32, alpha: f32) -> Color { Color::Xyza(Xyza { x, y, z, alpha }) }
    /// An Okhsl color.
    pub const fn okhsl(hue: f32, saturation: f32, lightness: f32) -> Color { Color::Okhsla(Okhsla { hue, saturation, lightness, alpha: 1.0 }) }
    /// An Okhsl color with an alpha.
    pub const fn okhsla(hue: f32, saturation: f32, lightness: f32, alpha: f32) -> Color { Color::Okhsla(Okhsla { hue, saturation, lightness, alpha }) }
    /// An Okhsv color.
    pub const fn okhsv(hue: f32, saturation: f32, value: f32) -> Color { Color::Okhsva(Okhsva { hue, saturation, value, alpha: 1.0 }) }
    /// An Okhsv color with an alpha.
    pub const fn okhsva(hue: f32, saturation: f32, value: f32, alpha: f32) -> Color { Color::Okhsva(Okhsva { hue, saturation, value, alpha }) }
    /// An Okhwb color.
    pub const fn okhwb(hue: f32, whiteness: f32, blackness: f32) -> Color { Color::Okhwba(Okhwba { hue, whiteness, blackness, alpha: 1.0 }) }
    /// An Okhwb color with an alpha.
    pub const fn okhwba(hue: f32, whiteness: f32, blackness: f32, alpha: f32) -> Color { Color::Okhwba(Okhwba { hue, whiteness, blackness, alpha }) }
}

impl Default for Color {
    /// `Color::WHITE`, as Bevy's `Default` gives.
    fn default() -> Color { Color::WHITE }
}

impl Srgba {
    /// Black.
    pub const BLACK: Srgba = Srgba { red: 0.0, green: 0.0, blue: 0.0, alpha: 1.0 };
    /// Fully transparent.
    pub const NONE: Srgba = Srgba { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.0 };
    /// White.
    pub const WHITE: Srgba = Srgba { red: 1.0, green: 1.0, blue: 1.0, alpha: 1.0 };
    /// Red.
    pub const RED: Srgba = Srgba { red: 1.0, green: 0.0, blue: 0.0, alpha: 1.0 };
    /// Green.
    pub const GREEN: Srgba = Srgba { red: 0.0, green: 1.0, blue: 0.0, alpha: 1.0 };
    /// Blue.
    pub const BLUE: Srgba = Srgba { red: 0.0, green: 0.0, blue: 1.0, alpha: 1.0 };
    /// An sRGB color with an alpha.
    pub const fn new(red: f32, green: f32, blue: f32, alpha: f32) -> Srgba { Srgba { red, green, blue, alpha } }
    /// An opaque sRGB color.
    pub const fn rgb(red: f32, green: f32, blue: f32) -> Srgba { Srgba { red, green, blue, alpha: 1.0 } }
    /// From parts from 0 to 255.
    pub fn rgb_u8(r: u8, g: u8, b: u8) -> Srgba { Srgba::rgba_u8(r, g, b, 255) }
    /// From parts from 0 to 255, with an alpha.
    pub fn rgba_u8(r: u8, g: u8, b: u8, a: u8) -> Srgba {
        Srgba { red: r as f32 / 255.0, green: g as f32 / 255.0, blue: b as f32 / 255.0, alpha: a as f32 / 255.0 }
    }
    /// The same, with another red.
    pub const fn with_red(self, red: f32) -> Srgba { Srgba { red, green: self.green, blue: self.blue, alpha: self.alpha } }
    /// The same, with another green.
    pub const fn with_green(self, green: f32) -> Srgba { Srgba { red: self.red, green, blue: self.blue, alpha: self.alpha } }
    /// The same, with another blue.
    pub const fn with_blue(self, blue: f32) -> Srgba { Srgba { red: self.red, green: self.green, blue, alpha: self.alpha } }
}

impl Default for Srgba {
    /// White, as Bevy's `Default` gives.
    fn default() -> Srgba { Srgba::WHITE }
}

impl LinearRgba {
    /// An opaque linear RGB color.
    pub const fn rgb(red: f32, green: f32, blue: f32) -> LinearRgba { LinearRgba { red, green, blue, alpha: 1.0 } }
    /// A linear RGB color with an alpha.
    pub const fn new(red: f32, green: f32, blue: f32, alpha: f32) -> LinearRgba { LinearRgba { red, green, blue, alpha } }
}

impl Hsla {
    /// An HSL color with an alpha.
    pub const fn new(hue: f32, saturation: f32, lightness: f32, alpha: f32) -> Hsla { Hsla { hue, saturation, lightness, alpha } }
    /// An opaque HSL color.
    pub const fn hsl(hue: f32, saturation: f32, lightness: f32) -> Hsla { Hsla { hue, saturation, lightness, alpha: 1.0 } }
}

impl Hsva {
    /// An HSV color with an alpha.
    pub const fn new(hue: f32, saturation: f32, value: f32, alpha: f32) -> Hsva { Hsva { hue, saturation, value, alpha } }
    /// An opaque HSV color.
    pub const fn hsv(hue: f32, saturation: f32, value: f32) -> Hsva { Hsva { hue, saturation, value, alpha: 1.0 } }
}

impl From<Srgba> for Color { fn from(c: Srgba) -> Color { Color::Srgba(c) } }
impl From<LinearRgba> for Color { fn from(c: LinearRgba) -> Color { Color::LinearRgba(c) } }
impl From<Hsla> for Color { fn from(c: Hsla) -> Color { Color::Hsla(c) } }
impl From<Hsva> for Color { fn from(c: Hsva) -> Color { Color::Hsva(c) } }
impl From<Hwba> for Color { fn from(c: Hwba) -> Color { Color::Hwba(c) } }
impl From<Laba> for Color { fn from(c: Laba) -> Color { Color::Laba(c) } }
impl From<Lcha> for Color { fn from(c: Lcha) -> Color { Color::Lcha(c) } }
impl From<Oklaba> for Color { fn from(c: Oklaba) -> Color { Color::Oklaba(c) } }
impl From<Oklcha> for Color { fn from(c: Oklcha) -> Color { Color::Oklcha(c) } }
impl From<Xyza> for Color { fn from(c: Xyza) -> Color { Color::Xyza(c) } }
impl From<Okhsla> for Color { fn from(c: Okhsla) -> Color { Color::Okhsla(c) } }
impl From<Okhsva> for Color { fn from(c: Okhsva) -> Color { Color::Okhsva(c) } }
impl From<Okhwba> for Color { fn from(c: Okhwba) -> Color { Color::Okhwba(c) } }

/// A color's alpha (Bevy's `Alpha`).
pub trait Alpha {
    /// The same color with another alpha.
    fn with_alpha(&self, alpha: f32) -> Self;
    /// Its alpha, from 0.0 (transparent) to 1.0 (opaque).
    fn alpha(&self) -> f32;
    /// Changes its alpha.
    fn set_alpha(&mut self, alpha: f32);
    /// Whether it's fully transparent.
    fn is_fully_transparent(&self) -> bool { self.alpha() == 0.0 }
    /// Whether it's fully opaque.
    fn is_fully_opaque(&self) -> bool { self.alpha() >= 1.0 }
}

impl Alpha for Color {
    fn with_alpha(&self, alpha: f32) -> Color {
        let mut c = *self;
        c.set_alpha(alpha);
        c
    }
    fn alpha(&self) -> f32 {
        match self {
            Color::Srgba(c) => c.alpha,
            Color::LinearRgba(c) => c.alpha,
            Color::Hsla(c) => c.alpha,
            Color::Hsva(c) => c.alpha,
            Color::Hwba(c) => c.alpha,
            Color::Laba(c) => c.alpha,
            Color::Lcha(c) => c.alpha,
            Color::Oklaba(c) => c.alpha,
            Color::Oklcha(c) => c.alpha,
            Color::Xyza(c) => c.alpha,
            Color::Okhsla(c) => c.alpha,
            Color::Okhsva(c) => c.alpha,
            Color::Okhwba(c) => c.alpha,
        }
    }
    fn set_alpha(&mut self, alpha: f32) {
        match self {
            Color::Srgba(c) => c.alpha = alpha,
            Color::LinearRgba(c) => c.alpha = alpha,
            Color::Hsla(c) => c.alpha = alpha,
            Color::Hsva(c) => c.alpha = alpha,
            Color::Hwba(c) => c.alpha = alpha,
            Color::Laba(c) => c.alpha = alpha,
            Color::Lcha(c) => c.alpha = alpha,
            Color::Oklaba(c) => c.alpha = alpha,
            Color::Oklcha(c) => c.alpha = alpha,
            Color::Xyza(c) => c.alpha = alpha,
            Color::Okhsla(c) => c.alpha = alpha,
            Color::Okhsva(c) => c.alpha = alpha,
            Color::Okhwba(c) => c.alpha = alpha,
        }
    }
}

impl Alpha for Srgba {
    fn with_alpha(&self, alpha: f32) -> Srgba { Srgba { alpha, ..*self } }
    fn alpha(&self) -> f32 { self.alpha }
    fn set_alpha(&mut self, alpha: f32) { self.alpha = alpha; }
}

impl Alpha for LinearRgba {
    fn with_alpha(&self, alpha: f32) -> LinearRgba { LinearRgba { alpha, ..*self } }
    fn alpha(&self) -> f32 { self.alpha }
    fn set_alpha(&mut self, alpha: f32) { self.alpha = alpha; }
}
