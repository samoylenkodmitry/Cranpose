use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use cranpose_core::NodeId;
use cranpose_render_common::{
    Renderer,
    graph::{
        DrawPrimitiveNode, LayerNode, PrimitiveEntry, PrimitiveNode, PrimitivePhase, RenderNode,
    },
};
use cranpose_render_wgpu::{CancelReason, PresentOutcome};
use cranpose_ui_graphics::{Brush, Color, Rect};

use crate::{present_runtime_contract, support};

const WIDTH: u32 = 128;
const HEIGHT: u32 = 96;

fn solid_rect(rect: Rect, color: Color) -> RenderNode {
    RenderNode::Primitive(PrimitiveEntry {
        phase: PrimitivePhase::BeforeChildren,
        node: PrimitiveNode::Draw(Box::new(DrawPrimitiveNode {
            primitive: cranpose_ui_graphics::DrawPrimitive::Rect {
                rect,
                brush: Brush::solid(color),
                stroke: None,
            },
            clip: None,
        })),
    })
}

fn direct_graph() -> LayerNode {
    support::layer_node(
        Some(NodeId(9_400)),
        WIDTH as f32,
        HEIGHT as f32,
        vec![solid_rect(
            Rect {
                x: 16.0,
                y: 12.0,
                width: 64.0,
                height: 48.0,
            },
            Color(0.2, 0.7, 0.3, 1.0),
        )],
    )
}

fn target_view(
    renderer: &support::LockedRenderer,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let device = renderer
        .try_device()
        .expect("renderer GPU device was not initialized");
    support::render_target(
        device,
        width,
        height,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    )
}

fn poison_device(renderer: &support::LockedRenderer) {
    let device = renderer
        .try_device()
        .expect("renderer GPU device was not initialized");
    let _ = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Deliberate Validation Error (zero width)"),
        size: wgpu::Extent3d {
            width: 0,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        texture_binding_view_dimension: None,
        format: wgpu::TextureFormat::Bgra8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    assert!(
        renderer.device_error_count_for_tests() >= 1,
        "the uncaptured-error handler must record the validation error"
    );
}

#[test]
fn screenshot_reports_canceled_render_and_recovers() {
    let mut renderer = match support::headless_renderer() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping screenshot recovery: headless WGPU init failed: {err}");
            return;
        }
    };
    renderer.scene_mut().describe(&direct_graph());
    let before = renderer
        .capture_frame(WIDTH, HEIGHT)
        .expect("clean capture");
    assert!(
        before
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[1] > pixel[0] && pixel[1] > pixel[2]),
        "the clean capture must contain the green rectangle"
    );
    poison_device(&renderer);
    assert!(
        renderer.capture_frame(WIDTH, HEIGHT).is_err(),
        "a canceled render must fail instead of returning blank pixels"
    );
    let after = renderer
        .capture_frame(WIDTH, HEIGHT)
        .expect("recovered capture");
    drop(renderer);
    assert_eq!(before.pixels, after.pixels);
}

#[test]
fn uncaptured_device_error_poisons_one_frame_then_recovers() {
    let mut renderer = match support::headless_renderer() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping device-error survival: headless WGPU init failed: {err}");
            return;
        }
    };
    renderer.scene_mut().describe(&direct_graph());
    let (texture, view) = target_view(&renderer, WIDTH, HEIGHT);

    let packet = renderer
        .build_frame_packet_for_tests(WIDTH, HEIGHT)
        .expect("direct graph must lower into a packet");
    let outcome = renderer
        .render_held_packet_for_tests(&texture, &view, WIDTH, HEIGHT, packet)
        .expect("the pre-error packet must draw");
    assert_eq!(outcome, PresentOutcome::Presented);
    assert_eq!(
        renderer.device_error_count_for_tests(),
        0,
        "a clean frame must record no device errors"
    );

    poison_device(&renderer);

    let packet = renderer
        .build_frame_packet_for_tests(WIDTH, HEIGHT)
        .expect("the post-error build must lower normally");
    let outcome = renderer
        .render_held_packet_for_tests(&texture, &view, WIDTH, HEIGHT, packet)
        .expect("a device-error skip is a protocol outcome, not a draw error");
    assert_eq!(
        outcome,
        PresentOutcome::Cancelled(CancelReason::DeviceError),
        "the frame after an uncaptured device error must cancel, not encode"
    );

    let packet = renderer
        .build_frame_packet_for_tests(WIDTH, HEIGHT)
        .expect("the recovery build must lower normally");
    let outcome = renderer
        .render_held_packet_for_tests(&texture, &view, WIDTH, HEIGHT, packet)
        .expect("the recovery packet must draw");
    drop(renderer);
    assert_eq!(
        outcome,
        PresentOutcome::Presented,
        "one skipped frame per poisoning — the next packet must present"
    );
}

