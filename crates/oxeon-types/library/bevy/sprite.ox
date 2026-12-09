impl Sprite {
    /// A sprite of this size, with no image (white, tinted by `color`).
    pub fn sized(custom_size: Vec2) -> Sprite { Sprite { custom_size: Some(custom_size), ..Default::default() } }
    /// A sprite showing this image.
    pub fn from_image(image: Handle<Image>) -> Sprite { Sprite { image, ..Default::default() } }
    /// A sprite showing a part of this image, as the texture atlas says.
    pub fn from_atlas_image(image: Handle<Image>, atlas: TextureAtlas) -> Sprite {
        Sprite { image, texture_atlas: Some(atlas), ..Default::default() }
    }
    /// A rectangle of one color: `Sprite::from_color(Color::srgb(1.0, 0.0, 0.0), Vec2::new(32.0, 32.0))`.
    pub fn from_color<C: Into<Color>>(color: C, size: Vec2) -> Sprite {
        Sprite { color: color.into(), custom_size: Some(size), ..Default::default() }
    }
}

impl Default for SpriteImageMode {
    fn default() -> SpriteImageMode { SpriteImageMode::Auto }
}

impl Default for SpriteAlphaMode {
    fn default() -> SpriteAlphaMode { SpriteAlphaMode::Blend }
}

impl Default for SpriteScalingMode {
    fn default() -> SpriteScalingMode { SpriteScalingMode::FillCenter }
}

impl Default for SliceScaleMode {
    fn default() -> SliceScaleMode { SliceScaleMode::Stretch }
}

impl Default for TextureSlicer {
    fn default() -> TextureSlicer {
        TextureSlicer {
            border: Default::default(),
            center_scale_mode: Default::default(),
            sides_scale_mode: Default::default(),
            max_corner_scale: 1.0,
        }
    }
}
