impl ImageNode {
    /// A node showing this image, untinted.
    pub fn new(texture: Handle<Image>) -> ImageNode {
        ImageNode { image: texture, color: Color::WHITE, ..Default::default() }
    }
    /// A node of one color (Bevy's default image, white, tinted).
    pub fn solid_color(color: Color) -> ImageNode {
        ImageNode {
            image: Handle::default(),
            color,
            flip_x: false,
            flip_y: false,
            texture_atlas: None,
            rect: None,
            image_mode: NodeImageMode::Auto,
            visual_box: VisualBox::ContentBox,
        }
    }
    /// A node showing a part of this image, as the texture atlas says.
    pub fn from_atlas_image(image: Handle<Image>, atlas: TextureAtlas) -> ImageNode {
        ImageNode { image, texture_atlas: Some(atlas), ..Default::default() }
    }
    /// The same node, tinted with this color.
    pub fn with_color(self, color: Color) -> ImageNode {
        let mut node = self;
        node.color = color;
        node
    }
    /// The same node, its image flipped left to right.
    pub fn with_flip_x(self) -> ImageNode {
        let mut node = self;
        node.flip_x = true;
        node
    }
    /// The same node, its image flipped upside down.
    pub fn with_flip_y(self) -> ImageNode {
        let mut node = self;
        node.flip_y = true;
        node
    }
    /// The same node, showing only this part of its image.
    pub fn with_rect(self, rect: Rect) -> ImageNode {
        let mut node = self;
        node.rect = Some(rect);
        node
    }
    /// The same node, its image fitted this way.
    pub fn with_mode(self, mode: NodeImageMode) -> ImageNode {
        let mut node = self;
        node.image_mode = mode;
        node
    }
    /// The same node, its image filling this box of it.
    pub fn with_visual_box(self, visual_box: VisualBox) -> ImageNode {
        let mut node = self;
        node.visual_box = visual_box;
        node
    }
}

impl From<Handle<Image>> for ImageNode {
    /// A node showing this image (`ImageNode::new`).
    fn from(texture: Handle<Image>) -> ImageNode { ImageNode::new(texture) }
}
