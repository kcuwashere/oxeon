// The floating-point functions WebAssembly has no instructions for, in
// software, for `f64` (`f32` computes them in `f64` and rounds). The
// algorithms and polynomial coefficients are fdlibm's (Sun Microsystems:
// "Developed at SunPro, a Sun Microsystems, Inc. business. Permission to
// use, copy, modify, and distribute this software is freely granted,
// provided that this notice is preserved."), as adapted by musl libc and
// Rust's `libm` crate, and give exactly its results (tests/math.rs in
// oxeon-compiler), except `exp2` and `cbrt`, within 1 ULP of it: `libm`'s
// use a 256-entry table and fused multiply-add, which these versions don't
// use yet.

impl f64 {
    /// `x % y`: the remainder of `x / y` rounded toward zero, exactly
    /// (C's `fmod`; musl's algorithm, on the bits). WebAssembly has no
    /// instruction for it: the compiler calls this for `%` on an `f64`.
    pub fn __f64_rem(self, y: f64) -> f64 {
        let x = self;
        let mut uxi = x.to_bits();
        let mut uyi = y.to_bits();
        let mut ex = ((uxi >> 52) & 0x7ff) as i64;
        let mut ey = ((uyi >> 52) & 0x7ff) as i64;
        let sx = uxi >> 63;
        if uyi << 1 == 0 || y.is_nan() || ex == 0x7ff {
            return (x * y) / (x * y);
        }
        if uxi << 1 <= uyi << 1 {
            if uxi << 1 == uyi << 1 {
                return 0.0 * x;
            }
            return x;
        }
        if ex == 0 {
            let mut i = uxi << 12;
            while i >> 63 == 0 {
                ex -= 1;
                i <<= 1;
            }
            uxi <<= (1 - ex) as u32;
        } else {
            uxi &= u64::MAX >> 12;
            uxi |= 1u64 << 52;
        }
        if ey == 0 {
            let mut i = uyi << 12;
            while i >> 63 == 0 {
                ey -= 1;
                i <<= 1;
            }
            uyi <<= (1 - ey) as u32;
        } else {
            uyi &= u64::MAX >> 12;
            uyi |= 1u64 << 52;
        }
        while ex > ey {
            let i = uxi.wrapping_sub(uyi);
            if i >> 63 == 0 {
                if i == 0 {
                    return 0.0 * x;
                }
                uxi = i;
            }
            uxi <<= 1;
            ex -= 1;
        }
        let i = uxi.wrapping_sub(uyi);
        if i >> 63 == 0 {
            if i == 0 {
                return 0.0 * x;
            }
            uxi = i;
        }
        while uxi >> 52 == 0 {
            uxi <<= 1;
            ex -= 1;
        }
        if ex > 0 {
            uxi -= 1u64 << 52;
            uxi |= (ex as u64) << 52;
        } else {
            uxi >>= (1 - ex) as u32;
        }
        uxi |= sx << 63;
        f64::from_bits(uxi)
    }
    /// The sine (in radians).
    pub fn sin(self) -> f64 {
        let ix = f64::high_word(self) & 0x7fffffff;
        if ix <= 0x3fe921fb {
            // |x| <= pi/4
            if ix < 0x3e500000 {
                return self;
            }
            return f64::kernel_sin(self, 0.0, false);
        }
        if ix >= 0x7ff00000 {
            return self - self;
        }
        let (n, y0, y1) = f64::rem_pio2(self);
        match n & 3 {
            0 => f64::kernel_sin(y0, y1, true),
            1 => f64::kernel_cos(y0, y1),
            2 => -f64::kernel_sin(y0, y1, true),
            _ => -f64::kernel_cos(y0, y1),
        }
    }

    /// The cosine (in radians).
    pub fn cos(self) -> f64 {
        let ix = f64::high_word(self) & 0x7fffffff;
        if ix <= 0x3fe921fb {
            if ix < 0x3e46a09e {
                return 1.0;
            }
            return f64::kernel_cos(self, 0.0);
        }
        if ix >= 0x7ff00000 {
            return self - self;
        }
        let (n, y0, y1) = f64::rem_pio2(self);
        match n & 3 {
            0 => f64::kernel_cos(y0, y1),
            1 => -f64::kernel_sin(y0, y1, true),
            2 => -f64::kernel_cos(y0, y1),
            _ => f64::kernel_sin(y0, y1, true),
        }
    }

    /// The sine and the cosine, together.
    pub fn sin_cos(self) -> (f64, f64) {
        (self.sin(), self.cos())
    }

    /// The tangent (in radians).
    pub fn tan(self) -> f64 {
        let ix = f64::high_word(self) & 0x7fffffff;
        if ix <= 0x3fe921fb {
            // |x| <= pi/4
            if ix < 0x3e400000 {
                // |x| < 2^-27
                return self;
            }
            return f64::kernel_tan(self, 0.0, false);
        }
        if ix >= 0x7ff00000 {
            // Infinite or NaN
            return self - self;
        }
        let (n, y0, y1) = f64::rem_pio2(self);
        f64::kernel_tan(y0, y1, n & 1 == 1)
    }

    /// The arcsine, in radians in `[-pi/2, pi/2]`; NaN outside `[-1, 1]`.
    pub fn asin(self) -> f64 {
        let hx = f64::high_word(self);
        let ix = hx & 0x7fffffff;
        let pio2_hi = 1.57079632679489655800e+00;
        let pio2_lo = 6.12323399573676603587e-17;
        if ix >= 0x3ff00000 {
            if ix - 0x3ff00000 == 0 && f64::low_word(self) == 0 {
                return self * pio2_hi + 7.52316384526264005099e-37;
            }
            return (self - self) / (self - self);
        }
        if ix < 0x3fe00000 {
            if ix < 0x3e500000 && ix >= 0x00100000 {
                return self;
            }
            return self + self * f64::asin_ratio(self * self);
        }
        let z = (1.0 - self.abs()) * 0.5;
        let s = z.sqrt();
        let r = f64::asin_ratio(z);
        let x = if ix >= 0x3fef3333 {
            pio2_hi - (2.0 * (s + s * r) - pio2_lo)
        } else {
            let f = f64::clear_low_word(s);
            let c = (z - f * f) / (s + f);
            0.5 * pio2_hi - (2.0 * s * r - (pio2_lo - 2.0 * c) - (0.5 * pio2_hi - 2.0 * f))
        };
        if hx >> 31 == 1 { -x } else { x }
    }

    /// The arccosine, in radians in `[0, pi]`; NaN outside `[-1, 1]`.
    pub fn acos(self) -> f64 {
        let hx = f64::high_word(self);
        let ix = hx & 0x7fffffff;
        let pio2_hi = 1.57079632679489655800e+00;
        let pio2_lo = 6.12323399573676603587e-17;
        if ix >= 0x3ff00000 {
            if ix - 0x3ff00000 == 0 && f64::low_word(self) == 0 {
                if hx >> 31 == 1 {
                    return 2.0 * pio2_hi + 7.52316384526264005099e-37;
                }
                return 0.0;
            }
            return (self - self) / (self - self);
        }
        if ix < 0x3fe00000 {
            if ix <= 0x3c600000 {
                return pio2_hi + 7.52316384526264005099e-37;
            }
            return pio2_hi - (self - (pio2_lo - self * f64::asin_ratio(self * self)));
        }
        if hx >> 31 == 1 {
            let z = (1.0 + self) * 0.5;
            let s = z.sqrt();
            let w = f64::asin_ratio(z) * s - pio2_lo;
            return 2.0 * (pio2_hi - (s + w));
        }
        let z = (1.0 - self) * 0.5;
        let s = z.sqrt();
        let df = f64::clear_low_word(s);
        let c = (z - df * df) / (s + df);
        let w = f64::asin_ratio(z) * s + c;
        2.0 * (df + w)
    }

