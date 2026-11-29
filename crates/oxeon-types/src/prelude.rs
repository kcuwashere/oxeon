//! Declarations every mod is compiled with, after its own source (so the
//! mod's spans don't move). The language server analyzes files with them
//! too, so editors know these types.

/// The language's built-in types and the methods of the primitive types,
/// compiled with every mod (after its own source, so the mod's spans are
/// unchanged).
pub fn core_prelude() -> &'static str {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| {
        let mut text = CORE_TYPES.to_owned();
        for (ty, bits, signed) in INTEGERS {
            text.push_str(&integer_methods(ty, *bits, *signed));
        }
        text.push_str(&float_methods("f32", "u32"));
        text.push_str(&float_methods("f64", "u64"));
        text.push_str(LIBM);
        text.push_str(&f32_libm());
        text
    })
}

const CORE_TYPES: &str = r#"
/// An optional value: `Some(value)` or `None`.
pub enum Option<T> { None, Some(T) }
/// The result of something that can fail: `Ok(value)` or `Err(error)`.
pub enum Result<T, E> { Ok(T), Err(E) }
use Option::{None, Some};
use Result::{Ok, Err};

impl<T> Option<T> {
    /// Whether this is `Some`.
    pub fn is_some(&self) -> bool { match self { Some(_) => true, None => false } }
    /// Whether this is `None`.
    pub fn is_none(&self) -> bool { match self { Some(_) => false, None => true } }
    /// The value; stops the mod (traps) if this is `None`.
    pub fn unwrap(self) -> T { match self { Some(v) => v, None => panic!("called `Option::unwrap()` on a `None` value") } }
    /// The value, or `default` if this is `None`.
    pub fn unwrap_or(self, default: T) -> T { match self { Some(v) => v, None => default } }
    /// `Ok(value)`, or `Err(err)` if this is `None`.
    pub fn ok_or<E>(self, err: E) -> Result<T, E> { match self { Some(v) => Ok(v), None => Err(err) } }
    /// `Some(f(value))`, or `None`.
    pub fn map<U, F: FnOnce(T) -> U>(self, f: F) -> Option<U> { match self { Some(v) => Some(f(v)), None => None } }
    /// `f(value)` (itself an `Option`), or `None`.
    pub fn and_then<U, F: FnOnce(T) -> Option<U>>(self, f: F) -> Option<U> { match self { Some(v) => f(v), None => None } }
    /// The value, or `f()` if this is `None`.
    pub fn unwrap_or_else<F: FnOnce() -> T>(self, f: F) -> T { match self { Some(v) => v, None => f() } }
    /// `f(value)`, or `default` if this is `None`.
    pub fn map_or<U, F: FnOnce(T) -> U>(self, default: U, f: F) -> U { match self { Some(v) => f(v), None => default } }
    /// Whether this is `Some` and `f(value)` holds.
    pub fn is_some_and<F: FnOnce(T) -> bool>(self, f: F) -> bool { match self { Some(v) => f(v), None => false } }
    /// This, or `f()` if this is `None`.
    pub fn or_else<F: FnOnce() -> Option<T>>(self, f: F) -> Option<T> { match self { Some(v) => Some(v), None => f() } }
}

