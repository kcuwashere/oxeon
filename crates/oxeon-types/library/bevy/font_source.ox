impl FontSource {
    /// The font of this family name.
    pub fn family<S: Into<String>>(family: S) -> FontSource { FontSource::Family(family.into()) }
    /// The first font found of a CSS font-family list (`"Arial, sans-serif"`).
    pub fn families<S: Into<String>>(source: S) -> FontSource { FontSource::Families(source.into()) }
    /// An ordered list of font sources.
    pub fn list<I: IntoIterator<Item = F>, F: Into<FontSource>>(list: I) -> FontSource {
        FontSource::List(list.into_iter().map(|f| f.into()).collect())
    }
}

impl Default for FontSource {
    /// Bevy's default font.
    fn default() -> FontSource { FontSource::Handle(Handle::default()) }
}

impl From<Handle<Font>> for FontSource {
    /// This font.
    fn from(handle: Handle<Font>) -> FontSource { FontSource::Handle(handle) }
}

impl From<&Handle<Font>> for FontSource {
    /// This font.
    fn from(handle: &Handle<Font>) -> FontSource { FontSource::Handle(handle.clone()) }
}

impl From<&str> for FontSource {
    /// The first font found of a CSS font-family list.
    fn from(families: &str) -> FontSource { FontSource::Families(String::from(families)) }
}

impl From<GenericFontFamily> for FontSource {
    /// A font of this generic family.
    fn from(generic: GenericFontFamily) -> FontSource { FontSource::Generic(generic) }
}

impl Default for GenericFontFamily {
    /// Serif, as Bevy's `Default` gives.
    fn default() -> GenericFontFamily { GenericFontFamily::Serif }
}