    /// The arctangent, in radians in `[-pi/2, pi/2]`.
    pub fn atan(self) -> f64 {
        let hx = f64::high_word(self);
        let ix = hx & 0x7fffffff;
        let negative = hx >> 31 == 1;
        if ix >= 0x44100000 {
            // |x| >= 2^66
            if self != self {
                return self;
            }
            let z = f64::atan_hi(3) + 7.52316384526264005099e-37;
            return if negative { -z } else { z };
        }
        let mut x = self;
        let mut id = -1;
        if ix < 0x3fdc0000 {
            // |x| < 0.4375
            if ix < 0x3e400000 {
                return self;
            }
        } else {
            x = self.abs();
            if ix < 0x3ff30000 {
                if ix < 0x3fe60000 {
                    id = 0;
                    x = (2.0 * x - 1.0) / (2.0 + x);
                } else {
                    id = 1;
                    x = (x - 1.0) / (x + 1.0);
                }
            } else if ix < 0x40038000 {
                id = 2;
                x = (x - 1.5) / (1.0 + 1.5 * x);
            } else {
                id = 3;
                x = -1.0 / x;
            }
        }
        let z = x * x;
        let w = z * z;
        let s1 = z
            * (3.33333333333329318027e-01
                + w * (1.42857142725034663711e-01
                    + w * (9.09088713343650656196e-02
                        + w * (6.66107313738753120669e-02
                            + w * (4.97687799461593236017e-02 + w * 1.62858201153657823623e-02)))));
        let s2 = w
            * (-1.99999999998764832476e-01
                + w * (-1.11111104054623557880e-01
                    + w * (-7.69187620504482999495e-02
                        + w * (-5.83357013379057348645e-02 + w * -3.65315727442169155270e-02))));
        if id < 0 {
            return x - x * (s1 + s2);
        }
        let z = f64::atan_hi(id) - ((x * (s1 + s2) - f64::atan_lo(id)) - x);
        if negative { -z } else { z }
    }

    /// The angle of the point `(other, self)`, in radians in `[-pi, pi]`:
    /// `y.atan2(x)`.
    pub fn atan2(self, other: f64) -> f64 {
        let y = self;
        let x = other;
        let pi = 3.1415926535897931160e+00;
        let pi_lo = 1.2246467991473531772e-16;
        if x != x || y != y {
            return x + y;
        }
        if x == 1.0 {
            return y.atan();
        }
        let m = (y.is_sign_negative() as i32) | ((x.is_sign_negative() as i32) << 1);
        if y == 0.0 {
            return match m {
                0 | 1 => y,
                2 => pi,
                _ => -pi,
            };
        }
        if x == 0.0 {
            return if m & 1 == 1 { -pi / 2.0 } else { pi / 2.0 };
        }
        if x.is_infinite() {
            if y.is_infinite() {
                return match m {
                    0 => pi / 4.0,
                    1 => -pi / 4.0,
                    2 => 3.0 * pi / 4.0,
                    _ => -3.0 * pi / 4.0,
                };
            }
            return match m {
                0 => 0.0,
                1 => -0.0,
                2 => pi,
                _ => -pi,
            };
        }
        if y.is_infinite() {
            return if m & 1 == 1 { -pi / 2.0 } else { pi / 2.0 };
        }
        let ex = ((f64::high_word(x) >> 20) & 0x7ff) as i32;
        let ey = ((f64::high_word(y) >> 20) & 0x7ff) as i32;
        let z = if ey - ex > 64 {
            pi / 2.0 + 0.5 * pi_lo
        } else if m & 2 == 2 && ey - ex < -64 {
            0.0
        } else {
            (y / x).abs().atan()
        };
        match m {
            0 => z,
            1 => -z,
            2 => pi - (z - pi_lo),
            _ => (z - pi_lo) - pi,
        }
    }

    /// `e` to the power `self`.
    pub fn exp(self) -> f64 {
        let hx = f64::high_word(self);
        let negative = hx >> 31 == 1;
        let ahx = hx & 0x7fffffff;
        if self != self {
            return self;
        }
        if ahx >= 0x4086232b {
            if self > 709.782712893383973096 {
                return self * 8.98846567431157953865e+307;
            }
            if self < -745.13321910194110842 {
                return 0.0;
            }
        }
        let ln2_hi = 6.93147180369123816490e-01;
        let ln2_lo = 1.90821492927058770002e-10;
        let mut k = 0;
        let mut hi = self;
        let mut lo = 0.0;
        let mut x = self;
        if ahx > 0x3fd62e42 {
            // |x| > ln2 / 2
            k = if ahx >= 0x3ff0a2b2 {
                (1.44269504088896338700e+00 * self + if negative { -0.5 } else { 0.5 }) as i32
            } else if negative {
                -1
            } else {
                1
            };
            let kf = k as f64;
            hi = self - kf * ln2_hi;
            lo = kf * ln2_lo;
            x = hi - lo;
        } else if ahx <= 0x3e300000 {
            // |x| <= 2^-28
            return 1.0 + self;
        }
        let xx = x * x;
        let c = x
            - xx * (1.66666666666666019037e-01
                + xx * (-2.77777777770155933842e-03
                    + xx * (6.61375632143793436117e-05
                        + xx * (-1.65339022054652515390e-06 + xx * 4.13813679705723846039e-08))));
        let y = 1.0 + (x * c / (2.0 - c) - lo + hi);
        if k == 0 { y } else { f64::scalbn(y, k) }
    }

    /// 2 to the power `self`.
    pub fn exp2(self) -> f64 {
        if self != self {
            return self;
        }
        if self > 1024.0 {
            return self * 8.98846567431157953865e+307;
        }
        if self < -1075.0 {
            return 0.0;
        }
        let n = self.round_ties_even();
        let f = self - n;
        f64::scalbn((f * 6.93147180559945309417e-01).exp(), n as i32)
    }

    /// `e^self - 1`, accurate for `self` near zero.
    pub fn exp_m1(self) -> f64 {
        let ln2_hi = 6.93147180369123816490e-01;
        let ln2_lo = 1.90821492927058770002e-10;
        let mut x = self;
        let hx = f64::high_word(x) & 0x7fffffff;
        let negative = x.is_sign_negative();
        if hx >= 0x4043687a {
            // |x| >= 56 ln 2, or not finite
            if x != x {
                return x;
            }
            if negative {
                return -1.0;
            }
            if x > 7.09782712893383973096e+02 {
                return x * 8.98846567431157953865e+307;
            }
        }
        let mut c = 0.0;
        let mut k: i32 = 0;
        if hx > 0x3fd62e42 {
            // |x| > ln(2) / 2: reduce the argument
            let (hi, lo) = if hx < 0x3ff0a2b2 {
                // and |x| < 1.5 ln 2
                if negative {
                    k = -1;
                    (x + ln2_hi, -ln2_lo)
                } else {
                    k = 1;
                    (x - ln2_hi, ln2_lo)
                }
            } else {
                k = (1.44269504088896338700e+00 * x + if negative { -0.5 } else { 0.5 }) as i32;
                let t = k as f64;
                // t * ln2_hi is exact here.
                (x - t * ln2_hi, t * ln2_lo)
            };
            x = hi - lo;
            c = (hi - x) - lo;
        } else if hx < 0x3c900000 {
            // |x| < 2^-54
            return x;
        }
        // x is now in the primary range.
        let hfx = 0.5 * x;
        let hxs = x * hfx;
        let r1 = 1.0
            + hxs
                * (-3.33333333333331316428e-02
                    + hxs
                        * (1.58730158725481460165e-03
                            + hxs
                                * (-7.93650757867487942473e-05
                                    + hxs
                                        * (4.00821782732936239552e-06
                                            + hxs * -2.01099218183624371326e-07))));
        let t = 3.0 - r1 * hfx;
        let mut e = hxs * ((r1 - t) / (6.0 - x * t));
        if k == 0 {
            // c is 0.
            return x - (x * e - hxs);
        }
        e = x * (e - c) - c;
        e -= hxs;
        // exp(x) ~ 2^k (x_reduced - e + 1)
        if k == -1 {
            return 0.5 * (x - e) - 0.5;
        }
        if k == 1 {
            if x < -0.25 {
                return -2.0 * (e - (x + 0.5));
            }
            return 1.0 + 2.0 * (x - e);
        }
        if k < 0 || k > 56 {
            // exp(x) - 1 is close enough to exp(x).
            let y = x - e + 1.0;
            let y = if k == 1024 {
                y * 2.0 * 8.98846567431157953865e+307
            } else {
                y * f64::from_bits(((0x3ff + k) as u64) << 52)
            };
            return y - 1.0;
        }
        let twopk = f64::from_bits(((0x3ff + k) as u64) << 52);
        let uf = f64::from_bits(((0x3ff - k) as u64) << 52);
        if k < 20 {
            (x - e + (1.0 - uf)) * twopk
        } else {
            (x - (e + uf) + 1.0) * twopk
        }
    }