impl<T, E> Result<T, E> {
    /// Whether this is `Ok`.
    pub fn is_ok(&self) -> bool { match self { Ok(_) => true, Err(_) => false } }
    /// Whether this is `Err`.
    pub fn is_err(&self) -> bool { match self { Ok(_) => false, Err(_) => true } }
    /// The value; stops the mod (traps) if this is `Err`.
    pub fn unwrap(self) -> T { match self { Ok(v) => v, Err(_) => panic!("called `Result::unwrap()` on an `Err` value") } }
    /// The value, or `default` if this is `Err`.
    pub fn unwrap_or(self, default: T) -> T { match self { Ok(v) => v, Err(_) => default } }
    /// The value as an `Option`, dropping the error.
    pub fn ok(self) -> Option<T> { match self { Ok(v) => Some(v), Err(_) => None } }
    /// The error as an `Option`.
    pub fn err(self) -> Option<E> { match self { Ok(_) => None, Err(e) => Some(e) } }
    /// `Ok(f(value))`, or the error.
    pub fn map<U, F: FnOnce(T) -> U>(self, f: F) -> Result<U, E> { match self { Ok(v) => Ok(f(v)), Err(e) => Err(e) } }
    /// The value, or `Err(f(error))`.
    pub fn map_err<G, F: FnOnce(E) -> G>(self, f: F) -> Result<T, G> { match self { Ok(v) => Ok(v), Err(e) => Err(f(e)) } }
    /// `f(value)` (itself a `Result`), or the error.
    pub fn and_then<U, F: FnOnce(T) -> Result<U, E>>(self, f: F) -> Result<U, E> { match self { Ok(v) => f(v), Err(e) => Err(e) } }
    /// The value, or `f(error)`.
    pub fn unwrap_or_else<F: FnOnce(E) -> T>(self, f: F) -> T { match self { Ok(v) => v, Err(e) => f(e) } }
}

/// A list that grows (Rust's `Vec`). Its memory lasts for the system call
/// it's made in (mods keep state in components).
pub struct Vec<T> { ptr: usize, len: usize, cap: usize }

impl<T> Vec<T> {
    /// An empty list.
    pub fn new() -> Vec<T> { Vec { ptr: 0, len: 0, cap: 0 } }
    /// An empty list with room for `capacity` elements.
    pub fn with_capacity(capacity: usize) -> Vec<T> {
        if capacity == 0 { return Vec::new(); }
        Vec { ptr: __alloc(__array_bytes::<T>(capacity), __align_of::<T>()), len: 0, cap: capacity }
    }
    /// How many elements fit before it needs more memory.
    pub fn capacity(&self) -> usize { self.cap }
    /// The number of elements.
    pub fn len(&self) -> usize { self.len }
    /// Whether there are no elements.
    pub fn is_empty(&self) -> bool { self.len == 0 }
    /// Adds an element at the end.
    pub fn push(&mut self, value: T) {
        if self.len == self.cap { self.grow(); }
        __write(self.ptr + self.len * __size_of::<T>(), value);
        self.len += 1;
    }
    /// Removes the last element, if there is one.
    pub fn pop(&mut self) -> Option<T> {
        if self.len == 0 { None } else { self.len -= 1; Some(__read(self.ptr + self.len * __size_of::<T>())) }
    }
    /// The element at `index`, if there is one.
    pub fn get(&self, index: usize) -> Option<&T> {
        if index < self.len { Some(__ref(self.ptr + index * __size_of::<T>())) } else { None }
    }
    /// The element at `index`, to change, if there is one.
    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        if index < self.len { Some(__mut(self.ptr + index * __size_of::<T>())) } else { None }
    }
    /// The first element, if there is one.
    pub fn first(&self) -> Option<&T> { self.get(0) }
    /// The last element, if there is one.
    pub fn last(&self) -> Option<&T> { if self.len == 0 { None } else { self.get(self.len - 1) } }
    /// Removes every element.
    pub fn clear(&mut self) { self.len = 0; }
    /// The elements, for `for x in v.iter()`.
    pub fn iter(&self) -> &Vec<T> { self }
    /// The elements to change, for `for x in v.iter_mut()`.
    pub fn iter_mut(&mut self) -> &mut Vec<T> { self }
    fn grow(&mut self) {
        let cap = if self.cap == 0 { 4 } else { self.cap * 2 };
        let ptr = __alloc(__array_bytes::<T>(cap), __align_of::<T>());
        __copy(ptr, self.ptr, self.len * __size_of::<T>());
        self.ptr = ptr;
        self.cap = cap;
    }
}

/// A value on the heap, owned by the box: `Box::new(value)`. A
/// `Box<dyn Trait>` holds any type implementing the trait. The memory is the
/// call's, so it's freed when the system returns.
pub struct Box<T> { ptr: usize }

