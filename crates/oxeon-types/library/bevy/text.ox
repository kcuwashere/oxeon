impl Text {
    /// A UI node's text (the node is laid out by its `Node`).
    pub fn new<S: Into<String>>(text: S) -> Text { Text(text.into()) }
}

impl From<&str> for Text {
    fn from(value: &str) -> Text { Text(String::from(value)) }
}

impl From<String> for Text {
    fn from(value: String) -> Text { Text(value) }
}

impl std::ops::Deref for Text {
    type Target = String;
    fn deref(&self) -> &String { &self.0 }
}

impl std::ops::DerefMut for Text {
    fn deref_mut(&mut self) -> &mut String { &mut self.0 }
}