    /// The natural logarithm. NaN for negative numbers, `-inf` for zero.
    pub fn ln(self) -> f64 {
        let mut bits = self.to_bits();
        let mut hx = (bits >> 32) as u32;
        let mut k: i32 = 0;
        if hx < 0x00100000 || hx >> 31 == 1 {
            if bits << 1 == 0 {
                return -1.0 / (self * self);
            }
            if hx >> 31 == 1 {
                return (self - self) / 0.0;
            }
            // Subnormal: scale it up.
            k = -54;
            bits = (self * 18014398509481984.0).to_bits();
            hx = (bits >> 32) as u32;
        } else if hx >= 0x7ff00000 {
            return self;
        } else if hx == 0x3ff00000 && bits << 32 == 0 {
            return 0.0;
        }
        // Reduce x into [sqrt(2)/2, sqrt(2)].
        hx += 0x3ff00000 - 0x3fe6a09e;
        k += (hx >> 20) as i32 - 0x3ff;
        hx = (hx & 0x000fffff) + 0x3fe6a09e;
        let x = f64::from_bits(((hx as u64) << 32) | (bits & 0xffffffff));
        let f = x - 1.0;
        let hfsq = 0.5 * f * f;
        let s = f / (2.0 + f);
        let z = s * s;
        let w = z * z;
        let t1 = w * (3.999999999940941908e-01 + w * (2.222219843214978396e-01 + w * 1.531383769920937332e-01));
        let t2 = z
            * (6.666666666666735130e-01
                + w * (2.857142874366239149e-01 + w * (1.818357216161805012e-01 + w * 1.479819860511658591e-01)));
        let r = t2 + t1;
        let dk = k as f64;
        s * (hfsq + r) + dk * 1.90821492927058770002e-10 - hfsq + f + dk * 6.93147180369123816490e-01
    }

    /// The logarithm in base 2.
    pub fn log2(self) -> f64 {
        let (k, f) = match f64::log_reduce(self) {
            Ok(parts) => parts,
            Err(special) => return special,
        };
        let (hi, lo) = f64::log_1pf(f);
        let val_hi = hi * 1.44269504072144627571e+00;
        let val_lo = (lo + hi) * 1.67517131648865118353e-10 + lo * 1.44269504072144627571e+00;
        let y = k as f64;
        let w = y + val_hi;
        (val_lo + ((y - w) + val_hi)) + w
    }

    /// The logarithm in base 10.
    pub fn log10(self) -> f64 {
        let (k, f) = match f64::log_reduce(self) {
            Ok(parts) => parts,
            Err(special) => return special,
        };
        let (hi, lo) = f64::log_1pf(f);
        let val_hi = hi * 4.34294481878168880939e-01;
        let dk = k as f64;
        let y = dk * 3.01029995663611771306e-01;
        let val_lo = dk * 3.69423907715893078616e-13
            + (lo + hi) * 2.50829467116452752298e-11
            + lo * 4.34294481878168880939e-01;
        let w = y + val_hi;
        (val_lo + ((y - w) + val_hi)) + w
    }

    /// The logarithm in base `base`.
    pub fn log(self, base: f64) -> f64 {
        self.ln() / base.ln()
    }

    /// `ln(1 + self)`, accurate for `self` near zero.
    pub fn ln_1p(self) -> f64 {
        let ln2_hi = 6.93147180369123816490e-01;
        let ln2_lo = 1.90821492927058770002e-10;
        let x = self;
        let hx = f64::high_word(x);
        let mut k: i32 = 1;
        let mut c = 0.0;
        let mut f = 0.0;
        if hx < 0x3fda827a || hx >> 31 > 0 {
            // 1 + x < sqrt(2)
            if hx >= 0xbff00000 {
                // x <= -1
                if x == -1.0 {
                    return x / 0.0;
                }
                return (x - x) / 0.0;
            }
            if hx << 1 < 0x3ca00000 << 1 {
                // |x| < 2^-53
                return x;
            }
            if hx <= 0xbfd2bec4 {
                // sqrt(2)/2 <= 1 + x < sqrt(2)
                k = 0;
                f = x;
            }
        } else if hx >= 0x7ff00000 {
            return x;
        }
        if k > 0 {
            let u = 1.0 + x;
            let bits = u.to_bits();
            let hu = ((bits >> 32) as u32) + (0x3ff00000 - 0x3fe6a09e);
            k = (hu >> 20) as i32 - 0x3ff;
            // A correction term ~ ln(1 + x) - ln(u), avoiding underflow in c / u.
            if k < 54 {
                c = if k >= 2 { 1.0 - (u - x) } else { x - (u - 1.0) };
                c /= u;
            }
            // Reduce u into [sqrt(2)/2, sqrt(2)].
            let hu = (hu & 0x000fffff) + 0x3fe6a09e;
            f = f64::from_bits(((hu as u64) << 32) | (bits & 0xffffffff)) - 1.0;
        }
        let hfsq = 0.5 * f * f;
        let s = f / (2.0 + f);
        let z = s * s;
        let w = z * z;
        let t1 = w
            * (3.999999999940941908e-01
                + w * (2.222219843214978396e-01 + w * 1.531383769920937332e-01));
        let t2 = z
            * (6.666666666666735130e-01
                + w
                    * (2.857142874366239149e-01
                        + w * (1.818357216161805012e-01 + w * 1.479819860511658591e-01)));
        let r = t2 + t1;
        let dk = k as f64;
        s * (hfsq + r) + (dk * ln2_lo + c) - hfsq + f + dk * ln2_hi
    }

