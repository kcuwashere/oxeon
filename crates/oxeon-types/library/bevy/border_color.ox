impl BorderColor {
    /// No color on any side.
    pub const DEFAULT: BorderColor =
        BorderColor { top: Color::NONE, right: Color::NONE, bottom: Color::NONE, left: Color::NONE };
    /// The same color on every side.
    pub fn all(color: impl Into<Color>) -> BorderColor {
        let color = color.into();
        BorderColor { top: color, right: color, bottom: color, left: color }
    }
    /// Sets every side's color.
    pub fn set_all(&mut self, color: impl Into<Color>) -> &mut BorderColor {
        let color: Color = color.into();
        self.top = color;
        self.bottom = color;
        self.left = color;
        self.right = color;
        self
    }
}

impl<T: Into<Color>> From<T> for BorderColor {
    fn from(color: T) -> BorderColor { BorderColor::all(color.into()) }
}
