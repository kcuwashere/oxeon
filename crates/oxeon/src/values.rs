//! Scalars in a mod's memory, as Bevy reflection values.
//!
//! Bytes come here through [`oxeon_compiler::layout`]'s views, so each
//! scalar's bytes are exactly its size.

use bevy_reflect::PartialReflect;
use oxeon_compiler::layout::Scalar;

/// `b`'s bytes as an array; `b` is a scalar's bytes from a view, exactly
/// `N` long.
fn le<const N: usize>(b: &[u8]) -> [u8; N] {
    b.try_into()
        .expect("a view gives a scalar exactly its size")
}

/// A scalar's value. `Err` for a `char` that isn't one, or a type the host
/// doesn't hold (128-bit integers).
pub(crate) fn read(s: Scalar, b: &[u8]) -> Result<Box<dyn PartialReflect>, String> {
    Ok(match s {
        Scalar::Bool => Box::new(b[0] != 0),
        Scalar::U8 => Box::new(b[0]),
        Scalar::I8 => Box::new(i8::from_le_bytes(le(b))),
        Scalar::U16 => Box::new(u16::from_le_bytes(le(b))),
        Scalar::I16 => Box::new(i16::from_le_bytes(le(b))),
        Scalar::U32 => Box::new(u32::from_le_bytes(le(b))),
        Scalar::I32 => Box::new(i32::from_le_bytes(le(b))),
        Scalar::F32 => Box::new(f32::from_le_bytes(le(b))),
        // 32-bit in WebAssembly.
        Scalar::Usize => Box::new(u32::from_le_bytes(le(b)) as usize),
        Scalar::Isize => Box::new(i32::from_le_bytes(le(b)) as isize),
        Scalar::U64 => Box::new(u64::from_le_bytes(le(b))),
        Scalar::I64 => Box::new(i64::from_le_bytes(le(b))),
        Scalar::F64 => Box::new(f64::from_le_bytes(le(b))),
        Scalar::Char => Box::new(char::from_u32(u32::from_le_bytes(le(b))).ok_or("invalid char")?),
        Scalar::U128 | Scalar::I128 => {
            return Err("128-bit integers can't cross into the game".into());
        }
    })
}

/// A scalar's value as the `NonZero` integer the game's field holds (its
/// type path `path`). `Err` for zero, or if the field's type isn't the
/// scalar's `NonZero`.
pub(crate) fn read_non_zero(
    s: Scalar,
    b: &[u8],
    path: &str,
) -> Result<Box<dyn PartialReflect>, String> {
    use core::num::NonZero;
    macro_rules! nz {
        ($t:ty) => {
            NonZero::new(<$t>::from_le_bytes(le(b))).map(|n| Box::new(n) as Box<dyn PartialReflect>)
        };
    }
    let value = match (s, path) {
        (Scalar::U8, "core::num::NonZeroU8") => NonZero::new(b[0]).map(|n| Box::new(n) as _),
        (Scalar::I8, "core::num::NonZeroI8") => nz!(i8),
        (Scalar::U16, "core::num::NonZeroU16") => nz!(u16),
        (Scalar::I16, "core::num::NonZeroI16") => nz!(i16),
        (Scalar::U32, "core::num::NonZeroU32") => nz!(u32),
        (Scalar::I32, "core::num::NonZeroI32") => nz!(i32),
        (Scalar::U64, "core::num::NonZeroU64") => nz!(u64),
        (Scalar::I64, "core::num::NonZeroI64") => nz!(i64),
        _ => return Err(format!("a `{}` isn't a `{path}`", s.name())),
    };
    value.ok_or_else(|| format!("a `{path}` can't be zero"))
}

/// Sets `v` (a value of the scalar's type, or its `NonZero`) to the
/// scalar in `b`. `Err` if `v` is of another type, or as [`read`] and
/// [`read_non_zero`].
pub(crate) fn read_into(s: Scalar, b: &[u8], v: &mut dyn PartialReflect) -> Result<(), String> {
    let path = v.reflect_type_path();
    let new = if crate::bindings::non_zero(path).is_some() {
        read_non_zero(s, b, path)?
    } else {
        read(s, b)?
    };
    v.try_apply(new.as_ref()).map_err(|e| e.to_string())
}