    /// `self` to the power `n`.
    pub fn powf(self, n: f64) -> f64 {
        let (x, y) = (self, n);
        let huge = 1.0e300;
        let tiny = 1.0e-300;
        let ivln2 = 1.44269504088896338700e+00;
        let ivln2_h = 1.44269502162933349609e+00;
        let ivln2_l = 1.92596299112661746887e-08;
        let hx = (x.to_bits() >> 32) as i32;
        let lx = x.to_bits() as u32;
        let hy = (y.to_bits() >> 32) as i32;
        let ly = y.to_bits() as u32;
        let mut ix = hx & 0x7fffffff;
        let iy = hy & 0x7fffffff;
        // y == 0: x^0 = 1, even for NaN
        if (iy as u32) | ly == 0 {
            return 1.0;
        }
        // 1^y = 1, even for NaN
        if hx == 0x3ff00000 && lx == 0 {
            return 1.0;
        }
        // NaN if either argument is NaN
        if ix > 0x7ff00000
            || (ix == 0x7ff00000 && lx != 0)
            || iy > 0x7ff00000
            || (iy == 0x7ff00000 && ly != 0)
        {
            return x + y;
        }
        // For x < 0: 0 if y isn't an integer, 1 if it's odd, 2 if even.
        let mut yisint = 0;
        if hx < 0 {
            if iy >= 0x43400000 {
                yisint = 2;
            } else if iy >= 0x3ff00000 {
                let k = (iy >> 20) - 0x3ff;
                if k > 20 {
                    let j = (ly >> ((52 - k) as u32)) as i32;
                    if j << ((52 - k) as u32) == ly as i32 {
                        yisint = 2 - (j & 1);
                    }
                } else if ly == 0 {
                    let j = iy >> ((20 - k) as u32);
                    if j << ((20 - k) as u32) == iy {
                        yisint = 2 - (j & 1);
                    }
                }
            }
        }
        if ly == 0 {
            if iy == 0x7ff00000 {
                // y is +-inf
                return if (ix - 0x3ff00000) | (lx as i32) == 0 {
                    // (-1)^+-inf is 1
                    1.0
                } else if ix >= 0x3ff00000 {
                    if hy >= 0 { y } else { 0.0 }
                } else if hy >= 0 {
                    0.0
                } else {
                    -y
                };
            }
            if iy == 0x3ff00000 {
                // y is +-1
                return if hy >= 0 { x } else { 1.0 / x };
            }
            if hy == 0x40000000 {
                return x * x;
            }
            if hy == 0x3fe00000 && hx >= 0 {
                // y is 0.5 and x >= +0
                return x.sqrt();
            }
        }
        let mut ax = x.abs();
        if lx == 0 && (ix == 0x7ff00000 || ix == 0 || ix == 0x3ff00000) {
            // x is +-0, +-inf or +-1
            let mut z = if hy < 0 { 1.0 / ax } else { ax };
            if hx < 0 {
                if (ix - 0x3ff00000) | yisint == 0 {
                    // (-1)^non-integer is NaN
                    z = (z - z) / (z - z);
                } else if yisint == 1 {
                    z = -z;
                }
            }
            return z;
        }
        let mut s = 1.0;
        if hx < 0 {
            if yisint == 0 {
                // (x < 0)^non-integer is NaN
                return (x - x) / (x - x);
            }
            if yisint == 1 {
                s = -1.0;
            }
        }
        let mut t1 = 0.0;
        let mut t2 = 0.0;
        if iy > 0x41e00000 {
            // |y| > 2^31
            if iy > 0x43f00000 {
                // |y| > 2^64: overflows or underflows
                if ix <= 0x3fefffff {
                    return if hy < 0 { huge * huge } else { tiny * tiny };
                }
                if ix >= 0x3ff00000 {
                    return if hy > 0 { huge * huge } else { tiny * tiny };
                }
            }
            if ix < 0x3fefffff {
                return if hy < 0 { s * huge * huge } else { s * tiny * tiny };
            }
            if ix > 0x3ff00000 {
                return if hy > 0 { s * huge * huge } else { s * tiny * tiny };
            }
            // |1 - x| <= 2^-20: ln(x) is x - x^2/2 + x^3/3 - x^4/4
            let t = ax - 1.0;
            let w = (t * t) * (0.5 - t * (0.3333333333333333333333 - t * 0.25));
            let u = ivln2_h * t;
            let v = t * ivln2_l - w * ivln2;
            t1 = f64::clear_low_word(u + v);
            t2 = v - (t1 - u);
        } else {
            let mut n = 0;
            if ix < 0x00100000 {
                // Subnormal x: scale up.
                ax *= 9007199254740992.0;
                n -= 53;
                ix = f64::high_word(ax) as i32;
            }
            n += (ix >> 20) - 0x3ff;
            let j = ix & 0x000fffff;
            // Normalize ix into [1, sqrt(3/2)] or [sqrt(3/2), sqrt(3)).
            ix = j | 0x3ff00000;
            let k = if j <= 0x3988e {
                // |x| < sqrt(3/2)
                0
            } else if j < 0xbb67a {
                // |x| < sqrt(3)
                1
            } else {
                n += 1;
                ix -= 0x00100000;
                0
            };
            ax = f64::with_high_word(ax, ix as u32);
            let bp = if k == 1 { 1.5 } else { 1.0 };
            let dp_h = if k == 1 { 5.84962487220764160156e-01 } else { 0.0 };
            let dp_l = if k == 1 { 1.35003920212974897128e-08 } else { 0.0 };
            // ss = s_h + s_l = (x - 1) / (x + 1) or (x - 1.5) / (x + 1.5)
            let u = ax - bp;
            let v = 1.0 / (ax + bp);
            let ss = u * v;
            let s_h = f64::clear_low_word(ss);
            // t_h = ax + bp, high part
            let t_h = f64::with_high_word(
                0.0,
                (((ix as u32) >> 1) | 0x20000000) + 0x00080000 + ((k as u32) << 18),
            );
            let t_l = ax - (t_h - bp);
            let s_l = v * ((u - s_h * t_h) - s_h * t_l);
            // ln(ax)
            let s2 = ss * ss;
            let mut r = s2
                * s2
                * (5.99999999999994648725e-01
                    + s2 * (4.28571428578550184252e-01
                        + s2 * (3.33333329818377432918e-01
                            + s2 * (2.72728123808534006489e-01
                                + s2 * (2.30660745775561754067e-01
                                    + s2 * 2.06975017800338417784e-01)))));
            r += s_l * (s_h + ss);
            let s2 = s_h * s_h;
            let t_h = f64::clear_low_word(3.0 + s2 + r);
            let t_l = r - ((t_h - 3.0) - s2);
            // u + v = ss * (1 + ...)
            let u = s_h * t_h;
            let v = s_l * t_h + t_l * ss;
            // 2 / (3 ln 2) * (ss + ...)
            let p_h = f64::clear_low_word(u + v);
            let p_l = v - (p_h - u);
            let z_h = 9.61796700954437255859e-01 * p_h;
            let z_l = -7.02846165095275826516e-09 * p_h + p_l * 9.61796693925975554329e-01 + dp_l;
            // log2(ax) = (ss + ..) * 2 / (3 ln 2) = n + dp_h + z_h + z_l
            let t = n as f64;
            t1 = f64::clear_low_word(((z_h + z_l) + dp_h) + t);
            t2 = z_l - (((t1 - t) - dp_h) - z_h);
        }
        // Split y into y1 + y2 and compute (y1 + y2) * (t1 + t2).
        let y1 = f64::clear_low_word(y);
        let p_l = (y - y1) * t1 + y * t2;
        let mut p_h = y1 * t1;
        let z = p_l + p_h;
        let j = (z.to_bits() >> 32) as i32;
        let i = z.to_bits() as i32;
        if j >= 0x40900000 {
            // z >= 1024
            if (j - 0x40900000) | i != 0 {
                return s * huge * huge;
            }
            if p_l + 8.0085662595372944372e-017 > z - p_h {
                return s * huge * huge;
            }
        } else if (j & 0x7fffffff) >= 0x4090cc00 {
            // z <= -1075
            if ((j as u32) - 0xc090cc00) | (i as u32) != 0 {
                return s * tiny * tiny;
            }
            if p_l <= z - p_h {
                return s * tiny * tiny;
            }
        }
        // 2^(p_h + p_l)
        let i = j & 0x7fffffff;
        let mut k = (i >> 20) - 0x3ff;
        let mut n = 0;
        if i > 0x3fe00000 {
            // |z| > 0.5: n = [z + 0.5]
            n = j + (0x00100000 >> ((k + 1) as u32));
            k = ((n & 0x7fffffff) >> 20) - 0x3ff;
            let t = f64::with_high_word(0.0, (n & !(0x000fffff >> (k as u32))) as u32);
            n = ((n & 0x000fffff) | 0x00100000) >> ((20 - k) as u32);
            if j < 0 {
                n = -n;
            }
            p_h -= t;
        }
        let t = f64::clear_low_word(p_l + p_h);
        let u = t * 6.93147182464599609375e-01;
        let v = (p_l - (t - p_h)) * 6.93147180559945286227e-01 + t * -1.90465429995776804525e-09;
        let mut z = u + v;
        let w = v - (z - u);
        let t = z * z;
        let t1 = z
            - t * (1.66666666666666019037e-01
                + t * (-2.77777777770155933842e-03
                    + t * (6.61375632143793436117e-05
                        + t * (-1.65339022054652515390e-06 + t * 4.13813679705723846039e-08))));
        let r = (z * t1) / (t1 - 2.0) - (w + z * w);
        z = 1.0 - (r - z);
        let j = f64::high_word(z) as i32 + (n << 20);
        if j >> 20 <= 0 {
            // Subnormal result
            z = f64::scalbn(z, n);
        } else {
            z = f64::with_high_word(z, j as u32);
        }
        s * z
    }

