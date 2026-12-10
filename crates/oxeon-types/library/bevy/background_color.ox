impl BackgroundColor {
    /// No color: transparent.
    pub const DEFAULT: BackgroundColor = BackgroundColor(Color::NONE);
}

impl<T: Into<Color>> From<T> for BackgroundColor {
    fn from(color: T) -> BackgroundColor { BackgroundColor(color.into()) }
}

impl std::ops::Deref for BackgroundColor {
    type Target = Color;
    fn deref(&self) -> &Color { &self.0 }
}

impl std::ops::DerefMut for BackgroundColor {
    fn deref_mut(&mut self) -> &mut Color { &mut self.0 }
}
