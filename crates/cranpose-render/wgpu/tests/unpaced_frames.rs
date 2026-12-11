// Frames drawn into textures, which no swapchain acquire paces, faster than
// the GPU finishes them.

use cranpose_render_common::{
    Renderer,
    graph::{ProjectiveTransform, RenderNode},
};
use cranpose_render_wgpu::{CancelReason, PresentOutcome};
use cranpose_ui_graphics::{Color, GraphicsLayer, Rect, RenderEffect};

use crate::{shared_test_support, support};

const SIZE: u32 = 1536;
const FRAMES: usize = 96;
const GLASSES: usize = 6;
// Three upload rings, each with at most a frame's buffers past the bound of
// buffers that wait for the GPU.
const MOST_UPLOAD_BUFFERS: u32 = 3 * 8;

// Overlapping full-frame glasses: every one blurs the backdrop of the ones
// beneath, so the GPU works far longer on a frame than the CPU encodes it.
// The squares on the glasses move each `frame`, so every frame uploads its
// draws and blurs the backdrops again.
fn heavy_page(frame: usize) -> cranpose_render_common::graph::LayerNode {
    let shift = (frame % 32) as f32;
    let side = SIZE as f32;
    let mut children = support::striped_page(SIZE, SIZE);
    for index in 0..GLASSES {
        let inset = index as f32 * 8.0;
        children.push(RenderNode::Layer(Box::new(
            shared_test_support::layer_node(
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
                vec![support::solid_rect(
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
    support::page_graph(SIZE, SIZE, children)
}

// The renderer defers a frame while the GPU still reads the upload buffers
// of many earlier frames, so their number stays bounded and no frame waits.
// Once the GPU catches up, frames draw again.
// Before, each frame that found every buffer waiting made new ones.
#[test]
fn frames_drawn_faster_than_the_gpu_keep_their_upload_buffers_bounded() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let device = renderer.try_device().expect("device").clone();
    let (texture, view) = support::render_target(
        &device,
        SIZE,
        SIZE,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let (mut deferred, mut most) = (0, 0);
    for frame in 0..FRAMES {
        renderer.scene_mut().describe(&heavy_page(frame));
        let (outcome, stats) = renderer
            .draw_unpaced(&texture, &view)
            .expect("frame renders or defers");
        match outcome {
            PresentOutcome::Presented => most = most.max(stats.upload_buffers),
            PresentOutcome::Cancelled(CancelReason::UploadsBehind) => deferred += 1,
            other => panic!("an unpaced frame ended {other:?}"),
        }
    }
    eprintln!("unpaced frames: {deferred} of {FRAMES} deferred, {most} upload buffers at most");
    assert!(
        most <= MOST_UPLOAD_BUFFERS,
        "{FRAMES} unpaced frames held {most} upload buffers ({deferred} deferred): \
         more than {MOST_UPLOAD_BUFFERS}"
    );
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("the GPU finishes the frames");
    renderer.scene_mut().describe(&heavy_page(FRAMES));
    let (outcome, _) = renderer
        .draw_unpaced(&texture, &view)
        .expect("frame renders");
    assert_eq!(
        outcome,
        PresentOutcome::Presented,
        "a frame after the GPU caught up was not drawn"
    );
}

// A texture the caller hands in holds the frame when `render` returns, even
// while the GPU still reads the upload buffers of many earlier frames: its
// caller cannot draw a deferred frame again. Before, the frame was deferred
// and the texture kept what it held.
#[test]
fn a_frame_rendered_into_the_callers_texture_draws_while_the_gpu_runs_behind() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let device = renderer.try_device().expect("device").clone();
    let queue = renderer.try_queue_for_tests().expect("queue").clone();
    let (texture, view) = support::render_target(
        &device,
        SIZE,
        SIZE,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let behind = (0..FRAMES).any(|frame| {
        renderer.scene_mut().describe(&heavy_page(frame));
        let (outcome, _) = renderer
            .draw_unpaced(&texture, &view)
            .expect("frame renders or defers");
        outcome == PresentOutcome::Cancelled(CancelReason::UploadsBehind)
    });
    if !behind {
        eprintln!("skipping: the GPU kept up with the unpaced frames");
        return;
    }
    let (target, target_view) = support::render_target(
        &device,
        SIZE,
        SIZE,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let side = SIZE as f32;
    let red = Color::from_rgb_u8(255, 0, 0);
    renderer.scene_mut().describe(&support::page_graph(
        SIZE,
        SIZE,
        vec![support::solid_rect(
            Rect {
                x: 0.0,
                y: 0.0,
                width: side,
                height: side,
            },
            red,
        )],
    ));
    renderer
        .render_into(&target, &target_view)
        .expect("frame renders");
    let pixels = support::read_texture(&device, &queue, &target);
    let center = ((SIZE / 2 * SIZE + SIZE / 2) * 4) as usize;
    assert_eq!(
        &pixels[center..center + 4],
        &[0, 0, 255, 255],
        "the caller's texture must hold the red frame drawn while the GPU ran behind"
    );
}
