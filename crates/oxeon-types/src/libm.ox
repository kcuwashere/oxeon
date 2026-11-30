// The floating-point functions WebAssembly has no instructions for, in
// software, for `f64` (`f32` computes them in `f64` and rounds). The
// algorithms and polynomial coefficients are fdlibm's (Sun Microsystems:
// "Developed at SunPro, a Sun Microsystems, Inc. business. Permission to
// use, copy, modify, and distribute this software is freely granted,
// provided that this notice is preserved."), as adapted by musl libc and
// Rust's `libm` crate. `sinh`, `cosh`, `exp2`, `log2`, `log10`, `cbrt`,
// `hypot` and `powf` use shorter formulas built on those, within 2 ULP of
// `libm` (`powf` within a relative 1e-12); the rest match it exactly or
// within 2 ULP (tests/math.rs in oxeon-compiler).
//
// One known difference from Rust: trigonometric arguments beyond about
// 1.6 million radians are reduced less precisely than Rust does.

impl f64 {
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
        if ix < 0x3e400000 {
            return self;
        }
        if ix >= 0x7ff00000 {
            return self - self;
        }
        if ix <= 0x3fe921fb {
            return f64::kernel_sin(self, 0.0, false) / f64::kernel_cos(self, 0.0);
        }
        let (n, y0, y1) = f64::rem_pio2(self);
        let s = f64::kernel_sin(y0, y1, true);
        let c = f64::kernel_cos(y0, y1);
        if n & 1 == 0 { s / c } else { -c / s }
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
        self.ln() * 1.44269504088896340736e+00
    }

    /// The logarithm in base 10.
    pub fn log10(self) -> f64 {
        self.ln() * 4.34294481903251827651e-01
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
        let x = self;
        let y = n;
        if y == 0.0 || x == 1.0 {
            return 1.0;
        }
        if x != x || y != y {
            return x + y;
        }
        let y_is_int = y == y.trunc();
        let y_is_odd = y_is_int && (y * 0.5).trunc() * 2.0 != y && y.abs() < 9007199254740992.0;
        if x == 0.0 {
            if y < 0.0 {
                return if y_is_odd { 1.0 / x } else { 1.0 / 0.0 };
            }
            return if y_is_odd { x } else { 0.0 };
        }
        if y.is_infinite() {
            let ax = x.abs();
            if ax == 1.0 {
                return 1.0;
            }
            return if (ax > 1.0) == (y > 0.0) { 1.0 / 0.0 } else { 0.0 };
        }
        if x.is_infinite() {
            let magnitude = if y > 0.0 { 1.0 / 0.0 } else { 0.0 };
            return if x < 0.0 && y_is_odd { -magnitude } else { magnitude };
        }
        if x < 0.0 {
            if !y_is_int {
                return (x - x) / (x - x);
            }
            let r = (y * (-x).ln()).exp();
            return if y_is_odd { -r } else { r };
        }
        (y * x.ln()).exp()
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
        let a = self.abs();
        let b = other.abs();
        if a.is_infinite() || b.is_infinite() {
            return 1.0 / 0.0;
        }
        if a != a || b != b {
            return a + b;
        }
        let big = a.max(b);
        let small = a.min(b);
        if big == 0.0 {
            return 0.0;
        }
        let r = small / big;
        big * (1.0 + r * r).sqrt()
    }

    /// The hyperbolic sine.
    pub fn sinh(self) -> f64 {
        let a = self.abs();
        let r = if a < 710.0 {
            let t = a.exp_m1();
            if a < 1.0 { 0.5 * (t + t / (t + 1.0)) } else { 0.5 * (t + 1.0 - 1.0 / (t + 1.0)) }
        } else {
            let half = (0.5 * a).exp();
            0.5 * half * half
        };
        if self < 0.0 { -r } else { r }
    }

    /// The hyperbolic cosine.
    pub fn cosh(self) -> f64 {
        let a = self.abs();
        if a < 710.0 {
            let e = a.exp();
            0.5 * (e + 1.0 / e)
        } else {
            let half = (0.5 * a).exp();
            0.5 * half * half
        }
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
        let f = if ix < 0x413921fb {
            // |x| < 2^20 * pi/2
            x * 6.36619772367581382433e-01 + 6755399441055744.0 - 6755399441055744.0
        } else {
            (x * 6.36619772367581382433e-01).round_ties_even()
        };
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