/// Writes `v` into `out` as the scalar `s`. `None` if `v` isn't of the
/// scalar's type (or its `NonZero`).
pub(crate) fn write(s: Scalar, v: &dyn PartialReflect, out: &mut [u8]) -> Option<()> {
    macro_rules! put {
        ($t:ty) => {
            out.copy_from_slice(&v.try_downcast_ref::<$t>()?.to_le_bytes())
        };
    }
    macro_rules! int {
        ($t:ty) => {
            out.copy_from_slice(
                &v.try_downcast_ref::<$t>()
                    .copied()
                    .or_else(|| {
                        v.try_downcast_ref::<core::num::NonZero<$t>>()
                            .map(|n| n.get())
                    })?
                    .to_le_bytes(),
            )
        };
    }
    match s {
        Scalar::Bool => out[0] = u8::from(*v.try_downcast_ref::<bool>()?),
        Scalar::U8 => int!(u8),
        Scalar::I8 => int!(i8),
        Scalar::U16 => int!(u16),
        Scalar::I16 => int!(i16),
        Scalar::U32 => int!(u32),
        Scalar::I32 => int!(i32),
        Scalar::F32 => put!(f32),
        Scalar::Usize => {
            out.copy_from_slice(&(*v.try_downcast_ref::<usize>()? as u32).to_le_bytes())
        }
        Scalar::Isize => {
            out.copy_from_slice(&(*v.try_downcast_ref::<isize>()? as i32).to_le_bytes())
        }
        Scalar::U64 => int!(u64),
        Scalar::I64 => int!(i64),
        Scalar::F64 => put!(f64),
        Scalar::Char => out.copy_from_slice(&(*v.try_downcast_ref::<char>()? as u32).to_le_bytes()),
        Scalar::U128 => put!(u128),
        Scalar::I128 => put!(i128),
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalars_round_trip() {
        let mut out = [0u8; 4];
        write(Scalar::F32, &1.5f32, &mut out).unwrap();
        let v = read(Scalar::F32, &out).unwrap();
        assert_eq!(v.try_downcast_ref::<f32>(), Some(&1.5));
        assert!(
            write(Scalar::F32, &1i32, &mut out).is_none(),
            "another type"
        );
        write(Scalar::Usize, &7usize, &mut out).unwrap();
        let mut n = 0usize;
        read_into(Scalar::Usize, &out, &mut n).unwrap();
        assert_eq!(n, 7);
        assert!(
            read(Scalar::Char, &0xD800u32.to_le_bytes()).is_err(),
            "a surrogate"
        );
    }

    /// A `NonZero` field takes its integer, and refuses zero.
    #[test]
    fn non_zero_integers() {
        use core::num::NonZero;
        let mut out = [0u8; 2];
        write(Scalar::I16, &NonZero::new(-3i16).unwrap(), &mut out).unwrap();
        assert_eq!(i16::from_le_bytes(out), -3);
        let v = read_non_zero(Scalar::I16, &out, "core::num::NonZeroI16").unwrap();
        assert_eq!(
            v.try_downcast_ref::<NonZero<i16>>(),
            Some(&NonZero::new(-3).unwrap())
        );
        let mut n = NonZero::new(5u16).unwrap();
        read_into(Scalar::U16, &2u16.to_le_bytes(), &mut n).unwrap();
        assert_eq!(n.get(), 2);
        assert!(read_into(Scalar::U16, &[0, 0], &mut n).is_err(), "zero");
        assert!(read_non_zero(Scalar::U16, &[0, 0], "core::num::NonZeroU16").is_err());
        assert!(read_non_zero(Scalar::I16, &[1, 0], "core::num::NonZeroU16").is_err());
    }
}
