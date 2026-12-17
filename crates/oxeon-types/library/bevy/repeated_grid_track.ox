impl RepeatedGridTrack {
    fn of<T: From<RepeatedGridTrack>>(repetition: GridTrackRepetition, track: GridTrack) -> T {
        T::from(RepeatedGridTrack { repetition, tracks: vec![track] })
    }
    /// `repetition` tracks of this many pixels.
    pub fn px<T: From<RepeatedGridTrack>, R: Into<GridTrackRepetition>>(repetition: R, value: f32) -> T {
        RepeatedGridTrack::of(repetition.into(), GridTrack::px(value))
    }
    /// `repetition` tracks of this percentage.
    pub fn percent<T: From<RepeatedGridTrack>, R: Into<GridTrackRepetition>>(repetition: R, value: f32) -> T {
        RepeatedGridTrack::of(repetition.into(), GridTrack::percent(value))
    }
    /// `repetition` tracks of this many times the font size.
    pub fn em<T: From<RepeatedGridTrack>, R: Into<GridTrackRepetition>>(repetition: R, value: f32) -> T {
        RepeatedGridTrack::of(repetition.into(), GridTrack::em(value))
    }
    /// `repetition` tracks of this many times the root font size.
    pub fn rem<T: From<RepeatedGridTrack>, R: Into<GridTrackRepetition>>(repetition: R, value: f32) -> T {
        RepeatedGridTrack::of(repetition.into(), GridTrack::rem(value))
    }
    /// `repetition` tracks sized by their content.
    pub fn auto<T: From<RepeatedGridTrack>>(repetition: u16) -> T {
        RepeatedGridTrack::of(GridTrackRepetition::Count(repetition), GridTrack::auto())
    }
    /// `repetition` tracks sharing the room left (`fr`).
    pub fn fr<T: From<RepeatedGridTrack>>(repetition: u16, value: f32) -> T {
        RepeatedGridTrack::of(GridTrackRepetition::Count(repetition), GridTrack::fr(value))
    }
    /// `repetition` tracks sharing the room left, from zero.
    pub fn flex<T: From<RepeatedGridTrack>>(repetition: u16, value: f32) -> T {
        RepeatedGridTrack::of(GridTrackRepetition::Count(repetition), GridTrack::flex(value))
    }
    /// `repetition` tracks as small as their content can be.
    pub fn min_content<T: From<RepeatedGridTrack>>(repetition: u16) -> T {
        RepeatedGridTrack::of(GridTrackRepetition::Count(repetition), GridTrack::min_content())
    }
    /// `repetition` tracks as large as their content wants.
    pub fn max_content<T: From<RepeatedGridTrack>>(repetition: u16) -> T {
        RepeatedGridTrack::of(GridTrackRepetition::Count(repetition), GridTrack::max_content())
    }
    /// `repetition` tracks sized by their content, at most this many pixels.
    pub fn fit_content_px<T: From<RepeatedGridTrack>>(repetition: u16, limit: f32) -> T {
        RepeatedGridTrack::of(GridTrackRepetition::Count(repetition), GridTrack::fit_content_px(limit))
    }
    /// `repetition` tracks sized by their content, at most this percentage.
    pub fn fit_content_percent<T: From<RepeatedGridTrack>>(repetition: u16, limit: f32) -> T {
        RepeatedGridTrack::of(GridTrackRepetition::Count(repetition), GridTrack::fit_content_percent(limit))
    }
    /// `repetition` tracks between `min` and `max`.
    pub fn minmax<T: From<RepeatedGridTrack>, R: Into<GridTrackRepetition>>(
        repetition: R,
        min: MinTrackSizingFunction,
        max: MaxTrackSizingFunction,
    ) -> T {
        RepeatedGridTrack::of(repetition.into(), GridTrack::minmax(min, max))
    }
    /// `repetition` tracks of this percentage of the viewport's smaller side.
    pub fn vmin<T: From<RepeatedGridTrack>, R: Into<GridTrackRepetition>>(repetition: R, value: f32) -> T {
        RepeatedGridTrack::of(repetition.into(), GridTrack::vmin(value))
    }
    /// `repetition` tracks of this percentage of the viewport's larger side.
    pub fn vmax<T: From<RepeatedGridTrack>, R: Into<GridTrackRepetition>>(repetition: R, value: f32) -> T {
        RepeatedGridTrack::of(repetition.into(), GridTrack::vmax(value))
    }
    /// `repetition` tracks of this percentage of the viewport's height.
    pub fn vh<T: From<RepeatedGridTrack>, R: Into<GridTrackRepetition>>(repetition: R, value: f32) -> T {
        RepeatedGridTrack::of(repetition.into(), GridTrack::vh(value))
    }
    /// `repetition` tracks of this percentage of the viewport's width.
    pub fn vw<T: From<RepeatedGridTrack>, R: Into<GridTrackRepetition>>(repetition: R, value: f32) -> T {
        RepeatedGridTrack::of(repetition.into(), GridTrack::vw(value))
    }
    /// These tracks, repeated (`repeat()` in CSS).
    pub fn repeat_many<T: From<RepeatedGridTrack>, R: Into<GridTrackRepetition>, V: Into<Vec<GridTrack>>>(
        repetition: R,
        tracks: V,
    ) -> T {
        T::from(RepeatedGridTrack { repetition: repetition.into(), tracks: tracks.into() })
    }
}

impl From<GridTrack> for RepeatedGridTrack {
    /// This track, once.
    fn from(track: GridTrack) -> RepeatedGridTrack {
        RepeatedGridTrack { repetition: GridTrackRepetition::Count(1), tracks: vec![track] }
    }
}

impl From<RepeatedGridTrack> for Vec<RepeatedGridTrack> {
    /// A list of these tracks only.
    fn from(track: RepeatedGridTrack) -> Vec<RepeatedGridTrack> { vec![track] }
}

impl From<u16> for GridTrackRepetition {
    /// This many times (Bevy's derived `From` for `Count`).
    fn from(count: u16) -> GridTrackRepetition { GridTrackRepetition::Count(count) }
}

impl From<i32> for GridTrackRepetition {
    /// This many times.
    fn from(count: i32) -> GridTrackRepetition { GridTrackRepetition::Count(count as u16) }
}

impl From<usize> for GridTrackRepetition {
    /// This many times.
    fn from(count: usize) -> GridTrackRepetition { GridTrackRepetition::Count(count as u16) }
}

impl From<RepeatedGridTrack> for RepeatedGridTrack {
    /// The same tracks (Rust's `impl<T> From<T> for T`).
    fn from(track: RepeatedGridTrack) -> RepeatedGridTrack { track }
}
