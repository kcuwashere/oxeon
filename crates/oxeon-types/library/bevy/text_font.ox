impl TextFont {
    /// Bevy's default font, of this size.
    pub fn from_font_size<S: Into<FontSize>>(font_size: S) -> TextFont {
        TextFont::default().with_font_size(font_size)
    }
    /// Bevy's default font, of this weight.
    pub fn from_font_weight<W: Into<FontWeight>>(weight: W) -> TextFont {
        TextFont::default().with_font_weight(weight)
    }
    /// This font, the same size and weight.
    pub fn with_font(self, font: Handle<Font>) -> TextFont {
        let mut text = self;
        text.font = FontSource::Handle(font);
        text
    }
    /// The font of this family name, the same size and weight.
    pub fn with_family<S: Into<String>>(self, family: S) -> TextFont {
        let mut text = self;
        text.font = FontSource::Family(family.into());
        text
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

impl From<FontSource> for TextFont {
    /// This font, Bevy's default size and weight.
    fn from(font: FontSource) -> TextFont { TextFont { font, ..Default::default() } }
}

impl From<Handle<Font>> for TextFont {
    /// This font, Bevy's default size and weight.
    fn from(font: Handle<Font>) -> TextFont { TextFont::from(FontSource::Handle(font)) }
}

impl From<&Handle<Font>> for TextFont {
    /// This font, Bevy's default size and weight.
    fn from(font: &Handle<Font>) -> TextFont { TextFont::from(FontSource::Handle(font.clone())) }
}

impl From<&str> for TextFont {
    /// The first font found of a CSS font-family list.
    fn from(families: &str) -> TextFont { TextFont::from(FontSource::from(families)) }
}

impl From<GenericFontFamily> for TextFont {
    /// A font of this generic family.
    fn from(generic: GenericFontFamily) -> TextFont { TextFont::from(FontSource::Generic(generic)) }
}