impl<T> Box<T> {
    /// Moves `value` to the heap.
    pub fn new(value: T) -> Box<T> {
        let p = __alloc(__size_of::<T>(), __align_of::<T>());
        __write(p, value);
        __box(p)
    }
}


// Operators: `a + b` on a struct or enum calls `Add::add` of its impl, and
// so on. As in Rust's `std::ops`.
/// `a + b`.
pub trait Add<Rhs = Self> { type Output; fn add(self, rhs: Rhs) -> Self::Output; }
/// `a += b`.
pub trait AddAssign<Rhs = Self> { fn add_assign(&mut self, rhs: Rhs); }
/// `a - b`.
pub trait Sub<Rhs = Self> { type Output; fn sub(self, rhs: Rhs) -> Self::Output; }
/// `a -= b`.
pub trait SubAssign<Rhs = Self> { fn sub_assign(&mut self, rhs: Rhs); }
/// `a * b`.
pub trait Mul<Rhs = Self> { type Output; fn mul(self, rhs: Rhs) -> Self::Output; }
/// `a *= b`.
pub trait MulAssign<Rhs = Self> { fn mul_assign(&mut self, rhs: Rhs); }
/// `a / b`.
pub trait Div<Rhs = Self> { type Output; fn div(self, rhs: Rhs) -> Self::Output; }
/// `a /= b`.
pub trait DivAssign<Rhs = Self> { fn div_assign(&mut self, rhs: Rhs); }
/// `a % b`.
pub trait Rem<Rhs = Self> { type Output; fn rem(self, rhs: Rhs) -> Self::Output; }
/// `a %= b`.
pub trait RemAssign<Rhs = Self> { fn rem_assign(&mut self, rhs: Rhs); }
/// `a & b`.
pub trait BitAnd<Rhs = Self> { type Output; fn bitand(self, rhs: Rhs) -> Self::Output; }
/// `a &= b`.
pub trait BitAndAssign<Rhs = Self> { fn bitand_assign(&mut self, rhs: Rhs); }
/// `a | b`.
pub trait BitOr<Rhs = Self> { type Output; fn bitor(self, rhs: Rhs) -> Self::Output; }
/// `a |= b`.
pub trait BitOrAssign<Rhs = Self> { fn bitor_assign(&mut self, rhs: Rhs); }
/// `a ^ b`.
pub trait BitXor<Rhs = Self> { type Output; fn bitxor(self, rhs: Rhs) -> Self::Output; }
/// `a ^= b`.
pub trait BitXorAssign<Rhs = Self> { fn bitxor_assign(&mut self, rhs: Rhs); }
/// `a << b`.
pub trait Shl<Rhs = Self> { type Output; fn shl(self, rhs: Rhs) -> Self::Output; }
/// `a <<= b`.
pub trait ShlAssign<Rhs = Self> { fn shl_assign(&mut self, rhs: Rhs); }
/// `a >> b`.
pub trait Shr<Rhs = Self> { type Output; fn shr(self, rhs: Rhs) -> Self::Output; }
/// `a >>= b`.
pub trait ShrAssign<Rhs = Self> { fn shr_assign(&mut self, rhs: Rhs); }
/// `-a`.
pub trait Neg { type Output; fn neg(self) -> Self::Output; }
/// `!a`.
pub trait Not { type Output; fn not(self) -> Self::Output; }