    /// The cube root.
    pub fn cbrt(self) -> f64 {
        let bits = self.to_bits();
        let mut hx = ((bits >> 32) as u32) & 0x7fffffff;
        if hx >= 0x7ff00000 {
            return self + self;
        }
        let sign = bits & 0x8000000000000000;
        if hx < 0x00100000 {
            let scaled = (self * 18014398509481984.0).to_bits();
            hx = ((scaled >> 32) as u32) & 0x7fffffff;
            if hx == 0 {
                return self;
            }
            hx = hx / 3 + 696219795;
        } else {
            hx = hx / 3 + 715094163;
        }
        let mut t = f64::from_bits(sign | ((hx as u64) << 32));
        let r = (t * t) * (t / self);
        t = t * ((1.87595182427177009643 + r * (-1.88497979543377169875 + r * 1.621429720105354466140))
            + ((r * r) * r) * (-0.758397934778766047437 + r * 0.145996192886612446982));
        t = f64::from_bits((t.to_bits() + 0x80000000) & 0xffffffffc0000000);
        let s = t * t;
        let r = self / s;
        let w = t + t;
        let r = (r - t) / (w + r);
        t + t * r
    }

    /// The length of the hypotenuse: `sqrt(self^2 + other^2)`, without
    /// overflowing in between.
    pub fn hypot(self, other: f64) -> f64 {
        // Arrange |x| >= |y|.
        let mut ux = self.to_bits() & 0x7fffffffffffffff;
        let mut uy = other.to_bits() & 0x7fffffffffffffff;
        if ux < uy {
            let t = ux;
            ux = uy;
            uy = t;
        }
        let ex = (ux >> 52) as i64;
        let ey = (uy >> 52) as i64;
        let mut x = f64::from_bits(ux);
        let mut y = f64::from_bits(uy);
        // hypot(inf, nan) is inf.
        if ey == 0x7ff {
            return y;
        }
        if ex == 0x7ff || uy == 0 {
            return x;
        }
        if ex - ey > 64 {
            return x + y;
        }
        // Scale so that the squares neither overflow nor underflow.
        let mut z = 1.0;
        if ex > 0x3ff + 510 {
            z = f64::from_bits(0x6bb0000000000000);
            x *= f64::from_bits(0x1430000000000000);
            y *= f64::from_bits(0x1430000000000000);
        } else if ey < 0x3ff - 450 {
            z = f64::from_bits(0x1430000000000000);
            x *= f64::from_bits(0x6bb0000000000000);
            y *= f64::from_bits(0x6bb0000000000000);
        }
        let (hx, lx) = f64::exact_square(x);
        let (hy, ly) = f64::exact_square(y);
        z * (ly + lx + hy + hx).sqrt()
    }

    /// The hyperbolic sine.
    pub fn sinh(self) -> f64 {
        let h = if self.is_sign_negative() { -0.5 } else { 0.5 };
        let a = self.abs();
        let w = f64::high_word(a);
        if w < 0x40862e42 {
            // |x| < ln(f64::MAX)
            let t = a.exp_m1();
            if w < 0x3ff00000 {
                if w < 0x3ff00000 - (26 << 20) {
                    return self;
                }
                return h * (2.0 * t - t * t / (t + 1.0));
            }
            return h * (t + t / (t + 1.0));
        }
        // |x| > ln(f64::MAX), or NaN
        2.0 * h * f64::half_exp_large(a)
    }

    /// The hyperbolic cosine.
    pub fn cosh(self) -> f64 {
        let x = self.abs();
        let w = f64::high_word(x);
        if w < 0x3fe62e42 {
            // |x| < ln(2)
            if w < 0x3ff00000 - (26 << 20) {
                return 1.0;
            }
            let t = x.exp_m1();
            return 1.0 + t * t / (2.0 * (1.0 + t));
        }
        if w < 0x40862e42 {
            // |x| < ln(f64::MAX)
            let t = x.exp();
            return 0.5 * (t + 1.0 / t);
        }
        // |x| > ln(f64::MAX), or NaN
        f64::half_exp_large(x)
    }

    /// The hyperbolic tangent.
    pub fn tanh(self) -> f64 {
        let x = self.abs();
        let w = f64::high_word(x);
        let t = if w > 0x3fe193ea {
            // |x| > ln(3)/2 ~= 0.5493, or NaN
            if w > 0x40340000 {
                // |x| > 20, or NaN
                1.0 - 0.0 / x
            } else {
                1.0 - 2.0 / ((2.0 * x).exp_m1() + 2.0)
            }
        } else if w > 0x3fd058ae {
            // |x| > ln(5/3)/2 ~= 0.2554
            let t = (2.0 * x).exp_m1();
            t / (t + 2.0)
        } else if w >= 0x00100000 {
            // |x| >= 0x1p-1022
            let t = (-2.0 * x).exp_m1();
            -t / (t + 2.0)
        } else {
            // |x| is subnormal
            x
        };
        if self.is_sign_negative() { -t } else { t }
    }

    // `asinh` and `atanh` use the same formulas as Rust's standard library
    // (which writes them itself), so results match it.

    /// The inverse hyperbolic sine.
    pub fn asinh(self) -> f64 {
        let e = (self.to_bits() >> 52) & 0x7ff;
        let x = self.abs();
        let r = if e >= 0x3ff + 26 {
            // |x| >= 0x1p26, infinite or NaN
            x.ln() + 6.93147180559945309417e-01
        } else if e >= 0x3ff + 1 {
            // |x| >= 2
            (2.0 * x + 1.0 / ((x * x + 1.0).sqrt() + x)).ln()
        } else if e >= 0x3ff - 26 {
            // |x| >= 0x1p-26
            (x + x * x / ((x * x + 1.0).sqrt() + 1.0)).ln_1p()
        } else {
            x
        };
        if self.is_sign_negative() { -r } else { r }
    }

    /// The inverse hyperbolic cosine; NaN below 1.
    pub fn acosh(self) -> f64 {
        // x < 1 gives NaN through `ln_1p`, `ln` and `sqrt`.
        let e = (self.to_bits() >> 52) & 0x7ff;
        let x = self;
        if e < 0x3ff + 1 {
            // |x| < 2
            return (x - 1.0 + ((x - 1.0) * (x - 1.0) + 2.0 * (x - 1.0)).sqrt()).ln_1p();
        }
        if e < 0x3ff + 26 {
            // |x| < 0x1p26
            return (2.0 * x - 1.0 / (x + (x * x - 1.0).sqrt())).ln();
        }
        // |x| >= 0x1p26, or NaN
        x.ln() + 6.93147180559945309417e-01
    }

    /// The inverse hyperbolic tangent; NaN outside `[-1, 1]`.
    pub fn atanh(self) -> f64 {
        let e = (self.to_bits() >> 52) & 0x7ff;
        let y = self.abs();
        let r = if e < 0x3ff - 1 {
            if e < 0x3ff - 32 {
                // |x| < 0x1p-32
                y
            } else {
                // |x| < 0.5
                0.5 * (2.0 * y + 2.0 * y * y / (1.0 - y)).ln_1p()
            }
        } else {
            // Avoids overflow.
            0.5 * (2.0 * (y / (1.0 - y))).ln_1p()
        };
        if self.is_sign_negative() { -r } else { r }
    }

    // ---- Helpers ---------------------------------------------------------

    fn high_word(x: f64) -> u32 {
        (x.to_bits() >> 32) as u32
    }

    fn low_word(x: f64) -> u32 {
        x.to_bits() as u32
    }

    fn clear_low_word(x: f64) -> f64 {
        f64::from_bits(x.to_bits() & 0xffffffff00000000)
    }

    /// `x` with its high word replaced by `hi`.
    fn with_high_word(x: f64, hi: u32) -> f64 {
        f64::from_bits(((hi as u64) << 32) | (x.to_bits() & 0xffffffff))
    }

    /// `exp(x) / 2` for x >= ln(f64::MAX), where `exp(x)` overflows.
    fn half_exp_large(x: f64) -> f64 {
        // 2043 ln 2: k is odd, and `scale * scale` alone would overflow.
        let scale = f64::from_bits(((0x3ff + 2043 / 2) as u64) << 52);
        (x - f64::from_bits(0x40962066151add8b)).exp() * scale * scale
    }

