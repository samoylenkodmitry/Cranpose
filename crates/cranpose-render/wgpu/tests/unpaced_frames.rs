// Frames drawn into textures, which no swapchain acquire paces, faster than
// the GPU finishes them.

use cranpose_render_common::Renderer;
use cranpose_render_wgpu::{CancelReason, PresentOutcome};
use cranpose_ui_graphics::{Color, Rect};

use crate::support::{self, heavy_page, heavy_page::SIZE};

const FRAMES: usize = 96;
// Three upload rings, each with at most a frame's buffers past the bound of
// buffers that wait for the GPU.
const MOST_UPLOAD_BUFFERS: u32 = 3 * 8;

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
        renderer.scene_mut().describe(&heavy_page::page(frame));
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
    renderer.scene_mut().describe(&heavy_page::page(FRAMES));
    let (outcome, _) = renderer
        .draw_unpaced(&texture, &view)
        .expect("frame renders");
    assert_eq!(
        outcome,
        PresentOutcome::Presented,
        "a frame after the GPU caught up was not drawn"
    );
}

// Unpaced frames of the heavy page until one is deferred: the GPU then runs
// behind. `None` when the GPU kept up, as on a device whose rings copy.
fn run_behind(renderer: &mut support::LockedRenderer) -> Option<()> {
    let device = renderer.try_device().expect("device").clone();
    let (texture, view) = support::render_target(
        &device,
        SIZE,
        SIZE,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    (0..FRAMES)
        .any(|frame| {
            renderer.scene_mut().describe(&heavy_page::page(frame));
            let (outcome, _) = renderer
                .draw_unpaced(&texture, &view)
                .expect("frame renders or defers");
            outcome == PresentOutcome::Cancelled(CancelReason::UploadsBehind)
        })
        .then_some(())
}

fn red_page() -> cranpose_render_common::graph::LayerNode {
    let side = SIZE as f32;
    let full = Rect {
        x: 0.0,
        y: 0.0,
        width: side,
        height: side,
    };
    support::page_graph(
        SIZE,
        SIZE,
        vec![support::solid_rect(full, Color::from_rgb_u8(255, 0, 0))],
    )
}

fn center(pixels: &[u8]) -> &[u8] {
    let at = ((SIZE / 2 * SIZE + SIZE / 2) * 4) as usize;
    &pixels[at..at + 4]
}

// A frame rendered into a texture the caller hands in, while the GPU still
// reads the upload buffers of many earlier frames, either draws or reports
// its deferral and leaves the texture as it was; drawn again once the GPU
// caught up, it draws. No caller reads a skipped frame as drawn: before, the
// call said it drew and the texture kept what it held.
#[test]
fn a_frame_rendered_into_the_callers_texture_draws_or_reports_its_deferral() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    if run_behind(&mut renderer).is_none() {
        eprintln!("skipping: the GPU kept up with the unpaced frames");
        return;
    }
    let device = renderer.try_device().expect("device").clone();
    let queue = renderer.try_queue_for_tests().expect("queue").clone();
    let (target, target_view) = support::render_target(
        &device,
        SIZE,
        SIZE,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    renderer.scene_mut().describe(&red_page());
    let outcome = renderer
        .render_into(&target, &target_view)
        .expect("frame renders or defers");
    let red = [0, 0, 255, 255];
    let drawn = center(&support::read_texture(&device, &queue, &target)) == red;
    assert!(
        matches!(
            (outcome, drawn),
            (PresentOutcome::Presented, true)
                | (
                    PresentOutcome::Cancelled(CancelReason::UploadsBehind),
                    false
                )
        ),
        "the call said {outcome:?} while the texture {} the frame",
        if drawn { "held" } else { "lacked" }
    );
    support::render_drawn(&mut renderer, &target, &target_view).expect("frame drawn again");
    assert_eq!(
        center(&support::read_texture(&device, &queue, &target)),
        red,
        "the frame drawn again after the GPU caught up"
    );
}

// A screenshot is taken outside the frame loop: while the GPU runs behind, it
// waits for the GPU and draws. Before, it failed as not completed.
#[test]
fn a_screenshot_while_the_gpu_runs_behind_waits_and_draws() {
    let Ok(mut renderer) = support::headless_renderer() else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    // A first screenshot builds what screenshots need, so the one taken
    // behind starts at once.
    renderer.scene_mut().describe(&red_page());
    renderer
        .capture_frame(SIZE, SIZE)
        .expect("the first screenshot");
    if run_behind(&mut renderer).is_none() {
        eprintln!("skipping: the GPU kept up with the unpaced frames");
        return;
    }
    renderer.scene_mut().describe(&red_page());
    let frame = renderer
        .capture_frame(SIZE, SIZE)
        .expect("the screenshot draws");
    assert_eq!(
        center(&frame.pixels),
        [255, 0, 0, 255],
        "the screenshot's frame"
    );
}

// The swapchain images a launch draws round, as the launch bench hands them.
const IMAGES: u32 = 3;
// Frames of a still scene: past the longest run of frames a target skips
// working out the damage of (256).
const STILL_FRAMES: usize = 280;

// Frames that change most of the window, drawn faster than the GPU finishes
// them, make the target skip working out their damage. A scene that holds
// still after them rests once the GPU caught up: each swapchain image draws
// what it lacks once, and every frame after draws nothing. Before, the frame
// that ended the skips drew every image whole again.
#[test]
fn a_still_scene_rests_after_the_gpu_ran_behind() {
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let Ok(mut renderer) = support::headless_renderer_with_display_format(format) else {
        eprintln!("skipping (headless WGPU init failed)");
        return;
    };
    let device = renderer.try_device().expect("device").clone();
    let images: Vec<_> = (0..IMAGES)
        .map(|_| {
            support::render_target(
                &device,
                SIZE,
                SIZE,
                format,
                wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::TEXTURE_BINDING,
            )
        })
        .collect();
    let mut held = [false; IMAGES as usize];
    let mut slot = 0u32;
    let mut draw = |renderer: &mut support::LockedRenderer| {
        let index = slot % IMAGES;
        slot += 1;
        let (texture, view) = &images[index as usize];
        let image = (index, IMAGES, held[index as usize]);
        let (outcome, stats) = renderer
            .draw_image(texture, view, image)
            .expect("frame renders or defers");
        held[index as usize] |= outcome == PresentOutcome::Presented;
        (outcome, (stats.pass_count, stats.repainted_pixels))
    };
    let behind = PresentOutcome::Cancelled(CancelReason::UploadsBehind);
    let deferred = (0..FRAMES)
        .filter(|&frame| {
            renderer.scene_mut().describe(&heavy_page::page(frame));
            draw(&mut renderer).0 == behind
        })
        .count();
    eprintln!("{deferred} of {FRAMES} frames deferred before the scene held still");
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("the GPU catches up");
    renderer.scene_mut().describe(&red_page());
    let mut drawn = Vec::with_capacity(STILL_FRAMES);
    for _ in 0..STILL_FRAMES {
        let (outcome, drew) = draw(&mut renderer);
        assert_ne!(
            outcome, behind,
            "a still frame after the GPU caught up was deferred"
        );
        drawn.push(drew);
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU finishes the frame");
    }
    let late: Vec<_> = drawn
        .iter()
        .enumerate()
        .skip(IMAGES as usize)
        .filter(|(_, drew)| **drew != (0, 0))
        .collect();
    assert!(
        late.is_empty(),
        "still frames after each image's catch-up drew (frame, (passes, pixels)): {late:?}"
    );
}

#[derive(Clone, Copy)]
enum PostLossPath {
    SyncRender,
    HeldPacket,
}

fn gpu_heavy_shader_page(frame: u8) -> cranpose_render_common::graph::LayerNode {
    use cranpose_render_common::graph::{ProjectiveTransform, RenderNode};
    use cranpose_ui_graphics::{
        GraphicsLayer, RUNTIME_SHADER_PRELUDE_WGSL, RenderEffect, RuntimeShader,
    };

    let source = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
@fragment\n\
fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
    var acc = vec4<f32>(input.uv.x + u[0].x, input.uv.y, 0.25, 1.0);\n\
    for (var i = 0u; i < 4096u; i = i + 1u) {{\n\
        acc = fract(acc * 1.00013 + vec4<f32>(0.0007, 0.0011, 0.0013, 0.0));\n\
    }}\n\
    return vec4<f32>(acc.rgb, 1.0);\n\
}}"
    );
    let side = 1024.0;
    let shift = f32::from(frame % 32);
    let mut shader = RuntimeShader::new(&source);
    shader.set_float(0, shift * 0.01);
    let child = RenderNode::Layer(Box::new(crate::shared_test_support::layer_node(
        Rect {
            x: 0.0,
            y: 0.0,
            width: side,
            height: side,
        },
        ProjectiveTransform::translation(0.0, 0.0),
        GraphicsLayer {
            render_effect: Some(RenderEffect::runtime_shader(shader)),
            ..GraphicsLayer::default()
        },
        vec![support::solid_rect(
            Rect {
                x: shift,
                y: 0.0,
                width: side - shift,
                height: side,
            },
            Color::from_rgb_u8(255, frame, 0),
        )],
    )));
    support::page_graph(1024, 1024, vec![child])
}

