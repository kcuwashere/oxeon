// Sliced and tiled images with borders, stretch values and corner scales
// Bevy doesn't check: zero, negative, NaN, infinite. `tests/ui.rs` runs it
// as a mod and, compiled by rustc, as part of the game, and compares what
// each built: Bevy takes them as they are (its slicing is arithmetic for
// the shader), so mods may too.
use bevy::prelude::*;
use bevy_image::Image;
use bevy_math::Vec2;
use bevy_sprite::{BorderRect, SliceScaleMode, TextureSlicer};
use bevy_ui::Node;
use bevy_ui::widget::{ImageNode, NodeImageMode, Text};

fn sliced(name: &str, v: f32) -> (Node, ImageNode, Text) {
    let icon: Handle<Image> = Handle::default();
    let slicer = TextureSlicer {
        border: BorderRect {
            min_inset: Vec2::new(v, v),
            max_inset: Vec2::new(v, -v),
        },
        center_scale_mode: SliceScaleMode::Tile { stretch_value: v },
        sides_scale_mode: SliceScaleMode::Tile { stretch_value: -v },
        max_corner_scale: v,
    };
    (
        Node::default(),
        ImageNode::new(icon).with_mode(NodeImageMode::Sliced(slicer)),
        Text::new(format!("sliced {name}")),
    )
}

fn tiled(name: &str, v: f32) -> (Node, ImageNode, Text) {
    let icon: Handle<Image> = Handle::default();
    (
        Node::default(),
        ImageNode::new(icon).with_mode(NodeImageMode::Tiled {
            tile_x: true,
            tile_y: true,
            stretch_value: v,
        }),
        Text::new(format!("tiled {name}")),
    )
}

fn setup(mut commands: Commands) {
    for (name, v) in [
        ("zero", 0.0),
        ("negative", -4.0),
        ("nan", f32::NAN),
        ("infinite", f32::INFINITY),
        ("tiny", f32::MIN_POSITIVE),
    ] {
        commands.spawn(sliced(name, v));
        commands.spawn(tiled(name, v));
    }
}

/// Changes the modes as the game runs, so each frame has new ones.
fn churn(mut nodes: Query<&mut ImageNode>) {
    for mut node in &mut nodes {
        if let NodeImageMode::Tiled { stretch_value, .. } = &mut node.image_mode {
            *stretch_value = -*stretch_value;
        }
    }
}

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup).add_systems(Update, churn);
}
