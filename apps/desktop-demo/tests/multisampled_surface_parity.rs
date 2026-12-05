// Public-entry pixel parity tests across surface sample counts (1, 2, 4, 8):
// compares displayed surface pixels against `capture_frame` and CPU
// `PixelsRenderer` output for 2D draws, `Multisample::Off` scenes, overlapping
// `Multisample::X4` scenes, shifted glass reads, direct 4x scenes with 2D
// overlays, and shifted opaque-prefix surface copies.

use std::sync::{mpsc, Arc};

use cranpose_app_shell::{default_root_key, AppShell};
use cranpose_render_pixels::PixelsRenderer;
use cranpose_render_wgpu::{GpuTarget, RenderStatsSnapshot, WgpuRenderer};
use desktop_app::{
    fonts::DEMO_FONTS,
    test_screens::webgl_msaa_parity::{
        WebglMsaaCase, WebglMsaaParityScreen, PARITY_HEIGHT, PARITY_WIDTH,
    },
};

use crate::gpu_test_device::headless_adapter;

const DIRECT_USAGES: wgpu::TextureUsages = wgpu::TextureUsages::RENDER_ATTACHMENT
    .union(wgpu::TextureUsages::COPY_SRC)
    .union(wgpu::TextureUsages::COPY_DST)
    .union(wgpu::TextureUsages::TEXTURE_BINDING);

struct DisplayRun {
    presented: Vec<u8>,
    captured: Vec<u8>,
    passes: u32,
}

fn read_rgba_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
) -> Vec<u8> {
    let width = texture.width();
    let height = texture.height();
    let row_bytes = width * 4;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded_row = row_bytes.div_ceil(align) * align;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("parity surface readback"),
        size: u64::from(padded_row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("parity surface readback encoder"),
    });
    let layout = wgpu::TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(padded_row),
        rows_per_image: Some(height),
    };
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout,
        },
        texture.size(),
    );
    let submission = queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    let (tx, rx) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        drop(tx.send(res));
    });
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: None,
        })
        .expect("GPU wait for surface readback");
    rx.recv()
        .expect("readback channel")
        .expect("map_async readback");
    let mapped = slice.get_mapped_range().expect("mapped surface buffer");
    let mut pixels = vec![0u8; (row_bytes * height) as usize];
    for row in 0..height as usize {
        let src = row * padded_row as usize;
        let dst = row * row_bytes as usize;
        pixels[dst..dst + row_bytes as usize]
            .copy_from_slice(&mapped[src..src + row_bytes as usize]);
    }
    drop(mapped);
    buffer.unmap();
    pixels
}

fn mount_shell<R: cranpose_render_common::Renderer + 'static>(
    renderer: R,
    case: WebglMsaaCase,
) -> AppShell<R>
where
    R::Error: std::fmt::Debug,
{
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        default_root_key(),
        move || WebglMsaaParityScreen(case),
        (PARITY_WIDTH, PARITY_HEIGHT),
        (PARITY_WIDTH as f32, PARITY_HEIGHT as f32),
        1.0,
    );
    shell.update();
    shell.update();
    shell
}

fn build_shell(
    case: WebglMsaaCase,
    surface_samples: u32,
) -> Option<(Arc<wgpu::Device>, Arc<wgpu::Queue>, AppShell<WgpuRenderer>)> {
    let adapter = headless_adapter(wgpu::Backends::all()).ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Multisampled Surface Parity Device"),
        required_features: cranpose_render_wgpu::optional_device_features(&adapter),
        required_limits: wgpu::Limits::default(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::default(),
        trace: wgpu::Trace::Off,
    }))
    .ok()?;
    let device = Arc::new(device);
    let queue = Arc::new(queue);
    let mut renderer = WgpuRenderer::new(DEMO_FONTS);
    renderer.set_surface_samples(Some(surface_samples));
    renderer.init_gpu_compiling_inline_for_tests(GpuTarget::on_adapter(
        &adapter,
        Arc::clone(&device),
        Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8Unorm,
    ));
    Some((device, queue, mount_shell(renderer, case)))
}

