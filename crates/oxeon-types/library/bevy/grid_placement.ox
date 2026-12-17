impl GridPlacement {
    /// Placed by the grid, one track long.
    pub const DEFAULT: GridPlacement = GridPlacement { start: None, span: Some(1), end: None };
    fn index(index: i16, which: &str) -> Option<i16> {
        if index == 0 {
            panic!("Invalid {} value of 0.: InvalidZeroIndex", which);
        }
        Some(index)
    }
    fn spans(span: u16) -> Option<u16> {
        if span == 0 {
            panic!("Invalid span value of 0.: InvalidZeroSpan");
        }
        Some(span)
    }
    /// Placed by the grid, one track long.
    pub fn auto() -> GridPlacement { GridPlacement::DEFAULT }
    /// Placed by the grid, `span` tracks long. Panics if `span` is zero.
    pub fn span(span: u16) -> GridPlacement {
        GridPlacement { start: None, end: None, span: GridPlacement::spans(span) }
    }
    /// From line `start` (negative: from the end), one track long. Panics if `start` is zero.
    pub fn start(start: i16) -> GridPlacement {
        GridPlacement { start: GridPlacement::index(start, "start"), span: Some(1), end: None }
    }
    /// Up to line `end`, one track long. Panics if `end` is zero.
    pub fn end(end: i16) -> GridPlacement {
        GridPlacement { start: None, span: Some(1), end: GridPlacement::index(end, "end") }
    }
    /// From line `start`, `span` tracks long.
    pub fn start_span(start: i16, span: u16) -> GridPlacement {
        GridPlacement { start: GridPlacement::index(start, "start"), end: None, span: GridPlacement::spans(span) }
    }
    /// From line `start` up to line `end`.
    pub fn start_end(start: i16, end: i16) -> GridPlacement {
        GridPlacement { start: GridPlacement::index(start, "start"), end: GridPlacement::index(end, "end"), span: None }
    }
    /// Up to line `end`, `span` tracks long.
    pub fn end_span(end: i16, span: u16) -> GridPlacement {
        GridPlacement { start: None, end: GridPlacement::index(end, "end"), span: GridPlacement::spans(span) }
    }
    /// The same, from line `start`.
    pub fn set_start(mut self, start: i16) -> GridPlacement {
        self.start = GridPlacement::index(start, "start");
        self
    }
    /// The same, up to line `end`.
    pub fn set_end(mut self, end: i16) -> GridPlacement {
        self.end = GridPlacement::index(end, "end");
        self
    }
    /// The same, `span` tracks long.
    pub fn set_span(mut self, span: u16) -> GridPlacement {
        self.span = GridPlacement::spans(span);
        self
    }
    /// Its start line, if it has one.
    pub fn get_start(self) -> Option<i16> { self.start }
    /// Its end line, if it has one.
    pub fn get_end(self) -> Option<i16> { self.end }
    /// Its length in tracks, if it has one.
    pub fn get_span(self) -> Option<u16> { self.span }
}
