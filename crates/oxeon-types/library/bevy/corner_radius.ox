impl CornerRadius {
    /// The largest circular radius.
    pub const MAX: CornerRadius = CornerRadius { x: Val::MAX, y: Val::Auto };
    /// The largest radius on both axes.
    pub const MAX_ELLIPTICAL: CornerRadius = CornerRadius { x: Val::MAX, y: Val::MAX };
    /// A square corner.
    pub const ZERO: CornerRadius = CornerRadius { x: Val::ZERO, y: Val::ZERO };
    /// A circular corner (`y` is `Val::Auto`: the same as `x`).
    pub const fn circular(radius: Val) -> CornerRadius { CornerRadius { x: radius, y: Val::Auto } }
    /// The same radius on both axes.
    pub const fn all(radius: Val) -> CornerRadius { CornerRadius { x: radius, y: radius } }
    pub const fn new(x: Val, y: Val) -> CornerRadius { CornerRadius { x, y } }
}

impl PartialEq for CornerRadius {
    /// Bevy's: `Val::Auto` on one axis means the other axis's radius.
    fn eq(&self, other: &CornerRadius) -> bool {
        match (*self, *other) {
            (CornerRadius { x: r, y: Val::Auto }, CornerRadius { x: Val::Auto, y: s })
            | (CornerRadius { x: Val::Auto, y: r }, CornerRadius { x: s, y: Val::Auto }) => r == s,
            _ => self.x == other.x && self.y == other.y,
        }
    }
}

impl From<Val> for CornerRadius {
    fn from(x: Val) -> CornerRadius { CornerRadius { x, y: Val::Auto } }
}

impl From<(Val, Val)> for CornerRadius {
    fn from(xy: (Val, Val)) -> CornerRadius { CornerRadius { x: xy.0, y: xy.1 } }
}