    /// `x * x` as a sum of two numbers, exactly.
    fn exact_square(x: f64) -> (f64, f64) {
        let xc = x * 134217729.0;
        let xh = x - xc + xc;
        let xl = x - xh;
        let hi = x * x;
        (hi, xh * xh - hi + 2.0 * xh * xl + xl * xl)
    }

    /// `x = 2^k (1 + f)` with `1 + f` in [sqrt(2)/2, sqrt(2)], or the
    /// result for 0, negative numbers, infinity, NaN and 1.
    fn log_reduce(x: f64) -> Result<(i32, f64), f64> {
        let mut x = x;
        let mut bits = x.to_bits();
        let mut hx = (bits >> 32) as u32;
        let mut k: i32 = 0;
        if hx < 0x00100000 || hx >> 31 > 0 {
            if bits << 1 == 0 {
                // ln(+-0) = -inf
                return Err(-1.0 / (x * x));
            }
            if hx >> 31 > 0 {
                // ln(negative) = NaN
                return Err((x - x) / 0.0);
            }
            // Subnormal: scale up.
            k -= 54;
            x *= 18014398509481984.0;
            bits = x.to_bits();
            hx = (bits >> 32) as u32;
        } else if hx >= 0x7ff00000 {
            return Err(x);
        } else if hx == 0x3ff00000 && bits << 32 == 0 {
            return Err(0.0);
        }
        hx += 0x3ff00000 - 0x3fe6a09e;
        k += (hx >> 20) as i32 - 0x3ff;
        hx = (hx & 0x000fffff) + 0x3fe6a09e;
        Ok((k, f64::from_bits(((hx as u64) << 32) | (bits & 0xffffffff)) - 1.0))
    }

    /// `ln(1 + f)` as `hi + lo`, with `hi` exact in its high word (for
    /// `log2` and `log10`).
    fn log_1pf(f: f64) -> (f64, f64) {
        let hfsq = 0.5 * f * f;
        let s = f / (2.0 + f);
        let z = s * s;
        let w = z * z;
        let t1 = w
            * (3.999999999940941908e-01
                + w * (2.222219843214978396e-01 + w * 1.531383769920937332e-01));
        let t2 = z
            * (6.666666666666735130e-01
                + w
                    * (2.857142874366239149e-01
                        + w * (1.818357216161805012e-01 + w * 1.479819860511658591e-01)));
        let r = t2 + t1;
        let hi = f64::clear_low_word(f - hfsq);
        (hi, f - hi - hfsq + s * (hfsq + r))
    }

    /// The tangent on [-pi/4, pi/4] of `x + y` (`y` is the tail of an
    /// argument reduction), or `-1 / tan` if `odd`.
    fn kernel_tan(x: f64, y: f64, odd: bool) -> f64 {
        let pio4 = 7.85398163397448278999e-01;
        let pio4_lo = 3.06161699786838301793e-17;
        let hx = f64::high_word(x);
        let big = (hx & 0x7fffffff) >= 0x3fe59428;
        let negative = hx >> 31 != 0;
        let mut x = x;
        let mut y = y;
        if big {
            // |x| >= 0.6744
            if negative {
                x = -x;
                y = -y;
            }
            x = (pio4 - x) + (pio4_lo - y);
            y = 0.0;
        }
        let z = x * x;
        let w = z * z;
        let r = 1.33333333333201242699e-01
            + w * (2.18694882948595424599e-02
                + w * (3.59207910759131235356e-03
                    + w * (5.88041240820264096874e-04
                        + w * (7.81794442939557092300e-05 + w * -1.85586374855275456654e-05))));
        let v = z
            * (5.39682539762260521377e-02
                + w * (8.86323982359930005737e-03
                    + w * (1.45620945432529025516e-03
                        + w * (2.46463134818469906812e-04
                            + w * (7.14072491382608190305e-05 + w * 2.59073051863633712884e-05)))));
        let s = z * x;
        let r = y + z * (s * (r + v) + y) + s * 3.33333333333334091986e-01;
        let w = x + r;
        if big {
            let s = if odd { -1.0 } else { 1.0 };
            let v = s - 2.0 * (x + (r - w * w / (w + s)));
            return if negative { -v } else { v };
        }
        if !odd {
            return w;
        }
        // -1 / (x + r), computed accurately.
        let w0 = f64::clear_low_word(w);
        let v = r - (w0 - x);
        let a = -1.0 / w;
        let a0 = f64::clear_low_word(a);
        a0 + a * (1.0 + a0 * w0 + a0 * v)
    }

    /// `x * 2^n`.
    fn scalbn(x: f64, n: i32) -> f64 {
        let mut y = x;
        let mut n = n;
        if n > 1023 {
            y = y * 8.98846567431157953865e+307;
            n -= 1023;
            if n > 1023 {
                y = y * 8.98846567431157953865e+307;
                n -= 1023;
                if n > 1023 {
                    n = 1023;
                }
            }
        } else if n < -1022 {
            // 2^-1022 * 2^53
            y = y * 2.00416836000897277800e-292;
            n += 1022 - 53;
            if n < -1022 {
                y = y * 2.00416836000897277800e-292;
                n += 1022 - 53;
                if n < -1022 {
                    n = -1022;
                }
            }
        }
        y * f64::from_bits(((0x3ff + n) as u64) << 52)
    }

    /// `x` as `n * pi/2 + (y0 + y1)`, with `|y0 + y1| <= pi/4`.
    fn rem_pio2(x: f64) -> (i32, f64, f64) {
        let ix = f64::high_word(x) & 0x7fffffff;
        if ix >= 0x413921fb {
            // |x| >= 2^20 * pi/2: Payne-Hanek, with pi/2's bits.
            return f64::rem_pio2_large(x, ix);
        }
        // |x| < 2^20 * pi/2
        let f = x * 6.36619772367581382433e-01 + 6755399441055744.0 - 6755399441055744.0;
        let n = (f - 4.0 * (f * 0.25).floor()) as i32;
        let mut r = x - f * 1.57079632673412561417e+00;
        let mut w = f * 6.07710050650619224932e-11;
        let mut y0 = r - w;
        let ex = (ix >> 20) as i32;
        let ey = ((f64::high_word(y0) >> 20) & 0x7ff) as i32;
        if ex - ey > 16 {
            let t = r;
            w = f * 6.07710050630396597660e-11;
            r = t - w;
            w = f * 2.02226624879595063154e-21 - ((t - r) - w);
            y0 = r - w;
            let ey = ((f64::high_word(y0) >> 20) & 0x7ff) as i32;
            if ex - ey > 49 {
                let t = r;
                w = f * 2.02226624871116645580e-21;
                r = t - w;
                w = f * 8.47842766036889956997e-32 - ((t - r) - w);
                y0 = r - w;
            }
        }
        let y1 = (r - y0) - w;
        (n, y0, y1)
    }

