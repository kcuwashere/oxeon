impl Val {
    /// `Val::Auto`.
    pub const DEFAULT: Val = Val::Auto;
    /// No length: `Val::Px(0.0)`.
    pub const ZERO: Val = Val::Px(0.0);
    /// The largest length: `Val::Px(f32::MAX)`.
    pub const MAX: Val = Val::Px(f32::MAX);
    /// A `UiRect` with this length on the left only, zero elsewhere.
    pub const fn left(self) -> UiRect { UiRect::left(self) }
    /// A `UiRect` with this length on the right only.
    pub const fn right(self) -> UiRect { UiRect::right(self) }
    /// A `UiRect` with this length at the top only.
    pub const fn top(self) -> UiRect { UiRect::top(self) }
    /// A `UiRect` with this length at the bottom only.
    pub const fn bottom(self) -> UiRect { UiRect::bottom(self) }
    /// A `UiRect` with this length on every side.
    pub const fn all(self) -> UiRect { UiRect::all(self) }
    /// A `UiRect` with this length on the left and the right.
    pub const fn horizontal(self) -> UiRect { UiRect::horizontal(self) }
    /// A `UiRect` with this length at the top and the bottom.
    pub const fn vertical(self) -> UiRect { UiRect::vertical(self) }
    fn number(self) -> Option<f32> {
        match self {
            Val::Auto => None,
            Val::Px(n) | Val::Percent(n) | Val::Vw(n) | Val::Vh(n) | Val::VMin(n)
            | Val::VMax(n) | Val::Em(n) | Val::Rem(n) => Some(n),
        }
    }
}

impl PartialEq for Val {
    /// Bevy's: the same unit and number, and every zero length is equal.
    fn eq(&self, other: &Val) -> bool {
        let same_unit = match (*self, *other) {
            (Val::Auto, Val::Auto) | (Val::Px(_), Val::Px(_))
            | (Val::Percent(_), Val::Percent(_)) | (Val::Vw(_), Val::Vw(_))
            | (Val::Vh(_), Val::Vh(_)) | (Val::VMin(_), Val::VMin(_))
            | (Val::VMax(_), Val::VMax(_)) | (Val::Em(_), Val::Em(_))
            | (Val::Rem(_), Val::Rem(_)) => true,
            _ => false,
        };
        match (same_unit, self.number(), other.number()) {
            (true, a, b) => a == b,
            (false, Some(a), Some(b)) => a == 0.0 && b == 0.0,
            _ => false,
        }
    }
}

/// A number a length can be made of (Bevy's `ValNum`).
pub trait ValNum {
    fn val_num_f32(self) -> f32;
}
impl ValNum for f32 { fn val_num_f32(self) -> f32 { self } }
impl ValNum for f64 { fn val_num_f32(self) -> f32 { self as f32 } }
impl ValNum for i8 { fn val_num_f32(self) -> f32 { self as f32 } }
impl ValNum for i16 { fn val_num_f32(self) -> f32 { self as f32 } }
impl ValNum for i32 { fn val_num_f32(self) -> f32 { self as f32 } }
impl ValNum for i64 { fn val_num_f32(self) -> f32 { self as f32 } }
impl ValNum for u8 { fn val_num_f32(self) -> f32 { self as f32 } }
impl ValNum for u16 { fn val_num_f32(self) -> f32 { self as f32 } }
impl ValNum for u32 { fn val_num_f32(self) -> f32 { self as f32 } }
impl ValNum for u64 { fn val_num_f32(self) -> f32 { self as f32 } }
impl ValNum for usize { fn val_num_f32(self) -> f32 { self as f32 } }
impl ValNum for isize { fn val_num_f32(self) -> f32 { self as f32 } }

/// `Val::Auto`.
pub const fn auto() -> Val { Val::Auto }
/// Logical pixels: `px(200)` is `Val::Px(200.0)`.
pub fn px<T: ValNum>(value: T) -> Val { Val::Px(value.val_num_f32()) }
/// A percentage of the parent node's length.
pub fn percent<T: ValNum>(value: T) -> Val { Val::Percent(value.val_num_f32()) }
/// Proportional to the node's font size.
pub fn em<T: ValNum>(value: T) -> Val { Val::Em(value.val_num_f32()) }
/// Proportional to the root's font size.
pub fn rem<T: ValNum>(value: T) -> Val { Val::Rem(value.val_num_f32()) }
/// A percentage of the viewport's width.
pub fn vw<T: ValNum>(value: T) -> Val { Val::Vw(value.val_num_f32()) }
/// A percentage of the viewport's height.
pub fn vh<T: ValNum>(value: T) -> Val { Val::Vh(value.val_num_f32()) }
/// A percentage of the viewport's shorter side.
pub fn vmin<T: ValNum>(value: T) -> Val { Val::VMin(value.val_num_f32()) }
/// A percentage of the viewport's longer side.
pub fn vmax<T: ValNum>(value: T) -> Val { Val::VMax(value.val_num_f32()) }