fn dedicated_mapped_target(
    surface_format: wgpu::TextureFormat,
) -> Result<
    (
        std::sync::MutexGuard<'static, ()>,
        cranpose_render_wgpu::WgpuRenderer,
        cranpose_render_wgpu::GpuTarget,
    ),
    String,
> {
    let lock = support::gpu_test_lock();
    let adapter = support::device::headless_adapter(wgpu::Backends::all())?;
    let required_features = cranpose_render_wgpu::optional_device_features(&adapter);
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Unpaced Device Loss Test Device"),
        required_features,
        ..Default::default()
    }))
    .map_err(|err| format!("device request failed: {err:?}"))?;
    let target = cranpose_render_wgpu::GpuTarget::on_adapter(
        &adapter,
        std::sync::Arc::new(device),
        std::sync::Arc::new(queue),
        surface_format,
    );
    Ok((
        lock,
        cranpose_render_wgpu::WgpuRenderer::new(&[support::TEST_FONT]),
        target,
    ))
}

fn verify_device_loss_while_uploads_behind(path: PostLossPath) {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let format = wgpu::TextureFormat::Bgra8UnormSrgb;
    let (_lock, mut renderer, target) = match dedicated_mapped_target(format) {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("skipping (headless WGPU init failed: {err})");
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
        1024,
        1024,
        format,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    // Warm the shader pipeline once so subsequent submits queue back-to-back.
    renderer.scene_mut().describe(&gpu_heavy_shader_page(0));
    let warmup = renderer
        .render_swapchain_image_for_tests(&texture, &view, 0, 1, false)
        .expect("warmup frame renders");
    assert_eq!(
        warmup,
        PresentOutcome::Presented,
        "warmup frame must present before filling upload generations"
    );
    drop(target.device.poll(wgpu::PollType::wait_indefinitely()));

    let behind = (1..=32u8).any(|frame| {
        renderer.scene_mut().describe(&gpu_heavy_shader_page(frame));
        renderer
            .render_swapchain_image_for_tests(&texture, &view, 0, 1, false)
            .expect("frame renders or defers")
            == PresentOutcome::Cancelled(CancelReason::UploadsBehind)
    });
    if !behind {
        eprintln!("skipping: the GPU kept up with the unpaced frames");
        return;
    }

    renderer.scene_mut().describe(&gpu_heavy_shader_page(33));
    let held_packet = matches!(path, PostLossPath::HeldPacket).then(|| {
        renderer
            .build_frame_packet_for_tests(1024, 1024)
            .expect("packet builds before loss")
    });
    target.device.destroy();

    let outcome = match path {
        PostLossPath::SyncRender => renderer
            .render_swapchain_image_for_tests(&texture, &view, 0, 1, false)
            .expect("destroyed device cancels cleanly while uploads are behind"),
        PostLossPath::HeldPacket => renderer
            .render_held_packet_for_tests(
                &texture,
                &view,
                1024,
                1024,
                held_packet.expect("held packet"),
            )
            .expect("destroyed device cancels held packet cleanly while uploads are behind"),
    };
    assert_eq!(
        outcome,
        PresentOutcome::Cancelled(CancelReason::DeviceLost),
        "a destroyed device must report DeviceLost rather than UploadsBehind"
    );
    assert_eq!(
        losses.load(Ordering::SeqCst),
        1,
        "detecting a destroyed device while uploads are behind must notify loss once"
    );
}

#[test]
fn destroyed_device_while_uploads_behind_reports_device_lost() {
    verify_device_loss_while_uploads_behind(PostLossPath::SyncRender);
    verify_device_loss_while_uploads_behind(PostLossPath::HeldPacket);
}