fn surface_target(device: &wgpu::Device) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("parity presentable target"),
        size: wgpu::Extent3d {
            width: PARITY_WIDTH,
            height: PARITY_HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: DIRECT_USAGES,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn render_case(case: WebglMsaaCase, surface_samples: u32) -> Option<DisplayRun> {
    let (device, queue, mut shell) = build_shell(case, surface_samples)?;
    let (texture, view) = surface_target(&device);
    let captured = shell
        .renderer()
        .capture_frame_with_scale(PARITY_WIDTH, PARITY_HEIGHT, 1.0)
        .expect("capture_frame should succeed")
        .pixels;
    shell
        .renderer()
        .render(&texture, &view, PARITY_WIDTH, PARITY_HEIGHT)
        .expect("surface render should succeed");
    let stats: RenderStatsSnapshot = shell
        .renderer()
        .last_frame_stats()
        .expect("frame stats after render");
    let presented = read_rgba_texture(&device, &queue, &texture);
    Some(DisplayRun {
        presented,
        captured,
        passes: stats.pass_count,
    })
}

fn render_cpu(case: WebglMsaaCase) -> Vec<u8> {
    let mut shell = mount_shell(PixelsRenderer::with_fonts(DEMO_FONTS), case);
    let mut pixels = vec![0u8; (PARITY_WIDTH * PARITY_HEIGHT * 4) as usize];
    shell
        .renderer()
        .draw_scaled(&mut pixels, PARITY_WIDTH, PARITY_HEIGHT, 1.0);
    pixels
}

fn crop_rgba(pixels: &[u8], (x0, y0, w, h): (u32, u32, u32, u32)) -> Vec<u8> {
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in y0..y0 + h {
        let row = (y * PARITY_WIDTH + x0) as usize * 4;
        out.extend_from_slice(&pixels[row..row + (w * 4) as usize]);
    }
    out
}

fn assert_pixels_match(label: &str, width: u32, left: &[u8], right: &[u8], max_channel_diff: u8) {
    assert_eq!(left.len(), right.len(), "{label}: buffer length mismatch");
    let mut diff_pixels = 0usize;
    let mut max_diff = 0u8;
    let mut first = None;
    for (idx, (a, b)) in left
        .as_chunks::<4>()
        .0
        .iter()
        .zip(right.as_chunks::<4>().0)
        .enumerate()
    {
        let px_diff = a
            .iter()
            .zip(b.iter())
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap_or(0);
        if px_diff > max_channel_diff {
            diff_pixels += 1;
            if first.is_none() {
                let stride = width as usize;
                let x = idx % stride;
                let y = idx / stride;
                first = Some((x, y, *a, *b));
            }
        }
        max_diff = max_diff.max(px_diff);
    }
    assert_eq!(
        diff_pixels, 0,
        "{label}: {diff_pixels} pixels differed past tolerance {max_channel_diff} (max={max_diff}, first={first:?})"
    );
}

#[test]
fn ordinary_2d_composes_off_multisampled_surface_and_matches_capture_and_cpu() {
    let cpu = render_cpu(WebglMsaaCase::Ordinary2d);
    let Some(single) = render_case(WebglMsaaCase::Ordinary2d, 1) else {
        return;
    };
    // Compare the whole frame against capture (including fractional unturned
    // fill rects and filled rounded rects), and integer fill rect, stroked
    // rounded rect, diagonal chevron lines, and static text against CPU
    // PixelsRenderer (which uses analytic SDF on strokes/lines and binary
    // pixel-center fill on rects).
    let cpu_regions = [
        ("integer rect", (16, 12, 76, 44)),
        ("stroked rounded rect", (114, 22, 94, 62)),
        ("chevron lines", (222, 36, 46, 30)),
        ("text label", (20, 124, 140, 48)),
    ];
    assert_pixels_match(
        "2D 1x display vs capture",
        PARITY_WIDTH,
        &single.presented,
        &single.captured,
        0,
    );
    for (name, rect) in cpu_regions {
        assert_pixels_match(
            &format!("2D 1x {name} vs CPU"),
            rect.2,
            &crop_rgba(&single.presented, rect),
            &crop_rgba(&cpu, rect),
            2,
        );
    }

    for samples in [2, 4, 8] {
        let run = render_case(WebglMsaaCase::Ordinary2d, samples).expect("headless device");
        assert_pixels_match(
            &format!("2D {samples}x display vs capture"),
            PARITY_WIDTH,
            &run.presented,
            &run.captured,
            0,
        );
        for (name, rect) in cpu_regions {
            assert_pixels_match(
                &format!("2D {samples}x {name} vs CPU"),
                rect.2,
                &crop_rgba(&run.presented, rect),
                &crop_rgba(&cpu, rect),
                2,
            );
        }
        assert_eq!(
            run.passes,
            single.passes + 1,
            "pure 2D on a {samples}x surface must compose single-sampled then convert"
        );
    }
}

#[test]
fn multisample_off_scene_composes_off_multisampled_surface_and_matches_capture() {
    let Some(single) = render_case(WebglMsaaCase::SceneOff, 1) else {
        return;
    };
    assert_pixels_match(
        "Off 1x display vs capture",
        PARITY_WIDTH,
        &single.presented,
        &single.captured,
        0,
    );

    for samples in [2, 4, 8] {
        let run = render_case(WebglMsaaCase::SceneOff, samples).expect("headless device");
        assert_pixels_match(
            &format!("Off {samples}x display vs capture"),
            PARITY_WIDTH,
            &run.presented,
            &run.captured,
            0,
        );
        assert_eq!(
            run.passes,
            single.passes + 1,
            "Multisample::Off on a {samples}x surface must compose single-sampled then convert"
        );
    }
}

#[test]
fn overlapping_x4_scenes_keep_separate_resolve_boundaries_on_multisampled_surfaces() {
    let Some(single) = render_case(WebglMsaaCase::OverlappingX4, 1) else {
        return;
    };
    assert_pixels_match(
        "Overlap 1x display vs capture",
        PARITY_WIDTH,
        &single.presented,
        &single.captured,
        0,
    );
    let purple_edges = single
        .presented
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[0] > 40 && px[2] > 80)
        .count();
    assert!(
        purple_edges > 10,
        "coincident half-covered red and blue edges must resolve separately into purple pixels (got {purple_edges})"
    );

    for samples in [2, 4, 8] {
        let run = render_case(WebglMsaaCase::OverlappingX4, samples).expect("headless device");
        assert_pixels_match(
            &format!("Overlap {samples}x display vs capture"),
            PARITY_WIDTH,
            &run.presented,
            &run.captured,
            0,
        );
        assert_eq!(
            run.passes,
            single.passes + 1,
            "overlapping X4 scenes on a {samples}x surface must compose separately then convert"
        );
    }
}

