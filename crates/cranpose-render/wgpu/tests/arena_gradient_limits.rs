use cranpose_render_common::{Renderer, graph::RenderNode};
use cranpose_ui_graphics::{Brush, Color};

use crate::support::{
    self,
    ablated::{FRAME, page, pixel, rect},
};

fn gradient(stops: usize, x: f32) -> RenderNode {
    let colors = (0..stops)
        .map(|i| Color(i as f32 / (stops - 1) as f32, 0.0, 0.0, 1.0))
        .collect();
    support::brush_rect(
        rect(x, 0.0, 100.0, 100.0),
        Brush::horizontal_gradient(colors, 0.0, 100.0),
    )
}

#[test]
fn uniform_gradients_roll_over_only_when_a_fresh_chunk_can_hold_them() {
    let full = page(vec![gradient(256, 0.0), gradient(256, 100.0)]);
    let oversized = page(vec![gradient(257, 0.0)]);
    let limits = wgpu::Limits::downlevel_webgl2_defaults();
    let mut renderer = match support::headless_renderer_with_limits(limits) {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping uniform gradients: {err}");
            return;
        }
    };
    let frame = support::capture_graph(&mut renderer, &full, FRAME, FRAME);
    renderer.scene_mut().describe(&oversized);
    let result = renderer.capture_frame(FRAME, FRAME);
    let again = support::capture_graph(&mut renderer, &full, FRAME, FRAME);
    drop(renderer);

    for x in [0, 100] {
        assert!(pixel(&frame.pixels, x + 5, 50)[0] < pixel(&frame.pixels, x + 95, 50)[0]);
    }
    let Err(reason) = result else {
        panic!("the renderer accepted a gradient larger than a uniform chunk");
    };
    assert!(
        reason.contains("record 0 does not fit in an empty arena chunk"),
        "{reason}"
    );

    support::assert_same_bytes(
        "after the oversized gradient",
        FRAME,
        &frame.pixels,
        &again.pixels,
    );
}

#[test]
fn storage_buffers_draw_gradients_larger_than_a_uniform_chunk() {
    let scene = page(vec![gradient(257, 0.0)]);
    let mut renderer = match support::headless_renderer_with_limits(wgpu::Limits::default()) {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping storage gradients: {err}");
            return;
        }
    };
    let frame = support::capture_graph(&mut renderer, &scene, FRAME, FRAME);
    drop(renderer);
    assert!(pixel(&frame.pixels, 5, 50)[0] < pixel(&frame.pixels, 95, 50)[0]);
}
