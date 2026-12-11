impl TextFont {
    /// Bevy's default font, of this size.
    pub fn from_font_size<S: Into<FontSize>>(font_size: S) -> TextFont {
        TextFont::default().with_font_size(font_size)
    }
    /// Bevy's default font, of this weight.
    pub fn from_font_weight<W: Into<FontWeight>>(weight: W) -> TextFont {
        TextFont::default().with_font_weight(weight)
    }
    /// The same font, of this size.
    pub fn with_font_size<S: Into<FontSize>>(self, font_size: S) -> TextFont {
        let mut font = self;
        font.font_size = font_size.into();
        font
    }
    /// The same font, of this weight.
    pub fn with_font_weight<W: Into<FontWeight>>(self, weight: W) -> TextFont {
        let mut font = self;
        font.weight = weight.into();
        font
    }
}
