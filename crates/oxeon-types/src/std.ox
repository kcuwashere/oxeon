/// Rust's `std` paths for what the prelude provides, so code says
/// `use std::fmt;` and `std::cmp::Ordering` as in Rust. Paths it doesn't
/// have (`std::collections::HashMap`) stay names of another crate.
pub mod std {
    /// Formatting your own types: `impl fmt::Display for Point`.
    pub mod fmt {
        /// The error a formatting function returns.
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub struct Error;

        /// What `Display::fmt` and `Debug::fmt` return.
        pub type Result = crate::Result<(), Error>;

        /// Where a `fmt` function writes its text, with `write!(f, ..)` or
        /// `f.write_str(..)`.
        pub struct Formatter {
            buf: crate::String,
        }

        impl Formatter {
            /// An empty one. The compiler makes one for each value it
            /// formats with your `fmt`.
            pub fn new() -> Formatter {
                Formatter { buf: crate::String::new() }
            }
            /// Writes `s`.
            pub fn write_str(&mut self, s: &str) -> Result {
                self.buf.push_str(s);
                Ok(())
            }
            /// Writes `c`.
            pub fn write_char(&mut self, c: char) -> Result {
                self.buf.push(c);
                Ok(())
            }
            /// What was written.
            pub fn into_text(self) -> crate::String {
                self.buf
            }
        }

        /// How a type prints with `{}`, and its `to_string()`.
        pub trait Display {
            fn fmt(&self, f: &mut Formatter) -> Result;
        }

        /// How a type prints with `{:?}`, when `#[derive(Debug)]` isn't what
        /// you want.
        pub trait Debug {
            fn fmt(&self, f: &mut Formatter) -> Result;
        }
    }

    /// Conversions: `From` and `Into` (also in the prelude).
    pub mod convert {
        pub use crate::From;
        pub use crate::Into;
    }

    /// Comparing: `Ordering`, what `cmp` and `partial_cmp` return.
    pub mod cmp {
        /// How one value compares with another.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        pub enum Ordering {
            Less,
            Equal,
            Greater,
        }

        impl Ordering {
            /// Whether it's `Equal`.
            pub fn is_eq(self) -> bool {
                self == Ordering::Equal
            }
            /// Whether it isn't `Equal`.
            pub fn is_ne(self) -> bool {
                self != Ordering::Equal
            }
            /// Whether it's `Less`.
            pub fn is_lt(self) -> bool {
                self == Ordering::Less
            }
            /// Whether it's `Greater`.
            pub fn is_gt(self) -> bool {
                self == Ordering::Greater
            }
            /// Whether it's `Less` or `Equal`.
            pub fn is_le(self) -> bool {
                self != Ordering::Greater
            }
            /// Whether it's `Greater` or `Equal`.
            pub fn is_ge(self) -> bool {
                self != Ordering::Less
            }
            /// `Less` for `Greater` and the other way round.
            pub fn reverse(self) -> Ordering {
                match self {
                    Ordering::Less => Ordering::Greater,
                    Ordering::Equal => Ordering::Equal,
                    Ordering::Greater => Ordering::Less,
                }
            }
            /// This, or `other` if this is `Equal`: compare by one thing,
            /// then another.
            pub fn then(self, other: Ordering) -> Ordering {
                if self == Ordering::Equal { other } else { self }
            }
            /// This, or what `f` gives if this is `Equal`.
            pub fn then_with<F: FnOnce() -> Ordering>(self, f: F) -> Ordering {
                if self == Ordering::Equal { f() } else { self }
            }
        }

        /// The larger of two values (`b` if they're equal).
        pub fn max<T>(a: T, b: T) -> T {
            if b >= a { b } else { a }
        }

        /// The smaller of two values (`a` if they're equal).
        pub fn min<T>(a: T, b: T) -> T {
            if b < a { b } else { a }
        }

        // For the compiler: comparisons, which it computes as -1, 0 or 1,
        // as `Ordering`s and back.

        /// `Less`, `Equal` or `Greater` for -1, 0 or 1.
        pub fn ordering_from_sign(c: i32) -> Ordering {
            if c < 0 {
                Ordering::Less
            } else if c == 0 {
                Ordering::Equal
            } else {
                Ordering::Greater
            }
        }

        /// `Some` ordering for -1, 0 or 1.
        pub fn partial_ordering_from_sign(c: i32) -> Option<Ordering> {
            Some(ordering_from_sign(c))
        }

        /// -1, 0 or 1 for `Less`, `Equal` or `Greater`.
        pub fn sign_of_ordering(o: Ordering) -> i32 {
            match o {
                Ordering::Less => -1,
                Ordering::Equal => 0,
                Ordering::Greater => 1,
            }
        }

        /// -1, 0 or 1 for `Some` ordering; 0 for `None`.
        pub fn sign_of_partial_ordering(o: Option<Ordering>) -> i32 {
            match o {
                Some(o) => sign_of_ordering(o),
                None => 0,
            }
        }

        /// Whether `a op b` holds, from `a.partial_cmp(&b)`: `op` is 0 for
        /// `<`, 1 for `<=`, 2 for `>` and 3 for `>=`. Nothing holds for
        /// values that don't compare (`None`).
        pub fn partial_ordering_holds(o: Option<Ordering>, op: u32) -> bool {
            match o {
                Some(Ordering::Less) => op <= 1,
                Some(Ordering::Equal) => op == 1 || op == 3,
                Some(Ordering::Greater) => op >= 2,
                None => false,
            }
        }
    }
}