    /// `rem_pio2` for large `|x|` (FreeBSD's `__rem_pio2_large`, for
    /// double precision): `x` in 24-bit chunks against 2/pi's bits.
    fn rem_pio2_large(x: f64, ix: u32) -> (i32, f64, f64) {
        if ix >= 0x7ff00000 {
            // inf or NaN
            let y0 = x - x;
            return (0, y0, y0);
        }
        let x1p24 = 16777216.0;
        let x1p_24 = 5.9604644775390625e-8;
        // z = scalbn(|x|, -ilogb(x) + 23), in three 24-bit chunks.
        let mut ui = x.to_bits();
        ui = ui & (18446744073709551615u64 >> 12);
        ui = ui | ((0x3ff + 23) << 52);
        let mut z = f64::from_bits(ui);
        let mut tx = [0.0f64; 3];
        let mut i = 0;
        while i < 2 {
            tx[i] = z as i32 as f64;
            z = (z - tx[i]) * x1p24;
            i += 1;
        }
        tx[2] = z;
        let mut nx = 3;
        while nx > 1 && tx[nx - 1] == 0.0 {
            nx -= 1;
        }
        let e0 = ((ix as i32) >> 20) - (0x3ff + 23);
        let mut f = [0.0f64; 20];
        let mut fq = [0.0f64; 20];
        let mut q = [0.0f64; 20];
        let mut iq = [0i32; 20];
        let jk: usize = 4;
        let jp = jk;
        let jx = nx - 1;
        let mut jv = (e0 - 3) / 24;
        if jv < 0 {
            jv = 0;
        }
        let mut q0 = e0 - 24 * (jv + 1);
        let jv = jv as usize;
        let mut j = (jv as i32) - (jx as i32);
        let m = jx + jk;
        let mut i = 0;
        while i <= m {
            f[i] = if j < 0 { 0.0 } else { __REM_PIO2_IPIO2[j as usize] as f64 };
            j += 1;
            i += 1;
        }
        let mut i = 0;
        while i <= jk {
            let mut fw = 0.0;
            let mut j = 0;
            while j <= jx {
                fw += tx[j] * f[jx + i - j];
                j += 1;
            }
            q[i] = fw;
            i += 1;
        }
        let mut jz = jk;
        let mut n: i32;
        let mut ih: i32;
        loop {
            // Distill q[] into iq[], reversed.
            let mut i: i32 = 0;
            z = q[jz];
            let mut j = jz;
            while j >= 1 {
                let fw = (x1p_24 * z) as i32 as f64;
                iq[i as usize] = (z - x1p24 * fw) as i32;
                z = q[j - 1] + fw;
                i += 1;
                j -= 1;
            }
            z = f64::scalbn(z, q0);
            z -= 8.0 * (z * 0.125).floor();
            n = z as i32;
            z -= n as f64;
            ih = 0;
            if q0 > 0 {
                i = iq[jz - 1] >> (24 - q0);
                n += i;
                iq[jz - 1] -= i << (24 - q0);
                ih = iq[jz - 1] >> (23 - q0);
            } else if q0 == 0 {
                ih = iq[jz - 1] >> 23;
            } else if z >= 0.5 {
                ih = 2;
            }
            if ih > 0 {
                n += 1;
                let mut carry = 0;
                let mut i = 0;
                while i < jz {
                    let j = iq[i];
                    if carry == 0 {
                        if j != 0 {
                            carry = 1;
                            iq[i] = 0x1000000 - j;
                        }
                    } else {
                        iq[i] = 0xffffff - j;
                    }
                    i += 1;
                }
                if q0 == 1 {
                    iq[jz - 1] &= 0x7fffff;
                } else if q0 == 2 {
                    iq[jz - 1] &= 0x3fffff;
                }
                if ih == 2 {
                    z = 1.0 - z;
                    if carry != 0 {
                        z -= f64::scalbn(1.0, q0);
                    }
                }
            }
            // Recompute with more terms if needed.
            if z == 0.0 {
                let mut j = 0;
                let mut i = jz - 1;
                while i >= jk {
                    j |= iq[i];
                    if i == 0 {
                        break;
                    }
                    i -= 1;
                }
                if j == 0 {
                    let mut k = 1;
                    while iq[jk - k] == 0 {
                        k += 1;
                    }
                    let mut i = jz + 1;
                    while i <= jz + k {
                        f[jx + i] = __REM_PIO2_IPIO2[jv + i] as f64;
                        let mut fw = 0.0;
                        let mut j = 0;
                        while j <= jx {
                            fw += tx[j] * f[jx + i - j];
                            j += 1;
                        }
                        q[i] = fw;
                        i += 1;
                    }
                    jz += k;
                    continue;
                }
            }
            break;
        }
        // Chop off zero terms.
        if z == 0.0 {
            jz -= 1;
            q0 -= 24;
            while iq[jz] == 0 {
                jz -= 1;
                q0 -= 24;
            }
        } else {
            z = f64::scalbn(z, -q0);
            if z >= x1p24 {
                let fw = (x1p_24 * z) as i32 as f64;
                iq[jz] = (z - x1p24 * fw) as i32;
                jz += 1;
                q0 += 24;
                iq[jz] = fw as i32;
            } else {
                iq[jz] = z as i32;
            }
        }
        // The integer chunks as floating point.
        let mut fw = f64::scalbn(1.0, q0);
        let mut i = jz as i32;
        while i >= 0 {
            q[i as usize] = fw * (iq[i as usize] as f64);
            fw *= x1p_24;
            i -= 1;
        }
        // PIo2[0..=jp] * q[jz..=0]
        let mut i = jz as i32;
        while i >= 0 {
            let iu = i as usize;
            let mut fw = 0.0;
            let mut k = 0;
            while k <= jp && k <= jz - iu {
                fw += __REM_PIO2_PIO2[k] * q[iu + k];
                k += 1;
            }
            fq[jz - iu] = fw;
            i -= 1;
        }
        // Compress fq[] into y0, y1.
        let mut fw = 0.0;
        let mut i = jz as i32;
        while i >= 0 {
            fw += fq[i as usize];
            i -= 1;
        }
        let y0 = if ih == 0 { fw } else { -fw };
        fw = fq[0] - fw;
        let mut i = 1;
        while i <= jz {
            fw += fq[i];
            i += 1;
        }
        let y1 = if ih == 0 { fw } else { -fw };
        let n = n & 7;
        if x < 0.0 { (-n, -y0, -y1) } else { (n, y0, y1) }
    }

    /// The sine on `[-pi/4, pi/4]` of `x + y` (`y` the tail of `x`, used
    /// when `has_tail`).
    fn kernel_sin(x: f64, y: f64, has_tail: bool) -> f64 {
        let z = x * x;
        let w = z * z;
        let r = 8.33333333332248946124e-03
            + z * (-1.98412698298579493134e-04 + z * 2.75573137070700676789e-06)
            + z * w * (-2.50507602534068634195e-08 + z * 1.58969099521155010221e-10);
        let v = z * x;
        if has_tail {
            x - ((z * (0.5 * y - v * r) - y) - v * -1.66666666666666324348e-01)
        } else {
            x + v * (-1.66666666666666324348e-01 + z * r)
        }
    }

    /// The cosine on `[-pi/4, pi/4]` of `x + y`.
    fn kernel_cos(x: f64, y: f64) -> f64 {
        let z = x * x;
        let w = z * z;
        let r = z * (4.16666666666666019037e-02 + z * (-1.38888888888741095749e-03 + z * 2.48015872894767294178e-05))
            + w * w * (-2.75573143513906633035e-07 + z * (2.08757232129817482790e-09 + z * -1.13596475577881948265e-11));
        let hz = 0.5 * z;
        let w = 1.0 - hz;
        w + (((1.0 - w) - hz) + (z * r - x * y))
    }

    /// The rational approximation `asin` and `acos` share.
    fn asin_ratio(z: f64) -> f64 {
        let p = z
            * (1.66666666666666657415e-01
                + z * (-3.25565818622400915405e-01
                    + z * (2.01212532134862925881e-01
                        + z * (-4.00555345006794114027e-02
                            + z * (7.91534994289814532176e-04 + z * 3.47933107596021167570e-05)))));
        let q = 1.0
            + z * (-2.40339491173441421878e+00
                + z * (2.02094576023350569471e+00
                    + z * (-6.88283971605453293030e-01 + z * 7.70381505559019352791e-02)));
        p / q
    }

    fn atan_hi(id: i32) -> f64 {
        match id {
            0 => 4.63647609000806093515e-01,
            1 => 7.85398163397448278999e-01,
            2 => 9.82793723247329054082e-01,
            _ => 1.57079632679489655800e+00,
        }
    }

    fn atan_lo(id: i32) -> f64 {
        match id {
            0 => 2.26987774529616870924e-17,
            1 => 3.06161699786838301793e-17,
            2 => 1.39033110312309984516e-17,
            _ => 6.12323399573676603587e-17,
        }
    }
}