// Memory intrinsics, for the prelude's own types. Code generation does
// these directly; their bodies never run.
pub fn __alloc(size: usize, align: usize) -> usize { panic!() }
pub fn __size_of<T>() -> usize { panic!() }
pub fn __align_of<T>() -> usize { panic!() }
/// The size of `count` values of `T`; too many to address traps.
pub fn __array_bytes<T>(count: usize) -> usize { panic!() }
pub fn __write<T>(addr: usize, value: T) { panic!() }
pub fn __read<T>(addr: usize) -> T { panic!() }
pub fn __ref<'a, T>(addr: usize) -> &'a T { panic!() }
pub fn __mut<'a, T>(addr: usize) -> &'a mut T { panic!() }
pub fn __copy(dst: usize, src: usize, len: usize) { panic!() }
/// The box owning the value at `addr`.
pub fn __box<T>(addr: usize) -> Box<T> { panic!() }
// One WebAssembly instruction each, on `u32`/`u64` or `f32`/`f64`.
pub fn __popcnt<T>(x: T) -> T { panic!() }
pub fn __clz<T>(x: T) -> T { panic!() }
pub fn __ctz<T>(x: T) -> T { panic!() }
pub fn __rotl<T>(x: T, n: T) -> T { panic!() }
pub fn __rotr<T>(x: T, n: T) -> T { panic!() }
pub fn __sqrt<T>(x: T) -> T { panic!() }
pub fn __fabs<T>(x: T) -> T { panic!() }
pub fn __floor<T>(x: T) -> T { panic!() }
pub fn __ceil<T>(x: T) -> T { panic!() }
pub fn __trunc<T>(x: T) -> T { panic!() }
pub fn __nearest<T>(x: T) -> T { panic!() }
pub fn __fmin<T>(a: T, b: T) -> T { panic!() }
pub fn __fmax<T>(a: T, b: T) -> T { panic!() }
pub fn __copysign<T>(x: T, sign: T) -> T { panic!() }
/// The same bits as another type of the same size (`f32` <-> `u32`).
pub fn __reinterpret<T, U>(x: T) -> U { panic!() }
"#;

/// Bevy's types that every game provides to mods: the clock (filled from
/// Bevy's `Time` before each call), entities and commands. The plugin adds
/// these to the bindings it generates for the game's own types.
pub const BEVY_PRELUDE: &str = r#"
/// The game's clock (Bevy's `Time`).
pub struct Time { delta: f32, elapsed: f32 }
impl Time {
    /// Seconds since the previous frame.
    pub fn delta_secs(&self) -> f32 { self.delta }
    /// Seconds since the game started.
    pub fn elapsed_secs(&self) -> f32 { self.elapsed }
}

/// An entity (Bevy's `Entity`). Query it like a component, by value:
/// `Query<(Entity, &Health)>`.
#[derive(Clone, Copy)]
pub struct Entity { bits: u64 }

/// Queues changes to the world (Bevy's `Commands`). They're applied after
/// the system returns.
pub struct Commands { unused: u8 }

/// Commands for one entity (Bevy's `EntityCommands`).
pub struct EntityCommands { entity: Entity }

impl Commands {
    /// Spawns an entity with a component, or a tuple of components.
    pub fn spawn<B>(&mut self, bundle: B) -> EntityCommands { panic!() }
    /// Commands for an existing entity.
    pub fn entity(&mut self, entity: Entity) -> EntityCommands { EntityCommands { entity } }
}

impl EntityCommands {
    /// The entity these commands are for.
    pub fn id(&self) -> Entity { self.entity }
    /// Adds a component, or a tuple of components (replacing ones it has).
    pub fn insert<B>(self, bundle: B) -> EntityCommands { panic!() }
    /// Removes the entity and its components.
    pub fn despawn(self) { panic!() }
}

/// Sends messages of type `M` (Bevy's `MessageWriter`). Systems that take a
/// `MessageReader<M>` see them; read them with `for m in reader.read()`.
pub struct MessageWriter<M> { unused: u8 }

impl<M> MessageWriter<M> {
    /// Sends a message. Like commands, it's sent after the system returns.
    pub fn write(&mut self, message: M) { panic!() }
}
"#;

/// The integer types: name, width in bits (`usize` is 32 bits on wasm32),
/// and whether they're signed.
const INTEGERS: &[(&str, u32, bool)] = &[
    ("u8", 8, false),
    ("u16", 16, false),
    ("u32", 32, false),
    ("u64", 64, false),
    ("usize", 32, false),
    ("i8", 8, true),
    ("i16", 16, true),
    ("i32", 32, true),
    ("i64", 64, true),
    ("isize", 32, true),
];

