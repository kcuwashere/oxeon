impl Text2d {
    /// Text drawn in the world, at the entity's `Transform`.
    pub fn new<S: Into<String>>(text: S) -> Text2d { Text2d(text.into()) }
}

impl std::ops::Deref for Text2d {
    type Target = String;
    fn deref(&self) -> &String { &self.0 }
}

impl std::ops::DerefMut for Text2d {
    fn deref_mut(&mut self) -> &mut String { &mut self.0 }
}
