impl UiRect {
    /// Zero on every side.
    pub const DEFAULT: UiRect = UiRect::all(Val::ZERO);
    /// Zero on every side.
    pub const ZERO: UiRect = UiRect::all(Val::ZERO);
    /// `Val::Auto` on every side.
    pub const AUTO: UiRect = UiRect::all(Val::Auto);
    pub const fn new(left: Val, right: Val, top: Val, bottom: Val) -> UiRect {
        UiRect { left, right, top, bottom }
    }
    /// The same length on every side.
    pub const fn all(value: Val) -> UiRect {
        UiRect { left: value, right: value, top: value, bottom: value }
    }
    /// Pixels on each side.
    pub const fn px(left: f32, right: f32, top: f32, bottom: f32) -> UiRect {
        UiRect { left: Val::Px(left), right: Val::Px(right), top: Val::Px(top), bottom: Val::Px(bottom) }
    }
    /// Percentages on each side.
    pub const fn percent(left: f32, right: f32, top: f32, bottom: f32) -> UiRect {
        UiRect {
            left: Val::Percent(left),
            right: Val::Percent(right),
            top: Val::Percent(top),
            bottom: Val::Percent(bottom),
        }
    }
    /// `value` on the left and the right, zero at the top and the bottom.
    pub const fn horizontal(value: Val) -> UiRect {
        UiRect { left: value, right: value, top: Val::ZERO, bottom: Val::ZERO }
    }
    /// `value` at the top and the bottom, zero on the left and the right.
    pub const fn vertical(value: Val) -> UiRect {
        UiRect { left: Val::ZERO, right: Val::ZERO, top: value, bottom: value }
    }
    /// `horizontal` on the left and the right, `vertical` at the top and the bottom.
    pub const fn axes(horizontal: Val, vertical: Val) -> UiRect {
        UiRect { left: horizontal, right: horizontal, top: vertical, bottom: vertical }
    }
    pub const fn left(left: Val) -> UiRect {
        UiRect { left, right: Val::ZERO, top: Val::ZERO, bottom: Val::ZERO }
    }
    pub const fn right(right: Val) -> UiRect {
        UiRect { left: Val::ZERO, right, top: Val::ZERO, bottom: Val::ZERO }
    }
    pub const fn top(top: Val) -> UiRect {
        UiRect { left: Val::ZERO, right: Val::ZERO, top, bottom: Val::ZERO }
    }
    pub const fn bottom(bottom: Val) -> UiRect {
        UiRect { left: Val::ZERO, right: Val::ZERO, top: Val::ZERO, bottom }
    }
    pub const fn with_left(mut self, left: Val) -> UiRect { self.left = left; self }
    pub const fn with_right(mut self, right: Val) -> UiRect { self.right = right; self }
    pub const fn with_top(mut self, top: Val) -> UiRect { self.top = top; self }
    pub const fn with_bottom(mut self, bottom: Val) -> UiRect { self.bottom = bottom; self }
}

impl From<Val> for UiRect {
    fn from(value: Val) -> UiRect { UiRect::all(value) }
}