/// Rust's methods on an integer type, on the instructions for its width.
/// Narrower types are widened to `u32` first (zero-extended, so the bits
/// above the type's are 0).
fn integer_methods(ty: &str, bits: u32, signed: bool) -> String {
    let (wide, wide_bits) = if bits == 64 { ("u64", 64) } else { ("u32", 32) };
    let unsigned =
        format!("u{bits}").replace("u32", if ty.ends_with("size") { "usize" } else { "u32" });
    // The value's bits, zero-extended to the instruction's width.
    let bits_of = |v: &str| format!("({v} as {unsigned} as {wide})");
    let x = bits_of("self");
    let extra = wide_bits - bits;
    let rotate = if bits == wide_bits {
        format!(
            "    /// The bits shifted left by `n`, with the ones shifted out coming back in on the right.\n\
             pub fn rotate_left(self, n: u32) -> {ty} {{ __rotl({x}, n as {wide}) as {ty} }}\n\
             /// The bits shifted right by `n`, with the ones shifted out coming back in on the left.\n\
             pub fn rotate_right(self, n: u32) -> {ty} {{ __rotr({x}, n as {wide}) as {ty} }}\n"
        )
    } else {
        format!(
            "    /// The bits shifted left by `n`, with the ones shifted out coming back in on the right.\n\
             pub fn rotate_left(self, n: u32) -> {ty} {{ let n = n % {bits}; let x = {x}; ((x << n) | (x >> (({bits} - n) % {bits}))) as {ty} }}\n\
             /// The bits shifted right by `n`, with the ones shifted out coming back in on the left.\n\
             pub fn rotate_right(self, n: u32) -> {ty} {{ let n = n % {bits}; let x = {x}; ((x >> n) | (x << (({bits} - n) % {bits}))) as {ty} }}\n"
        )
    };
    let signed_methods = if signed {
        format!(
            "    /// The value without its sign. `{ty}::MIN.abs()` is `{ty}::MIN` (it wraps, like Rust's release builds).\n\
             pub fn abs(self) -> {ty} {{ if self < 0 {{ -self }} else {{ self }} }}\n\
             /// `-1`, `0` or `1`, by the sign.\n\
             pub fn signum(self) -> {ty} {{ if self < 0 {{ -1 }} else if self == 0 {{ 0 }} else {{ 1 }} }}\n\
             /// Whether it's greater than 0.\n\
             pub fn is_positive(self) -> bool {{ self > 0 }}\n\
             /// Whether it's less than 0.\n\
             pub fn is_negative(self) -> bool {{ self < 0 }}\n"
        )
    } else {
        "    /// Whether it's a power of two (exactly one bit set).\n\
         pub fn is_power_of_two(self) -> bool { self != 0 && (self & (self - 1)) == 0 }\n"
            .to_owned()
    };
    format!(
        "\nimpl {ty} {{\n\
         /// The number of ones in its binary representation.\n\
         pub fn count_ones(self) -> u32 {{ __popcnt({x}) as u32 }}\n\
         /// The number of zeros in its binary representation.\n\
         pub fn count_zeros(self) -> u32 {{ {bits} - self.count_ones() }}\n\
         /// The number of zeros before the first one, from the most significant bit.\n\
         pub fn leading_zeros(self) -> u32 {{ __clz({x}) as u32 - {extra} }}\n\
         /// The number of zeros after the last one, from the least significant bit.\n\
         pub fn trailing_zeros(self) -> u32 {{ if self == 0 {{ {bits} }} else {{ __ctz({x}) as u32 }} }}\n\
         /// The number of ones before the first zero, from the most significant bit.\n\
         pub fn leading_ones(self) -> u32 {{ (!self).leading_zeros() }}\n\
         /// The number of ones after the last zero, from the least significant bit.\n\
         pub fn trailing_ones(self) -> u32 {{ (!self).trailing_zeros() }}\n\
         {rotate}\
         /// `self` to the power `exp`. Overflow wraps, like Rust's release builds.\n\
         pub fn pow(self, exp: u32) -> {ty} {{\n\
             let mut base = self; let mut exp = exp; let mut acc: {ty} = 1;\n\
             while exp > 0 {{ if exp & 1 == 1 {{ acc = acc * base; }} exp = exp >> 1; if exp > 0 {{ base = base * base; }} }}\n\
             acc\n\
         }}\n\
         /// The smaller of the two.\n\
         pub fn min(self, other: {ty}) -> {ty} {{ if other < self {{ other }} else {{ self }} }}\n\
         /// The larger of the two.\n\
         pub fn max(self, other: {ty}) -> {ty} {{ if other < self {{ self }} else {{ other }} }}\n\
         /// The value limited to `min..=max`. Stops the mod (traps) if `min > max`.\n\
         pub fn clamp(self, min: {ty}, max: {ty}) -> {ty} {{ if min > max {{ panic!() }} if self < min {{ min }} else if self > max {{ max }} else {{ self }} }}\n\
         /// Addition that wraps around on overflow.\n\
         pub fn wrapping_add(self, rhs: {ty}) -> {ty} {{ self + rhs }}\n\
         /// Subtraction that wraps around on overflow.\n\
         pub fn wrapping_sub(self, rhs: {ty}) -> {ty} {{ self - rhs }}\n\
         /// Multiplication that wraps around on overflow.\n\
         pub fn wrapping_mul(self, rhs: {ty}) -> {ty} {{ self * rhs }}\n\
         {signed_methods}\
         }}\n"
    )
}