#[test]
fn destroyed_device_reports_loss_on_next_frame_without_external_poll() {
    let format = wgpu::TextureFormat::Bgra8UnormSrgb;
    let (_lock, mut renderer, target) = match present_runtime_contract::threaded_parts(format) {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("skipping destroyed-device loss test: headless WGPU init failed: {err}");
            return;
        }
    };
    let losses = Arc::new(AtomicUsize::new(0));
    let losses_for_handler = Arc::clone(&losses);
    renderer.set_device_lost_handler(Arc::new(move || {
        losses_for_handler.fetch_add(1, Ordering::SeqCst);
    }));
    renderer.init_gpu_compiling_inline_for_tests(target.clone());

    let (texture, view) = support::render_target(
        &target.device,
        WIDTH,
        HEIGHT,
        format,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    renderer.scene_mut().describe(&direct_graph());
    let first_packet = renderer
        .build_frame_packet_for_tests(WIDTH, HEIGHT)
        .expect("direct graph must lower into a packet");
    let first_outcome = renderer
        .render_held_packet_for_tests(&texture, &view, WIDTH, HEIGHT, first_packet)
        .expect("the initial frame must draw");
    assert_eq!(first_outcome, PresentOutcome::Presented);

    target.device.destroy();

    let changed = support::layer_node(
        Some(NodeId(9_400)),
        WIDTH as f32,
        HEIGHT as f32,
        vec![solid_rect(
            Rect {
                x: 16.0,
                y: 12.0,
                width: 64.0,
                height: 48.0,
            },
            Color(0.6, 0.7, 0.3, 1.0),
        )],
    );
    renderer.scene_mut().describe(&changed);
    let second_packet = renderer
        .build_frame_packet_for_tests(WIDTH, HEIGHT)
        .expect("changed graph must lower into a packet");
    let second_result =
        renderer.render_held_packet_for_tests(&texture, &view, WIDTH, HEIGHT, second_packet);
    assert!(
        second_result.is_err(),
        "a frame submitted after device.destroy() must fail, got {second_result:?}"
    );
    assert_eq!(
        losses.load(Ordering::SeqCst),
        1,
        "a frame attempted after device.destroy() must notify the loss handler once without an external poll"
    );

    let third_packet = renderer
        .build_frame_packet_for_tests(WIDTH, HEIGHT)
        .expect("post-loss graph must lower into a packet");
    let third_outcome = renderer
        .render_held_packet_for_tests(&texture, &view, WIDTH, HEIGHT, third_packet)
        .expect("subsequent frame after loss cancels cleanly");
    assert_eq!(
        third_outcome,
        PresentOutcome::Cancelled(CancelReason::DeviceLost)
    );

    // Draining the earlier submission afterward must not invoke the handler a
    // second time.
    let _ = target.device.poll(wgpu::PollType::wait_indefinitely());
    drop(renderer);
    assert_eq!(
        losses.load(Ordering::SeqCst),
        1,
        "draining queued work after early loss detection must not double-notify"
    );
}
