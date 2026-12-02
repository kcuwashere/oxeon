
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
/// A cheap conversion of a reference: `&String` as `&str`, `&str` as
/// `&Path`. Functions that take "anything that's a path" take
/// `P: AsRef<Path>`.
pub trait AsRef<T: ?Sized> {
    fn as_ref(&self) -> &T;
}
impl AsRef<str> for str {
    fn as_ref(&self) -> &str { self }
}
impl AsRef<[u8]> for str {
    fn as_ref(&self) -> &[u8] { self.as_bytes() }
}
impl AsRef<str> for String {
    fn as_ref(&self) -> &str { self.as_str() }
}
impl AsRef<[u8]> for String {
    fn as_ref(&self) -> &[u8] { self.as_bytes() }
}
impl<T> AsRef<[T]> for [T] {
    fn as_ref(&self) -> &[T] { self }
}
impl<T> AsRef<[T]> for Vec<T> {
    fn as_ref(&self) -> &[T] { self.as_slice() }
}
/// A reference converts as what it points to does.
impl<'a, T: AsRef<U> + ?Sized, U: ?Sized> AsRef<U> for &'a T {
    fn as_ref(&self) -> &U { (**self).as_ref() }
}