/// Rust's methods on a float type. Where WebAssembly's instruction differs
/// from Rust's method (`min`, `max` and NaN; `round`), the method does what
/// Rust's does. Not here yet: `mul_add` (it must round once, and
/// WebAssembly has no fused multiply-add), and functions that need a math
/// library (`sin`, `exp`, `powf`, ...).
fn float_methods(ty: &str, bits: &str) -> String {
    format!(
        "\nimpl {ty} {{\n\
         /// The square root. Negative numbers give NaN.\n\
         pub fn sqrt(self) -> {ty} {{ __sqrt(self) }}\n\
         /// The value without its sign.\n\
         pub fn abs(self) -> {ty} {{ __fabs(self) }}\n\
         /// The largest integer less than or equal to it.\n\
         pub fn floor(self) -> {ty} {{ __floor(self) }}\n\
         /// The smallest integer greater than or equal to it.\n\
         pub fn ceil(self) -> {ty} {{ __ceil(self) }}\n\
         /// The integer part, rounding toward zero.\n\
         pub fn trunc(self) -> {ty} {{ __trunc(self) }}\n\
         /// The part after the point: `self - self.trunc()`.\n\
         pub fn fract(self) -> {ty} {{ self - __trunc(self) }}\n\
         /// The nearest integer, rounding halves away from zero (`2.5` gives `3.0`).\n\
         pub fn round(self) -> {ty} {{ let t = __trunc(self); if __fabs(self - t) >= 0.5 {{ t + __copysign(1.0, self) }} else {{ t }} }}\n\
         /// The nearest integer, rounding halves to the even one (`2.5` gives `2.0`).\n\
         pub fn round_ties_even(self) -> {ty} {{ __nearest(self) }}\n\
         /// The value with the sign of `sign`.\n\
         pub fn copysign(self, sign: {ty}) -> {ty} {{ __copysign(self, sign) }}\n\
         /// `1.0` for positive numbers (and `+0.0`), `-1.0` for negative ones (and `-0.0`), NaN for NaN.\n\
         pub fn signum(self) -> {ty} {{ if self.is_nan() {{ self }} else {{ __copysign(1.0, self) }} }}\n\
         /// The smaller of the two. If one is NaN, the other.\n\
         pub fn min(self, other: {ty}) -> {ty} {{ if self.is_nan() {{ other }} else if other.is_nan() {{ self }} else {{ __fmin(self, other) }} }}\n\
         /// The larger of the two. If one is NaN, the other.\n\
         pub fn max(self, other: {ty}) -> {ty} {{ if self.is_nan() {{ other }} else if other.is_nan() {{ self }} else {{ __fmax(self, other) }} }}\n\
         /// The value limited to `min..=max`. Stops the mod (traps) unless `min <= max`.\n\
         pub fn clamp(self, min: {ty}, max: {ty}) -> {ty} {{ if !(min <= max) {{ panic!() }} let mut x = self; if x < min {{ x = min; }} if x > max {{ x = max; }} x }}\n\
         /// Whether it's NaN.\n\
         pub fn is_nan(self) -> bool {{ self != self }}\n\
         /// Whether it's neither infinite nor NaN.\n\
         pub fn is_finite(self) -> bool {{ self - self == 0.0 }}\n\
         /// Whether it's positive or negative infinity.\n\
         pub fn is_infinite(self) -> bool {{ !self.is_nan() && !self.is_finite() }}\n\
         /// Whether the sign bit is clear (including `+0.0` and some NaNs).\n\
         pub fn is_sign_positive(self) -> bool {{ !self.is_sign_negative() }}\n\
         /// Whether the sign bit is set (including `-0.0` and some NaNs).\n\
         pub fn is_sign_negative(self) -> bool {{ __copysign(1.0, self) < 0.0 }}\n\
         /// `1.0 / self`.\n\
         pub fn recip(self) -> {ty} {{ 1.0 / self }}\n\
         /// Radians to degrees.\n\
         pub fn to_degrees(self) -> {ty} {{ self * (180.0 / 3.14159265358979323846264338327950288) }}\n\
         /// Degrees to radians.\n\
         pub fn to_radians(self) -> {ty} {{ self * (3.14159265358979323846264338327950288 / 180.0) }}\n\
         /// `self` to the integer power `n`.\n\
         pub fn powi(self, n: i32) -> {ty} {{\n\
             let mut base = if n < 0 {{ 1.0 / self }} else {{ self }}; let mut exp = if n < 0 {{ (-(n as i64)) as u32 }} else {{ n as u32 }}; let mut acc: {ty} = 1.0;\n\
             while exp > 0 {{ if exp & 1 == 1 {{ acc = acc * base; }} exp = exp >> 1; if exp > 0 {{ base = base * base; }} }}\n\
             acc\n\
         }}\n\
         /// Its bits, as an integer.\n\
         pub fn to_bits(self) -> {bits} {{ __reinterpret(self) }}\n\
         /// The float with these bits.\n\
         pub fn from_bits(v: {bits}) -> {ty} {{ __reinterpret(v) }}\n\
         }}\n"
    )
}

