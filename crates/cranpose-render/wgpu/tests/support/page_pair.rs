use std::time::Duration;

use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::{CapturedFrame, RenderStatsSnapshot, WgpuRenderer};

pub(crate) type FrameSample = (CapturedFrame, RenderStatsSnapshot);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeptFrameMode {
    Fresh,
    Kept,
}

pub(crate) const SWAPCHAIN_PARITY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
pub(crate) const SWAPCHAIN_PARITY_FRAME: Duration = Duration::from_nanos(16_666_667);

const SWAPCHAIN_PARITY_USAGES: wgpu::TextureUsages = wgpu::TextureUsages::RENDER_ATTACHMENT
    .union(wgpu::TextureUsages::COPY_SRC)
    .union(wgpu::TextureUsages::COPY_DST)
    .union(wgpu::TextureUsages::TEXTURE_BINDING);

pub(crate) struct SwapchainParityTargets {
    device: wgpu::Device,
    queue: wgpu::Queue,
    kept: (wgpu::Texture, wgpu::TextureView),
    fresh: (wgpu::Texture, wgpu::TextureView),
    buffer_width: u32,
}

impl SwapchainParityTargets {
    pub(crate) fn new(
        renderer: &WgpuRenderer,
        (buffer_width, buffer_height): (u32, u32),
        format: wgpu::TextureFormat,
    ) -> Self {
        let device = renderer.try_device().expect("device").clone();
        let queue = renderer.try_queue_for_tests().expect("queue").clone();
        let kept = super::render_target(
            &device,
            buffer_width,
            buffer_height,
            format,
            SWAPCHAIN_PARITY_USAGES,
        );
        let fresh = super::render_target(
            &device,
            buffer_width,
            buffer_height,
            format,
            SWAPCHAIN_PARITY_USAGES,
        );
        Self {
            device,
            queue,
            kept,
            fresh,
            buffer_width,
        }
    }

    pub(crate) fn draw_and_compare(
        &self,
        shell: &mut AppShell<WgpuRenderer>,
        frame: Duration,
        label: &str,
        mode: KeptFrameMode,
    ) -> RenderStatsSnapshot {
        shell.update_after_exact_interval(frame);
        let kept = mode == KeptFrameMode::Kept;
        super::draw_settled(shell.renderer(), |renderer| {
            renderer.render_swapchain_image_for_tests(&self.kept.0, &self.kept.1, 0, 1, kept)
        })
        .expect("kept frame renders");
        let stats = shell
            .renderer()
            .last_frame_stats()
            .expect("frame statistics");
        let kept_pixels = super::read_texture(&self.device, &self.queue, &self.kept.0);

        super::render_drawn(shell.renderer(), &self.fresh.0, &self.fresh.1)
            .expect("fresh frame renders");
        let fresh_pixels = super::read_texture(&self.device, &self.queue, &self.fresh.0);
        super::assert_same_bytes(label, self.buffer_width, &kept_pixels, &fresh_pixels);
        stats
    }
}

// How a page is drawn: `toggle` is a debug toggle that is on meanwhile.
pub(crate) struct PageRun {
    pub(crate) page: fn(),
    pub(crate) toggle: Option<&'static str>,
}

// One frame of each page at one pixel a dp, or nothing where no GPU answers.
pub(crate) fn capture_page_pair(
    (width, height): (u32, u32),
    first: PageRun,
    second: PageRun,
) -> Option<(FrameSample, FrameSample)> {
    let (_lock, first_renderer, second_renderer) =
        match super::headless_renderer_pair_on_shared_device(wgpu::TextureFormat::Rgba8UnormSrgb) {
            Ok(parts) => parts,
            Err(err) => {
                eprintln!("skipping (headless WGPU init failed): {err}");
                return None;
            }
        };
    let run = |renderer, spec: PageRun| {
        if let Some(toggle) = spec.toggle {
            cranpose_core::debug_toggles::set_debug_toggle(toggle, Some("1"));
        }
        let root_key = cranpose_core::location_key(file!(), line!(), column!());
        let mut shell = AppShell::new(renderer, root_key, spec.page);
        shell.set_viewport(width as f32, height as f32);
        shell.set_buffer_size(width, height);
        shell.update();
        shell.update();
        let frame = super::settle(|| {
            let (frame, stats) = super::warm_shell_frame(&mut shell, width, height);
            (stats, (frame, stats))
        });
        if let Some(toggle) = spec.toggle {
            cranpose_core::debug_toggles::set_debug_toggle(toggle, None);
        }
        frame
    };
    Some((run(first_renderer, first), run(second_renderer, second)))
}

pub(crate) fn assert_within_one_lsb(label: &str, width: u32, a: &[u8], b: &[u8]) {
    super::assert_bytes_within(label, width, a, b, 1);
    let differing = a.iter().zip(b).filter(|(x, y)| x != y).count();
    assert!(
        differing <= 16,
        "{label}: {differing} bytes differed by 1 LSB (limit 16)"
    );
}

// Constant-folded shader overrides can cause Vulkan/NIR compilers (Intel ANV)
// to contract an FMA differently than uniform loads on a handful of half-step
// boundary pixels; require exact bytes on Metal and at most 1 LSB on <= 16
// bytes (out of 1.38M) on other backends.
pub(crate) fn assert_specialization_parity(label: &str, width: u32, a: &[u8], b: &[u8]) {
    if super::renders_copy_free() {
        super::assert_same_bytes(label, width, a, b);
        return;
    }
    assert_within_one_lsb(label, width, a, b);
}