#[test]
fn shifted_glass_scene_composes_off_multisampled_surface_and_matches_capture() {
    let Some(single) = render_case(WebglMsaaCase::ShiftedGlass, 1) else {
        return;
    };
    assert_pixels_match(
        "Glass 1x display vs capture",
        PARITY_WIDTH,
        &single.presented,
        &single.captured,
        0,
    );

    for samples in [2, 4, 8] {
        let run = render_case(WebglMsaaCase::ShiftedGlass, samples).expect("headless device");
        assert_pixels_match(
            &format!("Glass {samples}x display vs capture"),
            PARITY_WIDTH,
            &run.presented,
            &run.captured,
            0,
        );
        assert_eq!(
            run.passes,
            single.passes + 1,
            "glass on a {samples}x surface must compose single-sampled then convert"
        );
    }
}

#[test]
fn single_x4_scene_with_2d_overlay_uses_direct_4x_surface_and_rejects_mismatched_counts() {
    let Some(single) = render_case(WebglMsaaCase::DirectX4Overlay, 1) else {
        return;
    };
    let direct_4x = render_case(WebglMsaaCase::DirectX4Overlay, 4).expect("headless device");
    // Direct 4x skips the offscreen MSAA resolve composite and the output convert pass.
    // On a single-sampled native texture simulating WebGL2's 4x default framebuffer,
    // the 2D overlay band (fractional unturned rect, rounded pill, chevron, text)
    // uses SHAPE_MULTISAMPLED and must match the single-sampled capture pixel-for-pixel.
    let overlay_rect = (0, 182, PARITY_WIDTH, 48);
    assert_pixels_match(
        "Direct 4x 2D overlay vs capture",
        overlay_rect.2,
        &crop_rgba(&direct_4x.presented, overlay_rect),
        &crop_rgba(&direct_4x.captured, overlay_rect),
        0,
    );
    assert!(
        direct_4x.passes <= single.passes,
        "direct 4x surface must not add an output conversion pass (4x={} vs 1x={})",
        direct_4x.passes,
        single.passes
    );

    for mismatched in [2, 8] {
        let run = render_case(WebglMsaaCase::DirectX4Overlay, mismatched).expect("headless device");
        assert_pixels_match(
            &format!("Direct {mismatched}x fallback vs capture"),
            PARITY_WIDTH,
            &run.presented,
            &run.captured,
            0,
        );
        assert!(
            run.passes > direct_4x.passes,
            "mismatched {mismatched}x surface must compose then convert ({} <= direct {})",
            run.passes,
            direct_4x.passes
        );
    }
}

#[test]
fn shifted_opaque_prefix_copy_on_direct_4x_surface_matches_capture_across_frames() {
    let card_rect = (48, 24, 180, 56);
    for samples in [1, 2, 4, 8] {
        let Some((device, queue, mut shell)) =
            build_shell(WebglMsaaCase::ShiftedDirectCopy, samples)
        else {
            return;
        };
        let (texture, view) = surface_target(&device);
        let mut first_prefix = Vec::new();
        for frame_index in 0..4u32 {
            let t = i64::from(frame_index + 1) * 50;
            shell.set_cursor_at_time(10.0, 10.0, Some(t));
            shell.pointer_pressed_at_time(Some(t));
            shell.pointer_released_at_time(Some(t + 10));
            shell.update();
            shell
                .renderer()
                .render(&texture, &view, PARITY_WIDTH, PARITY_HEIGHT)
                .expect("shifted prefix frame render");
            let presented = read_rgba_texture(&device, &queue, &texture);
            let captured = shell
                .renderer()
                .capture_frame_with_scale(PARITY_WIDTH, PARITY_HEIGHT, 1.0)
                .expect("shifted prefix capture")
                .pixels;
            let card = crop_rgba(&presented, card_rect);
            let cap_card = crop_rgba(&captured, card_rect);
            assert_pixels_match(
                &format!("Shifted prefix {samples}x frame {frame_index} card vs capture"),
                card_rect.2,
                &card,
                &cap_card,
                0,
            );
            if frame_index == 0 {
                first_prefix = card;
            } else {
                assert_pixels_match(
                    &format!("Shifted prefix {samples}x frame {frame_index} vs frame 0"),
                    card_rect.2,
                    &card,
                    &first_prefix,
                    0,
                );
            }
        }
    }
}