impl f64 {
    /// `x * y + z`, rounded once (musl's `fma`): the product exactly, in
    /// 128 bits, then the sum.
    pub fn __fused_mul_add(x: f64, y: f64, z: f64) -> f64 {
        let (mx, ex, nx) = f64::fma_norm(x);
        let (my, ey, ny) = f64::fma_norm(y);
        let (mz, ez, nz) = f64::fma_norm(z);
        // Zero, infinity or NaN.
        if ex >= 971 || ey >= 971 {
            return x * y + z;
        }
        if ez >= 971 {
            if ez > 971 {
                return x * y;
            }
            return z;
        }
        let (mut rlo, mut rhi) = f64::mul_wide(mx, my);
        let mut e = ex + ey;
        let mut d = ez - e;
        let zhi: u64;
        let zlo: u64;
        if d > 0 {
            if d < 64 {
                zlo = mz << d;
                zhi = mz >> (64 - d);
            } else {
                zlo = 0;
                zhi = mz;
                d -= 64;
                e = ez - 64;
                if d == 0 {
                } else if d < 64 {
                    rlo = (rhi << (64 - d)) | (rlo >> d) | (((rlo << (64 - d)) != 0) as u64);
                    rhi = rhi >> d;
                } else {
                    rlo = 1;
                    rhi = 0;
                }
            }
        } else {
            zhi = 0;
            d = -d;
            if d == 0 {
                zlo = mz;
            } else if d < 64 {
                zlo = (mz >> d) | (((mz << (64 - d)) != 0) as u64);
            } else {
                zlo = 1;
            }
        }
        // The sum.
        let mut neg = nx != ny;
        let samesign = neg == nz;
        let mut rhi_nonzero = true;
        if samesign {
            rlo = rlo.wrapping_add(zlo);
            rhi = rhi.wrapping_add(zhi).wrapping_add((rlo < zlo) as u64);
        } else {
            let borrow = rlo < zlo;
            rlo = rlo.wrapping_sub(zlo);
            rhi = rhi.wrapping_sub(zhi.wrapping_add(borrow as u64));
            if (rhi >> 63) != 0 {
                rlo = 0u64.wrapping_sub(rlo);
                rhi = 0u64.wrapping_sub(rhi).wrapping_sub((rlo != 0) as u64);
                neg = !neg;
            }
            rhi_nonzero = rhi != 0;
        }
        // The result.
        if rhi_nonzero {
            e += 64;
            d = rhi.leading_zeros() as i32 - 1;
            rhi = (rhi << d) | (rlo >> (64 - d)) | (((rlo << d) != 0) as u64);
        } else if rlo != 0 {
            d = rlo.leading_zeros() as i32 - 1;
            if d < 0 {
                rhi = (rlo >> 1) | (rlo & 1);
            } else {
                rhi = rlo << d;
            }
        } else {
            // Exact zero.
            return x * y + z;
        }
        e -= d;
        let mut i = rhi as i64;
        if neg {
            i = i.wrapping_neg();
        }
        let mut r = i as f64;
        // Subnormal results, and their rounding.
        if e < -1084 {
            if e == -1085 {
                let mut c = f64::from_bits(1086u64 << 52);
                if neg {
                    c = -c;
                }
                if r == c {
                    return 2.2250738585072014e-308f64.copysign(r);
                }
                if (rhi << 53) != 0 {
                    let iu = (rhi >> 1) | (rhi & 1) | (1u64 << 62);
                    i = iu as i64;
                    if neg {
                        i = i.wrapping_neg();
                    }
                    r = i as f64;
                    r = 2.0 * r - c;
                }
            } else {
                let sticky = ((rhi << 54) != 0) as u64;
                i = (((rhi >> 10) | sticky) << 10) as i64;
                if neg {
                    i = i.wrapping_neg();
                }
                r = i as f64;
            }
        }
        f64::scalbn(r, e)
    }

    /// A finite value's significand (doubled, with its implicit bit), its
    /// exponent, and its sign; an exponent of at least 971 for zero,
    /// infinity and NaN (more than 971 for zero).
    fn fma_norm(x: f64) -> (u64, i32, bool) {
        let mut ix = x.to_bits();
        let mut e = ((ix >> 52) & 0x7ff) as i32;
        let neg = (ix >> 63) != 0;
        if e == 0 {
            let scaled = x * 9223372036854775808.0;
            ix = scaled.to_bits();
            e = ((ix >> 52) & 0x7ff) as i32;
            e = if e == 0 { 1 << 11 } else { e - 63 };
        }
        e -= 1076;
        ix = (ix & ((1u64 << 52) - 1)) | (1u64 << 52);
        (ix << 1, e, neg)
    }

    /// `a * b` in 128 bits: (low half, high half).
    fn mul_wide(a: u64, b: u64) -> (u64, u64) {
        let (a0, a1) = (a & 0xffffffff, a >> 32);
        let (b0, b1) = (b & 0xffffffff, b >> 32);
        let p00 = a0 * b0;
        let p01 = a0 * b1;
        let p10 = a1 * b0;
        let p11 = a1 * b1;
        let mid = (p00 >> 32) + (p01 & 0xffffffff) + (p10 & 0xffffffff);
        let lo = (p00 & 0xffffffff) | (mid << 32);
        let hi = p11 + (p01 >> 32) + (p10 >> 32) + (mid >> 32);
        (lo, hi)
    }
}

impl f32 {
    /// `x % y` (C's `fmodf`): `f64`'s, which is exact, so the result is
    /// an `f32`'s too. The compiler calls this for `%` on an `f32`.
    pub fn __f32_rem(self, y: f32) -> f32 { (self as f64).__f64_rem(y as f64) as f32 }
    /// `x * y + z`, rounded once: exactly in `f64`, then rounded, with the
    /// case where that rounds twice corrected (musl's `fmaf`).
    pub fn __fused_mul_add(x: f32, y: f32, z: f32) -> f32 {
        let xy = (x as f64) * (y as f64);
        let result = xy + (z as f64);
        let mut ui = result.to_bits();
        let zb = z as f64;
        // `f64` keeps 29 more bits than `f32`: only a halfway case can round
        // wrong twice.
        let excess = ui & ((1u64 << 29) - 1);
        let re = (ui >> 52) & 0x7ff;
        if excess != (1u64 << 28) || re == 0x7ff || (result - xy == zb && result - zb == xy) {
            return result as f32;
        }
        let neg = (ui >> 63) != 0;
        let err = if neg == (zb > xy) { xy - result + zb } else { zb - result + xy };
        if neg == (err < 0.0) {
            ui += 1;
        } else {
            ui -= 1;
        }
        f64::from_bits(ui) as f32
    }
}

/// 2/pi's bits, 24 to an entry, for reducing large trigonometric arguments.
const __REM_PIO2_IPIO2: [i32; 66] = [
    0xA2F983, 0x6E4E44, 0x1529FC, 0x2757D1, 0xF534DD, 0xC0DB62, 0x95993C, 0x439041, 0xFE5163,
    0xABDEBB, 0xC561B7, 0x246E3A, 0x424DD2, 0xE00649, 0x2EEA09, 0xD1921C, 0xFE1DEB, 0x1CB129,
    0xA73EE8, 0x8235F5, 0x2EBB44, 0x84E99C, 0x7026B4, 0x5F7E41, 0x3991D6, 0x398353, 0x39F49C,
    0x845F8B, 0xBDF928, 0x3B1FF8, 0x97FFDE, 0x05980F, 0xEF2F11, 0x8B5A0A, 0x6D1F6D, 0x367ECF,
    0x27CB09, 0xB74F46, 0x3F669E, 0x5FEA2D, 0x7527BA, 0xC7EBE5, 0xF17B3D, 0x0739F7, 0x8A5292,
    0xEA6BFB, 0x5FB11F, 0x8D5D08, 0x560330, 0x46FC7B, 0x6BABF0, 0xCFBC20, 0x9AF436, 0x1DA9E3,
    0x91615E, 0xE61B08, 0x659985, 0x5F14A0, 0x68408D, 0xFFD880, 0x4D7327, 0x310606, 0x1556CA,
    0x73A8C9, 0x60E27B, 0xC08C6B,
];

/// pi/2 in pieces of 24 bits.
const __REM_PIO2_PIO2: [f64; 8] = [
    1.57079625129699707031e+00, 7.54978941586159635335e-08, 5.39030252995776476554e-15, 3.28200341580791294123e-22, 1.27065575308067607349e-29, 1.22933308981111328932e-36, 2.73370053816464559624e-44, 2.16741683877804819444e-51,
];
