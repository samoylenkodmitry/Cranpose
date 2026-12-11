// A page the GPU draws far slower than the CPU encodes it: frames drawn
// without waiting for the GPU run it behind.

use cranpose_render_common::graph::{LayerNode, ProjectiveTransform, RenderNode};
use cranpose_ui_graphics::{Color, GraphicsLayer, Rect, RenderEffect};

// The page's side in pixels.
pub(crate) const SIZE: u32 = 1536;
const GLASSES: usize = 6;

// Overlapping full-frame glasses: every one blurs the backdrop of the ones
// beneath, so the GPU works far longer on a frame than the CPU encodes it.
// The squares on the glasses move each `frame`, so every frame uploads its
// draws and blurs the backdrops again.
pub(crate) fn page(frame: usize) -> LayerNode {
    let shift = (frame % 32) as f32;
    let side = SIZE as f32;
    let mut children = super::striped_page(SIZE, SIZE);
    for index in 0..GLASSES {
        let inset = index as f32 * 8.0;
        children.push(RenderNode::Layer(Box::new(
            crate::shared_test_support::layer_node(
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: side - 2.0 * inset,
                    height: side - 2.0 * inset,
                },
                ProjectiveTransform::translation(inset, inset),
                GraphicsLayer {
                    backdrop_effect: Some(RenderEffect::blur(40.0)),
                    clip: true,
                    ..GraphicsLayer::default()
                },
                vec![super::solid_rect(
                    Rect {
                        x: 16.0 + shift,
                        y: 16.0 + shift,
                        width: 64.0,
                        height: 64.0,
                    },
                    Color::from_rgba_u8(255, 255, 255, 40),
                )],
            ),
        )));
    }
    super::page_graph(SIZE, SIZE, children)
}
