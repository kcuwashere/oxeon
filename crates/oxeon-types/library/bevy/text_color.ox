impl TextColor {
    /// Black text.
    pub const BLACK: TextColor = TextColor(Color::BLACK);
    /// White text.
    pub const WHITE: TextColor = TextColor(Color::WHITE);
}

impl Default for TextColor {
    /// White, as Bevy's `Default` gives.
    fn default() -> TextColor { TextColor::WHITE }
}

impl<T: Into<Color>> From<T> for TextColor {
    fn from(color: T) -> TextColor { TextColor(color.into()) }
}

impl std::ops::Deref for TextColor {
    type Target = Color;
    fn deref(&self) -> &Color { &self.0 }
}

impl std::ops::DerefMut for TextColor {
    fn deref_mut(&mut self) -> &mut Color { &mut self.0 }
}
