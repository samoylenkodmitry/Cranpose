// Scenes drawn as they ship and with one part of the renderer left out
// (`CRANPOSE_ABLATE`), which must change no pixel.

use cranpose_core::debug_toggles::set_debug_toggle;
use cranpose_render_common::{
    Renderer,
    graph::{LayerNode, ProjectiveTransform, RenderNode},
};
use cranpose_ui_graphics::{GraphicsLayer, Rect};

// The width and the height of the scenes.
pub(crate) const FRAME: u32 = 200;

pub(crate) const ABLATE: &str = "CRANPOSE_ABLATE";
pub(crate) const GPU_STATS: &str = "CRANPOSE_GPU_STATS";
pub(crate) const NO_INTERIORS_FIRST: &str = "CRANPOSE_NO_INTERIORS_FIRST";

pub(crate) fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

pub(crate) fn layer(
    graphics_layer: GraphicsLayer,
    transform: ProjectiveTransform,
    children: Vec<RenderNode>,
) -> RenderNode {
    RenderNode::Layer(Box::new(crate::shared_test_support::layer_node(
        rect(0.0, 0.0, FRAME as f32, FRAME as f32),
        transform,
        graphics_layer,
        children,
    )))
}

pub(crate) fn page(children: Vec<RenderNode>) -> LayerNode {
    crate::shared_test_support::layer_node(
        rect(0.0, 0.0, FRAME as f32, FRAME as f32),
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        children,
    )
}

// `children` turned by `degrees` about the middle of the scene.
pub(crate) fn turned_under(degrees: f32, children: Vec<RenderNode>) -> RenderNode {
    layer(
        GraphicsLayer::default(),
        super::turned_about_centre(rect(0.0, 0.0, FRAME as f32, FRAME as f32), degrees),
        children,
    )
}

// One frame of a scene and what it drew.
pub(crate) struct Capture {
    pub(crate) pixels: Vec<u8>,
    pub(crate) stats: cranpose_render_wgpu::RenderStatsSnapshot,
}

// A scene drawn whole and with the part left out.
pub(crate) struct Ablated {
    pub(crate) whole: Capture,
    pub(crate) without: Capture,
}

impl Ablated {
    // Checks that the part changed no pixel.
    pub(crate) fn assert_same_pixels(&self) {
        let differing = super::differing_pixels(FRAME, &self.whole.pixels, &self.without.pixels);
        assert!(
            differing.is_empty(),
            "the part left out changes pixels: {}",
            super::describe_differing(&differing)
        );
    }
}

fn capture(renderer: &mut super::LockedRenderer, graph: &LayerNode, scale: f32) -> Capture {
    renderer.scene_mut().describe(graph);
    let frame = renderer
        .capture_frame_with_scale(FRAME, FRAME, scale)
        .expect("capture should succeed");
    let stats = renderer.last_frame_stats().expect("stats");
    assert!(
        stats.pipelines_settled(),
        "every draw took its own pipeline"
    );
    Capture {
        pixels: frame.pixels,
        stats,
    }
}

// `graph` drawn at `scale`, whole and without `part`: first with the depth pre-pass and then without it.
pub(crate) fn capture_without(
    part: &str,
    limits: wgpu::Limits,
    scale: f32,
    graph: &LayerNode,
) -> Option<[Ablated; 2]> {
    let mut renderer = match super::headless_renderer_with_limits(limits) {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping the frames without {part}: {err}");
            return None;
        }
    };
    // The first frame fills the caches that the others draw from.
    capture(&mut renderer, graph, scale);
    let mut pair = || {
        let whole = capture(&mut renderer, graph, scale);
        set_debug_toggle(ABLATE, Some(part));
        let without = capture(&mut renderer, graph, scale);
        set_debug_toggle(ABLATE, None);
        Ablated { whole, without }
    };
    set_debug_toggle(GPU_STATS, Some("1"));
    let with_depth = pair();
    set_debug_toggle(NO_INTERIORS_FIRST, Some("1"));
    let without_depth = pair();
    set_debug_toggle(NO_INTERIORS_FIRST, None);
    set_debug_toggle(GPU_STATS, None);
    // The renderer's lock spans the resets: the toggles are process-wide.
    drop(renderer);
    Some([with_depth, without_depth])
}

// The colour of the pixel at `x` and `y`.
pub(crate) fn pixel(pixels: &[u8], x: usize, y: usize) -> [u8; 3] {
    let at = (y * FRAME as usize + x) * 4;
    [pixels[at], pixels[at + 1], pixels[at + 2]]
}
