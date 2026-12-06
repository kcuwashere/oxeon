// 128-bit integers. WebAssembly's widest number is 64 bits, so a `u128`
// or `i128` is two `u64`s in memory, the low half first, and the compiler
// turns each operator on one into a call of a method here (`a + b` is
// `a.__u128_add(b)`). Their bodies use only `u64` arithmetic, which wraps,
// as these do.

impl u128 {
    /// The value whose low and high halves these are.
    pub fn __u128_from(lo: u64, hi: u64) -> u128 { __reinterpret::<(u64, u64), u128>((lo, hi)) }
    /// The low and high halves.
    pub fn __u128_parts(self) -> (u64, u64) { __reinterpret::<u128, (u64, u64)>(self) }
    /// The low half (what `as u64` and narrower keep).
    pub fn __u128_lo(self) -> u64 { self.__u128_parts().0 }
    pub fn __u128_from_u64(x: u64) -> u128 { u128::__u128_from(x, 0) }
    /// A signed number's bits, sign-extended.
    pub fn __u128_from_i64(x: i64) -> u128 { u128::__u128_from(x as u64, if x < 0 { 0xFFFF_FFFF_FFFF_FFFF } else { 0 }) }
    pub fn __u128_to_i128(self) -> i128 { __reinterpret::<u128, i128>(self) }

    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __u128_add(self, o: u128) -> u128 { self + o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __u128_sub(self, o: u128) -> u128 { self - o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __u128_mul(self, o: u128) -> u128 { self * o }
    /// Whether `self * o` overflows (the compiler's check of `*`).
    pub fn __u128_mul_overflows(self, o: u128) -> bool { self != 0 && (self * o) / self != o }
    pub fn __u128_div(self, o: u128) -> u128 { __divrem_u128(self, o).0 }
    pub fn __u128_rem(self, o: u128) -> u128 { __divrem_u128(self, o).1 }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __u128_and(self, o: u128) -> u128 { self & o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __u128_or(self, o: u128) -> u128 { self | o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __u128_xor(self, o: u128) -> u128 { self ^ o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __u128_not(self) -> u128 { !self }
    /// `-x` (only `i128` has it in Rust; its bits are these).
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __u128_neg(self) -> u128 { 0 - self }
    /// `self << n`, the shift taken modulo 128.
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __u128_shl(self, n: u32) -> u128 { self << n }
    /// `self >> n`, filling with zeros.
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __u128_shr(self, n: u32) -> u128 { self >> n }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __u128_eq(self, o: u128) -> bool { self == o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __u128_ne(self, o: u128) -> bool { self != o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __u128_lt(self, o: u128) -> bool { self < o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __u128_le(self, o: u128) -> bool { self <= o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __u128_gt(self, o: u128) -> bool { self > o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __u128_ge(self, o: u128) -> bool { self >= o }
    /// Rounded to the nearest `f64`, as Rust's `as` does: the top 64 bits,
    /// with a bit standing for any below them, convert with one rounding.
    pub fn __u128_to_f64(self) -> f64 {
        let (a0, a1) = self.__u128_parts();
        if a1 == 0 {
            return a0 as f64;
        }
        let (top, sticky, shift) = __top_bits(a0, a1);
        __scale_f64((top | sticky) as f64, shift)
    }
    pub fn __u128_to_f32(self) -> f32 {
        let (a0, a1) = self.__u128_parts();
        if a1 == 0 {
            return a0 as f32;
        }
        let (top, sticky, shift) = __top_bits(a0, a1);
        __scale_f64(((top | sticky) as f32) as f64, shift) as f32
    }
    /// `x as u128`: the integer part, 0 for negative numbers and NaN, and
    /// `u128::MAX` past it.
    pub fn __u128_from_f64(x: f64) -> u128 {
        if !(x >= 1.0) {
            return u128::__u128_from(0, 0);
        }
        if x >= 340282366920938463463374607431768211456.0 {
            return u128::__u128_from(0xFFFF_FFFF_FFFF_FFFF, 0xFFFF_FFFF_FFFF_FFFF);
        }
        let two64 = 18446744073709551616.0;
        let hi = (x / two64) as u64;
        let lo = (x - (hi as f64) * two64) as u64;
        u128::__u128_from(lo, hi)
    }
    /// The decimal digits.
    pub fn __u128_digits(self) -> String { self.__u128_digits_after(false) }
    /// The decimal digits, after a `-` when `minus` is set: written from the
    /// right, nineteen at a time while the rest is wider than a `u64`.
    pub fn __u128_digits_after(self, minus: bool) -> String {
        let mut digits: Vec<u8> = Vec::with_capacity(40);
        let chunk = u128::__u128_from(10_000_000_000_000_000_000, 0);
        let mut n = self;
        while n.__u128_parts().1 != 0 {
            let (q, r) = __divrem_u128(n, chunk);
            let mut r = r.__u128_lo();
            let mut k = 0;
            while k < 19 {
                digits.push(b'0' + (r % 10) as u8);
                r /= 10;
                k += 1;
            }
            n = q;
        }
        let mut r = n.__u128_lo();
        loop {
            digits.push(b'0' + (r % 10) as u8);
            r /= 10;
            if r == 0 {
                break;
            }
        }
        if minus {
            digits.push(b'-');
        }
        digits.reverse();
        String::__from_ascii(digits)
    }
    pub fn max(self, o: u128) -> u128 { if self.__u128_lt(o) { o } else { self } }
    /// The bits shifted left by `n` (modulo 128), those shifted out coming
    /// back in on the right.
    pub fn rotate_left(self, n: u32) -> u128 {
        let n = n & 127;
        if n == 0 { self } else { (self << n) | (self >> (128 - n)) }
    }
    /// The bits shifted right by `n` (modulo 128), those shifted out coming
    /// back in on the left.
    pub fn rotate_right(self, n: u32) -> u128 {
        let n = n & 127;
        if n == 0 { self } else { (self >> n) | (self << (128 - n)) }
    }
    pub fn min(self, o: u128) -> u128 { if o.__u128_lt(self) { o } else { self } }
    pub fn count_ones(self) -> u32 {
        let (a0, a1) = self.__u128_parts();
        a0.count_ones() + a1.count_ones()
    }
    pub fn leading_zeros(self) -> u32 {
        let (a0, a1) = self.__u128_parts();
        if a1 == 0 { 64 + a0.leading_zeros() } else { a1.leading_zeros() }
    }
    pub fn trailing_zeros(self) -> u32 {
        let (a0, a1) = self.__u128_parts();
        if a0 == 0 { 64 + a1.trailing_zeros() } else { a0.trailing_zeros() }
    }
    pub fn pow(self, exp: u32) -> u128 {
        let mut base = self;
        let mut out = u128::__u128_from(1, 0);
        let mut e = exp;
        while e > 0 {
            if e & 1 == 1 {
                out = out.__u128_mul(base);
            }
            base = base.__u128_mul(base);
            e >>= 1;
        }
        out
    }
    pub fn wrapping_add(self, o: u128) -> u128 { self + o }
    pub fn wrapping_sub(self, o: u128) -> u128 { self - o }
    pub fn wrapping_mul(self, o: u128) -> u128 { self * o }
    pub fn checked_add(self, o: u128) -> Option<u128> {
        let s = self.__u128_add(o);
        if s.__u128_lt(self) { None } else { Some(s) }
    }
    pub fn checked_sub(self, o: u128) -> Option<u128> {
        if self.__u128_lt(o) { None } else { Some(self.__u128_sub(o)) }
    }
    pub fn saturating_add(self, o: u128) -> u128 {
        match self.checked_add(o) { Some(s) => s, None => u128::MAX }
    }
    pub fn saturating_sub(self, o: u128) -> u128 {
        match self.checked_sub(o) { Some(s) => s, None => u128::__u128_from(0, 0) }
    }
    pub fn checked_div(self, o: u128) -> Option<u128> {
        if o.__u128_eq(u128::__u128_from(0, 0)) { None } else { Some(__divrem_u128(self, o).0) }
    }
    pub fn is_power_of_two(self) -> bool { self.count_ones() == 1 }
    pub fn to_le_bytes(self) -> [u8; 16] { __reinterpret::<u128, [u8; 16]>(self) }
    pub fn from_le_bytes(bytes: [u8; 16]) -> u128 { __reinterpret::<[u8; 16], u128>(bytes) }
}

impl i128 {
    pub fn __i128_bits(self) -> u128 { __reinterpret::<i128, u128>(self) }
    pub fn __i128_lo(self) -> u64 { self.__i128_bits().__u128_lo() }
    pub fn __i128_from_u64(x: u64) -> i128 { u128::__u128_from(x, 0).__u128_to_i128() }
    pub fn __i128_from_i64(x: i64) -> i128 { u128::__u128_from_i64(x).__u128_to_i128() }
    pub fn __i128_to_u128(self) -> u128 { self.__i128_bits() }
    pub fn __i128_negative(self) -> bool { (self.__i128_bits().__u128_parts().1 as i64) < 0 }
    /// The size, as a `u128` (`i128::MIN`'s too).
    pub fn __i128_magnitude(self) -> u128 {
        if self.__i128_negative() { self.__i128_bits().__u128_neg() } else { self.__i128_bits() }
    }

    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __i128_add(self, o: i128) -> i128 { self + o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __i128_sub(self, o: i128) -> i128 { self - o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __i128_mul(self, o: i128) -> i128 { self * o }
    /// Whether `self * o` overflows (the compiler's check of `*`).
    pub fn __i128_mul_overflows(self, o: i128) -> bool {
        if self == 0 { false } else if self == -1 { o == i128::MIN } else { (self * o) / self != o }
    }
    /// Rounded toward zero, as Rust's `/` is.
    pub fn __i128_div(self, o: i128) -> i128 {
        let q = __divrem_u128(self.__i128_magnitude(), o.__i128_magnitude()).0;
        if self.__i128_negative() != o.__i128_negative() { q.__u128_neg().__u128_to_i128() } else { q.__u128_to_i128() }
    }
    /// With the sign of `self`, as Rust's `%` has it.
    pub fn __i128_rem(self, o: i128) -> i128 {
        let r = __divrem_u128(self.__i128_magnitude(), o.__i128_magnitude()).1;
        if self.__i128_negative() { r.__u128_neg().__u128_to_i128() } else { r.__u128_to_i128() }
    }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __i128_and(self, o: i128) -> i128 { self & o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __i128_or(self, o: i128) -> i128 { self | o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __i128_xor(self, o: i128) -> i128 { self ^ o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __i128_not(self) -> i128 { !self }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __i128_neg(self) -> i128 { -self }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __i128_shl(self, n: u32) -> i128 { self << n }
    /// `self >> n`, filling with the sign.
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __i128_shr(self, n: u32) -> i128 { self >> n }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __i128_eq(self, o: i128) -> bool { self == o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __i128_ne(self, o: i128) -> bool { self != o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __i128_lt(self, o: i128) -> bool { self < o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __i128_le(self, o: i128) -> bool { self <= o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __i128_gt(self, o: i128) -> bool { self > o }
    /// (The operator, inline: see `oxeon-codegen`'s `emit/wide.rs`.)
    pub fn __i128_ge(self, o: i128) -> bool { self >= o }
    pub fn __i128_to_f64(self) -> f64 {
        let m = self.__i128_magnitude().__u128_to_f64();
        if self.__i128_negative() { -m } else { m }
    }
    pub fn __i128_to_f32(self) -> f32 {
        let m = self.__i128_magnitude().__u128_to_f32();
        if self.__i128_negative() { -m } else { m }
    }
    /// `x as i128`: the integer part, saturating at `i128::MIN` and `MAX`,
    /// 0 for NaN.
    pub fn __i128_from_f64(x: f64) -> i128 {
        if x != x {
            return i128::__i128_from_u64(0);
        }
        if x >= 170141183460469231731687303715884105728.0 {
            return i128::MAX;
        }
        if x <= -170141183460469231731687303715884105728.0 {
            return i128::MIN;
        }
        let m = u128::__u128_from_f64(if x < 0.0 { -x } else { x });
        if x < 0.0 { m.__u128_neg().__u128_to_i128() } else { m.__u128_to_i128() }
    }
    pub fn __i128_digits(self) -> String {
        self.__i128_magnitude().__u128_digits_after(self.__i128_negative())
    }
    pub fn max(self, o: i128) -> i128 { if self.__i128_lt(o) { o } else { self } }
    /// As `u128`'s, on the bits.
    pub fn rotate_left(self, n: u32) -> i128 { self.__i128_bits().rotate_left(n).__u128_to_i128() }
    /// As `u128`'s, on the bits.
    pub fn rotate_right(self, n: u32) -> i128 { self.__i128_bits().rotate_right(n).__u128_to_i128() }
    pub fn min(self, o: i128) -> i128 { if o.__i128_lt(self) { o } else { self } }
    pub fn abs(self) -> i128 { self.__i128_magnitude().__u128_to_i128() }
    pub fn signum(self) -> i128 {
        if self.__i128_negative() {
            i128::__i128_from_i64(-1)
        } else if self.__i128_bits().__u128_eq(u128::__u128_from(0, 0)) {
            i128::__i128_from_i64(0)
        } else {
            i128::__i128_from_i64(1)
        }
    }
    pub fn is_negative(self) -> bool { self.__i128_negative() }
    pub fn unsigned_abs(self) -> u128 { self.__i128_magnitude() }
    pub fn pow(self, exp: u32) -> i128 { self.__i128_bits().pow(exp).__u128_to_i128() }
    pub fn wrapping_add(self, o: i128) -> i128 { self + o }
    pub fn wrapping_sub(self, o: i128) -> i128 { self - o }
    pub fn wrapping_mul(self, o: i128) -> i128 { self * o }
    pub fn to_le_bytes(self) -> [u8; 16] { __reinterpret::<i128, [u8; 16]>(self) }
    pub fn from_le_bytes(bytes: [u8; 16]) -> i128 { __reinterpret::<[u8; 16], i128>(bytes) }
}

/// The full product of two `u64`s, low and high halves, from their 32-bit
/// halves.
pub fn __mul_u64_wide(a: u64, b: u64) -> (u64, u64) {
    let mask: u64 = 0xFFFF_FFFF;
    let (al, ah) = (a & mask, a >> 32);
    let (bl, bh) = (b & mask, b >> 32);
    let ll = al * bl;
    let lh = al * bh;
    let hl = ah * bl;
    let hh = ah * bh;
    let mid = (ll >> 32) + (lh & mask) + (hl & mask);
    ((ll & mask) | (mid << 32), hh + (lh >> 32) + (hl >> 32) + (mid >> 32))
}

/// `n / d` and `n % d`: in `u64`s when both fit, else by long division
/// in 32-bit digits (Hacker's Delight's `divlu` and `divDu`).
pub fn __divrem_u128(n: u128, d: u128) -> (u128, u128) {
    let (n0, n1) = n.__u128_parts();
    let (d0, d1) = d.__u128_parts();
    if d1 == 0 {
        if d0 == 0 {
            panic!("attempt to divide by zero");
        }
        if n1 == 0 {
            return (u128::__u128_from(n0 / d0, 0), u128::__u128_from(n0 % d0, 0));
        }
        // The high half first, then what's left of it with the low half.
        let (q1, k) = if n1 < d0 { (0, n1) } else { (n1 / d0, n1 % d0) };
        let (q0, r) = __divlu(k, n0, d0);
        return (u128::__u128_from(q0, q1), u128::__u128_from(r, 0));
    }
    if n1 < d1 || (n1 == d1 && n0 < d0) {
        return (u128::__u128_from(0, 0), n);
    }
    // The quotient fits in a `u64`: estimate it from `d`'s top 64 bits,
    // then correct it by at most one.
    let s = d1.leading_zeros();
    let v1 = if s == 0 { d1 } else { (d1 << s) | (d0 >> (64 - s)) };
    let (h0, h1) = ((n0 >> 1) | (n1 << 63), n1 >> 1);
    let (e, _) = __divlu(h1, h0, v1);
    let mut q = e >> (63 - s);
    if q != 0 {
        q -= 1;
    }
    let (p0, p) = __mul_u64_wide(q, d0);
    let p1 = p + q * d1;
    let borrow: u64 = if n0 < p0 { 1 } else { 0 };
    let (mut r0, mut r1) = (n0 - p0, n1 - p1 - borrow);
    if r1 > d1 || (r1 == d1 && r0 >= d0) {
        q += 1;
        let borrow: u64 = if r0 < d0 { 1 } else { 0 };
        r0 = r0 - d0;
        r1 = r1 - d1 - borrow;
    }
    (u128::__u128_from(q, 0), u128::__u128_from(r0, r1))
}

/// `(u1 * 2^64 + u0) / v` and its remainder, for `u1 < v`: two steps of
/// long division in 32-bit digits, each digit estimated from `v`'s top one.
pub fn __divlu(u1: u64, u0: u64, v: u64) -> (u64, u64) {
    let b: u64 = 0x1_0000_0000;
    let mask: u64 = 0xFFFF_FFFF;
    let s = v.leading_zeros();
    let v = v << s;
    let (vn1, vn0) = (v >> 32, v & mask);
    let un32 = if s == 0 { u1 } else { (u1 << s) | (u0 >> (64 - s)) };
    let un10 = u0 << s;
    let (un1, un0) = (un10 >> 32, un10 & mask);
    let mut q1 = un32 / vn1;
    let mut rhat = un32 - q1 * vn1;
    while q1 >= b || q1 * vn0 > b * rhat + un1 {
        q1 -= 1;
        rhat += vn1;
        if rhat >= b {
            break;
        }
    }
    let un21 = un32 * b + un1 - q1 * v;
    let mut q0 = un21 / vn1;
    rhat = un21 - q0 * vn1;
    while q0 >= b || q0 * vn0 > b * rhat + un0 {
        q0 -= 1;
        rhat += vn1;
        if rhat >= b {
            break;
        }
    }
    let r = (un21 * b + un0 - q0 * v) >> s;
    (q1 * b + q0, r)
}

/// `x * 2^n`, exactly (`n` is at most 64).
pub fn __scale_f64(x: f64, n: i32) -> f64 {
    x * f64::from_bits(((1023 + n) as u64) << 52)
}

/// The top 64 bits of a number whose high half isn't 0, a 1 if any bit
/// below them is set, and how far they were shifted down.
pub fn __top_bits(lo: u64, hi: u64) -> (u64, u64, i32) {
    let shift = 64 - hi.leading_zeros();
    if shift == 64 {
        return (hi, if lo != 0 { 1 } else { 0 }, 64);
    }
    let top = (hi << (64 - shift)) | (lo >> shift);
    let sticky: u64 = if (lo << (64 - shift)) != 0 { 1 } else { 0 };
    (top, sticky, shift as i32)
}
