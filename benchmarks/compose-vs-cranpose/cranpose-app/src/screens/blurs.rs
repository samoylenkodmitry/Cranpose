use cranpose::prelude::*;

use super::shadows::{AnimatedCardGrid, CardEffect};

/// `columns × rows` cards fill the screen, each wrapped in a foreground blur
/// whose radius tracks the frame clock inside the graphics-layer block so
/// every frame misses the blur cache without recomposing.
#[composable]
pub fn BlursScreen(columns: usize, rows: usize) {
    AnimatedCardGrid(columns, rows, CardEffect::Blur);
}

pub(super) fn apply_blur(
    modifier: Modifier,
    phase: f32,
    seconds: MutableState<f32>,
    shape: RoundedCornerShape,
) -> Modifier {
    // Read inside the graphics-layer block so each frame misses the
    // foreground blur cache without recomposing the subtree.
    modifier.graphics_layer_block(move |layer| {
        let t = seconds.get();
        let radius = 6.0 + 2.0 * (t * 2.0 + phase).sin();
        layer.render_effect = Some(RenderEffect::blur(radius));
        layer.clip = true;
        layer.shape = LayerShape::Rounded(shape);
    })
}
