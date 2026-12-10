impl BorderRadius {
    /// Square corners.
    pub const DEFAULT: BorderRadius = BorderRadius::ZERO;
    /// Square corners.
    pub const ZERO: BorderRadius = BorderRadius {
        top_left: CornerRadius::ZERO,
        top_right: CornerRadius::ZERO,
        bottom_right: CornerRadius::ZERO,
        bottom_left: CornerRadius::ZERO,
    };
    /// The largest circular radius at every corner.
    pub const MAX: BorderRadius = BorderRadius {
        top_left: CornerRadius::MAX,
        top_right: CornerRadius::MAX,
        bottom_right: CornerRadius::MAX,
        bottom_left: CornerRadius::MAX,
    };
    /// The same radius at every corner.
    pub fn all(radius: impl Into<CornerRadius>) -> BorderRadius {
        let radius = radius.into();
        BorderRadius { top_left: radius, top_right: radius, bottom_left: radius, bottom_right: radius }
    }
    pub fn new(
        top_left: impl Into<CornerRadius>,
        top_right: impl Into<CornerRadius>,
        bottom_right: impl Into<CornerRadius>,
        bottom_left: impl Into<CornerRadius>,
    ) -> BorderRadius {
        BorderRadius {
            top_left: top_left.into(),
            top_right: top_right.into(),
            bottom_right: bottom_right.into(),
            bottom_left: bottom_left.into(),
        }
    }
    /// Circular radii in pixels.
    pub const fn px(top_left: f32, top_right: f32, bottom_right: f32, bottom_left: f32) -> BorderRadius {
        BorderRadius {
            top_left: CornerRadius::circular(Val::Px(top_left)),
            top_right: CornerRadius::circular(Val::Px(top_right)),
            bottom_right: CornerRadius::circular(Val::Px(bottom_right)),
            bottom_left: CornerRadius::circular(Val::Px(bottom_left)),
        }
    }
}

impl<T: Into<CornerRadius>> From<T> for BorderRadius {
    fn from(radius: T) -> BorderRadius { BorderRadius::all(radius) }
}
