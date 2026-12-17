impl GridTrack {
    /// `auto` at both ends, as Bevy's `Default`.
    pub const DEFAULT: GridTrack = GridTrack {
        min_sizing_function: MinTrackSizingFunction::Auto,
        max_sizing_function: MaxTrackSizingFunction::Auto,
    };
    fn both<T: From<GridTrack>>(min: MinTrackSizingFunction, max: MaxTrackSizingFunction) -> T {
        T::from(GridTrack { min_sizing_function: min, max_sizing_function: max })
    }
    /// A track of this many pixels.
    pub fn px<T: From<GridTrack>>(value: f32) -> T {
        GridTrack::both(MinTrackSizingFunction::Px(value), MaxTrackSizingFunction::Px(value))
    }
    /// A track of this percentage of the grid's size.
    pub fn percent<T: From<GridTrack>>(value: f32) -> T {
        GridTrack::both(MinTrackSizingFunction::Percent(value), MaxTrackSizingFunction::Percent(value))
    }
    /// A track of this many times the font size.
    pub fn em<T: From<GridTrack>>(value: f32) -> T {
        GridTrack::both(MinTrackSizingFunction::Em(value), MaxTrackSizingFunction::Em(value))
    }
    /// A track of this many times the root font size.
    pub fn rem<T: From<GridTrack>>(value: f32) -> T {
        GridTrack::both(MinTrackSizingFunction::Rem(value), MaxTrackSizingFunction::Rem(value))
    }
    /// A share of the room left (`fr` in CSS), at least its content's minimum.
    pub fn fr<T: From<GridTrack>>(value: f32) -> T {
        GridTrack::both(MinTrackSizingFunction::Auto, MaxTrackSizingFunction::Fraction(value))
    }
    /// A share of the room left, from zero (`minmax(0, Nfr)` in CSS).
    pub fn flex<T: From<GridTrack>>(value: f32) -> T {
        GridTrack::both(MinTrackSizingFunction::Px(0.0), MaxTrackSizingFunction::Fraction(value))
    }
    /// A track sized by its content.
    pub fn auto<T: From<GridTrack>>() -> T {
        GridTrack::both(MinTrackSizingFunction::Auto, MaxTrackSizingFunction::Auto)
    }
    /// A track as small as its content can be.
    pub fn min_content<T: From<GridTrack>>() -> T {
        GridTrack::both(MinTrackSizingFunction::MinContent, MaxTrackSizingFunction::MinContent)
    }
    /// A track as large as its content wants.
    pub fn max_content<T: From<GridTrack>>() -> T {
        GridTrack::both(MinTrackSizingFunction::MaxContent, MaxTrackSizingFunction::MaxContent)
    }
    /// Sized by its content, at most this many pixels.
    pub fn fit_content_px<T: From<GridTrack>>(limit: f32) -> T {
        GridTrack::both(MinTrackSizingFunction::Auto, MaxTrackSizingFunction::FitContentPx(limit))
    }
    /// Sized by its content, at most this percentage.
    pub fn fit_content_percent<T: From<GridTrack>>(limit: f32) -> T {
        GridTrack::both(MinTrackSizingFunction::Auto, MaxTrackSizingFunction::FitContentPercent(limit))
    }
    /// Between `min` and `max` (`minmax()` in CSS).
    pub fn minmax<T: From<GridTrack>>(min: MinTrackSizingFunction, max: MaxTrackSizingFunction) -> T {
        GridTrack::both(min, max)
    }
    /// A track of this percentage of the viewport's smaller side.
    pub fn vmin<T: From<GridTrack>>(value: f32) -> T {
        GridTrack::both(MinTrackSizingFunction::VMin(value), MaxTrackSizingFunction::VMin(value))
    }
    /// A track of this percentage of the viewport's larger side.
    pub fn vmax<T: From<GridTrack>>(value: f32) -> T {
        GridTrack::both(MinTrackSizingFunction::VMax(value), MaxTrackSizingFunction::VMax(value))
    }
    /// A track of this percentage of the viewport's height.
    pub fn vh<T: From<GridTrack>>(value: f32) -> T {
        GridTrack::both(MinTrackSizingFunction::Vh(value), MaxTrackSizingFunction::Vh(value))
    }
    /// A track of this percentage of the viewport's width.
    pub fn vw<T: From<GridTrack>>(value: f32) -> T {
        GridTrack::both(MinTrackSizingFunction::Vw(value), MaxTrackSizingFunction::Vw(value))
    }
}

impl From<GridTrack> for Vec<GridTrack> {
    /// A list of this one track.
    fn from(track: GridTrack) -> Vec<GridTrack> { vec![track] }
}

impl From<GridTrack> for Vec<RepeatedGridTrack> {
    /// A list of this one track, once.
    fn from(track: GridTrack) -> Vec<RepeatedGridTrack> { vec![RepeatedGridTrack::from(track)] }
}

impl From<GridTrack> for GridTrack {
    /// The same track (Rust's `impl<T> From<T> for T`).
    fn from(track: GridTrack) -> GridTrack { track }
}
