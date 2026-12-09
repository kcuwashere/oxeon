
/// Bevy's `Quat` (glam's): a rotation, as a unit quaternion.
#[derive(Clone, Copy, Debug, PartialEq)]
#[lang = "quat"]
pub struct Quat { pub x: f32, pub y: f32, pub z: f32, pub w: f32 }

impl Default for Quat {
    /// `Quat::IDENTITY`, as glam's `Default` gives.
    fn default() -> Quat { Quat::IDENTITY }
}

impl Quat {
    /// No rotation.
    pub const IDENTITY: Quat = Quat { x: 0.0, y: 0.0, z: 0.0, w: 1.0 };
    /// A quaternion with these components (normalize it to use it as a rotation).
    pub const fn from_xyzw(x: f32, y: f32, z: f32, w: f32) -> Quat { Quat { x, y, z, w } }
    /// A rotation of `angle` radians around `axis` (length 1).
    pub fn from_axis_angle(axis: Vec3, angle: f32) -> Quat {
        let (s, c) = (angle * 0.5).sin_cos();
        Quat { x: axis.x * s, y: axis.y * s, z: axis.z * s, w: c }
    }
    /// A rotation of `angle` radians around the x axis.
    pub fn from_rotation_x(angle: f32) -> Quat { let (s, c) = (angle * 0.5).sin_cos(); Quat { x: s, y: 0.0, z: 0.0, w: c } }
    /// A rotation of `angle` radians around the y axis.
    pub fn from_rotation_y(angle: f32) -> Quat { let (s, c) = (angle * 0.5).sin_cos(); Quat { x: 0.0, y: s, z: 0.0, w: c } }
    /// A rotation of `angle` radians around the z axis (a 2D rotation).
    pub fn from_rotation_z(angle: f32) -> Quat { let (s, c) = (angle * 0.5).sin_cos(); Quat { x: 0.0, y: 0.0, z: s, w: c } }
    /// The axis and the angle (radians) of the rotation.
    pub fn to_axis_angle(self) -> (Vec3, f32) {
        let scale_sq = (1.0 - self.w * self.w).max(0.0);
        if scale_sq >= 1.4210855e-14 {
            (Vec3 { x: self.x, y: self.y, z: self.z } * scale_sq.sqrt().recip(), 2.0 * self.w.acos())
        } else {
            (Vec3::X, 0.0)
        }
    }
    /// The rotation in the other direction (for a unit quaternion).
    pub fn conjugate(self) -> Quat { Quat { x: -self.x, y: -self.y, z: -self.z, w: self.w } }
    /// The rotation in the other direction.
    pub fn inverse(self) -> Quat { self.conjugate() }
    /// The dot product.
    pub fn dot(self, rhs: Quat) -> f32 { self.x * rhs.x + self.y * rhs.y + self.z * rhs.z + self.w * rhs.w }
    /// The squared length.
    pub fn length_squared(self) -> f32 { self.dot(self) }
    /// The length.
    pub fn length(self) -> f32 { self.length_squared().sqrt() }
    /// The quaternion scaled to length 1.
    pub fn normalize(self) -> Quat { self * (1.0 / self.length()) }
    /// Whether the length is 1 (within 2e-4 of its square).
    pub fn is_normalized(self) -> bool { (self.length_squared() - 1.0).abs() <= 2e-4 }
    /// `rhs` rotated by this.
    pub fn mul_vec3(self, rhs: Vec3) -> Vec3 {
        let b = Vec3 { x: self.x, y: self.y, z: self.z };
        let b2 = b.dot(b);
        rhs * (self.w * self.w - b2) + b * (rhs.dot(b) * 2.0) + b.cross(rhs) * (self.w * 2.0)
    }
    /// This rotation after `rhs`.
    pub fn mul_quat(self, rhs: Quat) -> Quat {
        Quat {
            x: self.w * rhs.x + self.x * rhs.w + self.y * rhs.z - self.z * rhs.y,
            y: self.w * rhs.y - self.x * rhs.z + self.y * rhs.w + self.z * rhs.x,
            z: self.w * rhs.z + self.x * rhs.y - self.y * rhs.x + self.z * rhs.w,
            w: self.w * rhs.w - self.x * rhs.x - self.y * rhs.y - self.z * rhs.z,
        }
    }
    /// The angle between two rotations, in radians.
    pub fn angle_between(self, rhs: Quat) -> f32 { self.dot(rhs).abs().min(1.0).acos() * 2.0 }
    /// The rotation a fraction `s` of the way to `end`, normalized.
    pub fn lerp(self, end: Quat, s: f32) -> Quat {
        let bias = if self.dot(end) >= 0.0 { 1.0 } else { -1.0 };
        (self * (1.0 - s) + end * (bias * s)).normalize()
    }
    /// The rotation a fraction `s` of the way to `end`, at a constant speed.
    pub fn slerp(self, end: Quat, s: f32) -> Quat {
        let mut end = end;
        let mut dot = self.dot(end);
        if dot < 0.0 {
            end = -end;
            dot = -dot;
        }
        if dot > 1.0 - 1e-6 {
            return self.lerp(end, s);
        }
        let theta = dot.acos();
        let scale1 = (theta * (1.0 - s)).sin();
        let scale2 = (theta * s).sin();
        let theta_sin = theta.sin();
        (self * scale1 + end * scale2) * (1.0 / theta_sin)
    }
}
impl Mul for Quat { type Output = Quat; fn mul(self, rhs: Quat) -> Quat { self.mul_quat(rhs) } }
impl Mul<Vec3> for Quat { type Output = Vec3; fn mul(self, rhs: Vec3) -> Vec3 { self.mul_vec3(rhs) } }
impl Mul<f32> for Quat { type Output = Quat; fn mul(self, rhs: f32) -> Quat { Quat { x: self.x * rhs, y: self.y * rhs, z: self.z * rhs, w: self.w * rhs } } }
impl Div<f32> for Quat { type Output = Quat; fn div(self, rhs: f32) -> Quat { Quat { x: self.x / rhs, y: self.y / rhs, z: self.z / rhs, w: self.w / rhs } } }
impl Add for Quat { type Output = Quat; fn add(self, rhs: Quat) -> Quat { Quat { x: self.x + rhs.x, y: self.y + rhs.y, z: self.z + rhs.z, w: self.w + rhs.w } } }
impl Sub for Quat { type Output = Quat; fn sub(self, rhs: Quat) -> Quat { Quat { x: self.x - rhs.x, y: self.y - rhs.y, z: self.z - rhs.z, w: self.w - rhs.w } } }
impl Neg for Quat { type Output = Quat; fn neg(self) -> Quat { Quat { x: -self.x, y: -self.y, z: -self.z, w: -self.w } } }
impl MulAssign for Quat { fn mul_assign(&mut self, rhs: Quat) { *self = self.mul_quat(rhs); } }