/// The math functions WebAssembly has no instructions for (`sin`, `exp`,
/// `ln`, `powf`, ...), written in Oxeon for `f64`.
const LIBM: &str = include_str!("libm.ox");

/// The `f32` math functions: computed in `f64`, then rounded.
fn f32_libm() -> String {
    let mut text = String::from("\nimpl f32 {\n");
    for name in [
        "sin", "cos", "tan", "asin", "acos", "atan", "exp", "exp2", "exp_m1", "ln", "log2",
        "log10", "ln_1p", "cbrt", "sinh", "cosh", "tanh", "asinh", "acosh", "atanh",
    ] {
        text.push_str(&format!(
            "    /// Like `f64::{name}`, rounded to `f32`.\n    pub fn {name}(self) -> f32 {{ (self as f64).{name}() as f32 }}\n"
        ));
    }
    for (name, other) in [
        ("atan2", "other"),
        ("powf", "n"),
        ("hypot", "other"),
        ("log", "base"),
    ] {
        text.push_str(&format!(
            "    /// Like `f64::{name}`, rounded to `f32`.\n    pub fn {name}(self, {other}: f32) -> f32 {{ (self as f64).{name}({other} as f64) as f32 }}\n"
        ));
    }
    text.push_str(
        "    /// The sine and the cosine, together.\n    pub fn sin_cos(self) -> (f32, f32) { (self.sin(), self.cos()) }\n}\n",
    );
    text
}
