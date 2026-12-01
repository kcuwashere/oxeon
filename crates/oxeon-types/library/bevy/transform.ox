impl Transform {
    /// No translation or rotation, and a scale of 1.
    pub const IDENTITY: Transform = Transform { translation: Vec3::ZERO, rotation: Quat::IDENTITY, scale: Vec3::ONE };
    /// `Transform::IDENTITY`, as Bevy's `Default` gives.
    pub fn default() -> Transform { Transform::IDENTITY }
    /// At this position.
    pub fn from_xyz(x: f32, y: f32, z: f32) -> Transform { Transform::from_translation(Vec3::new(x, y, z)) }
    /// At this position.
    pub fn from_translation(translation: Vec3) -> Transform { Transform { translation, rotation: Quat::IDENTITY, scale: Vec3::ONE } }
    /// With this rotation.
    pub fn from_rotation(rotation: Quat) -> Transform { Transform { translation: Vec3::ZERO, rotation, scale: Vec3::ONE } }
    /// With this scale.
    pub fn from_scale(scale: Vec3) -> Transform { Transform { translation: Vec3::ZERO, rotation: Quat::IDENTITY, scale } }
    /// The same, at another position.
    pub fn with_translation(self, translation: Vec3) -> Transform { Transform { translation, rotation: self.rotation, scale: self.scale } }
    /// The same, with another rotation.
    pub fn with_rotation(self, rotation: Quat) -> Transform { Transform { translation: self.translation, rotation, scale: self.scale } }
    /// The same, with another scale.
    pub fn with_scale(self, scale: Vec3) -> Transform { Transform { translation: self.translation, rotation: self.rotation, scale } }
    /// Rotates by `rotation`, around the transform's origin.
    pub fn rotate(&mut self, rotation: Quat) { self.rotation = rotation * self.rotation; }
    /// Rotates around the x axis.
    pub fn rotate_x(&mut self, angle: f32) { self.rotate(Quat::from_rotation_x(angle)); }
    /// Rotates around the y axis.
    pub fn rotate_y(&mut self, angle: f32) { self.rotate(Quat::from_rotation_y(angle)); }
    /// Rotates around the z axis (a 2D rotation).
    pub fn rotate_z(&mut self, angle: f32) { self.rotate(Quat::from_rotation_z(angle)); }
    /// Rotates by `rotation`, around its own axes.
    pub fn rotate_local(&mut self, rotation: Quat) { self.rotation = self.rotation * rotation; }
    /// Rotates around its own z axis.
    pub fn rotate_local_z(&mut self, angle: f32) { self.rotate_local(Quat::from_rotation_z(angle)); }
    /// Where `point`, in the transform's own space, is.
    pub fn transform_point(&self, point: Vec3) -> Vec3 { self.rotation * (self.scale * point) + self.translation }
    /// Its own x axis (its right).
    pub fn local_x(&self) -> Vec3 { self.rotation * Vec3::X }
    /// Its own y axis (its up).
    pub fn local_y(&self) -> Vec3 { self.rotation * Vec3::Y }
    /// Its own z axis (its back).
    pub fn local_z(&self) -> Vec3 { self.rotation * Vec3::Z }
    /// Its forward direction: its own negative z axis.
    pub fn forward(&self) -> Vec3 { -self.local_z() }
    /// Its back direction.
    pub fn back(&self) -> Vec3 { self.local_z() }
    /// Its up direction.
    pub fn up(&self) -> Vec3 { self.local_y() }
    /// Its down direction.
    pub fn down(&self) -> Vec3 { -self.local_y() }
    /// Its right direction.
    pub fn right(&self) -> Vec3 { self.local_x() }
    /// Its left direction.
    pub fn left(&self) -> Vec3 { -self.local_x() }
}
