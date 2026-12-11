impl Default for FontSize {
    /// 20 pixels, as Bevy's `Default` gives.
    fn default() -> FontSize { FontSize::Px(20.0) }
}

impl From<f32> for FontSize {
    /// That many pixels.
    fn from(value: f32) -> FontSize { FontSize::Px(value) }
}

impl PartialEq for FontSize {
    /// The same unit and number.
    fn eq(&self, other: &FontSize) -> bool {
        match (*self, *other) {
            (FontSize::Px(l), FontSize::Px(r))
            | (FontSize::Vw(l), FontSize::Vw(r))
            | (FontSize::Vh(l), FontSize::Vh(r))
            | (FontSize::VMin(l), FontSize::VMin(r))
            | (FontSize::VMax(l), FontSize::VMax(r))
            | (FontSize::Rem(l), FontSize::Rem(r)) => l == r,
            _ => false,
        }
    }
}

impl std::ops::Mul<f32> for FontSize {
    type Output = FontSize;
    /// The same unit, times `rhs`.
    fn mul(self, rhs: f32) -> FontSize {
        match self {
            FontSize::Px(v) => FontSize::Px(v * rhs),
            FontSize::Vw(v) => FontSize::Vw(v * rhs),
            FontSize::Vh(v) => FontSize::Vh(v * rhs),
            FontSize::VMin(v) => FontSize::VMin(v * rhs),
            FontSize::VMax(v) => FontSize::VMax(v * rhs),
            FontSize::Rem(v) => FontSize::Rem(v * rhs),
        }
    }
}

impl FontWeight {
    /// Weight 100.
    pub const THIN: FontWeight = FontWeight(100);
    /// Weight 200.
    pub const EXTRA_LIGHT: FontWeight = FontWeight(200);
    /// Weight 300.
    pub const LIGHT: FontWeight = FontWeight(300);
    /// Weight 400.
    pub const NORMAL: FontWeight = FontWeight(400);
    /// Weight 500.
    pub const MEDIUM: FontWeight = FontWeight(500);
    /// Weight 600.
    pub const SEMIBOLD: FontWeight = FontWeight(600);
    /// Weight 700.
    pub const BOLD: FontWeight = FontWeight(700);
    /// Weight 800.
    pub const EXTRA_BOLD: FontWeight = FontWeight(800);
    /// Weight 900.
    pub const BLACK: FontWeight = FontWeight(900);
    /// Weight 950.
    pub const EXTRA_BLACK: FontWeight = FontWeight(950);
    /// The default weight, `NORMAL`.
    pub const DEFAULT: FontWeight = FontWeight::NORMAL;
}

impl Default for FontWeight {
    /// `FontWeight::NORMAL`, as Bevy's `Default` gives.
    fn default() -> FontWeight { FontWeight::DEFAULT }
}
