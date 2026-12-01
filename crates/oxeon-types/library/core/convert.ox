
/// Makes a value from another type's: `impl From<io::Error> for AppError`,
/// which `?` uses to convert errors, and `x.into()` too.
pub trait From<T> {
    fn from(value: T) -> Self;
}
/// Turns a value into another type's: `x.into()`, for any type with a
/// `From` for it.
pub trait Into<T> {
    fn into(self) -> T;
}
/// A conversion that can fail: `u8::try_from(300)` is an `Err`.
pub trait TryFrom<T> {
    type Error;
    fn try_from(value: T) -> Result<Self, Self::Error>;
}
/// `x.try_into()`: the other side of `TryFrom`.
pub trait TryInto<T> {
    type Error;
    fn try_into(self) -> Result<T, Self::Error>;
}
/// Why an integer didn't fit the type it was converted to: too big
/// (`PosOverflow`) or too small (`NegOverflow`), as Rust's `Debug` shows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TryFromIntError(IntErrorKind);
/// What was wrong with an integer.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum IntErrorKind { Empty, InvalidDigit, PosOverflow, NegOverflow, Zero }
