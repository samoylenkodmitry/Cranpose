// Public renderer verification of multi-damage WindowCut routing:
// a scene holding an image, a rounded drop shadow, and a blurred layer
// composite alongside separated plain regions (solid fills, rounded rects,
// clipped and unclipped text) repaints partial updates byte-for-byte equal to
// fresh whole-window draws across integer and fractional display scales.

use std::time::Duration;

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, mutableStateOf, remember};
use cranpose_render_wgpu::{RenderStatsSnapshot, WgpuRenderer};
use cranpose_ui::{
    Alignment, Box, BoxSpec, Color, ContentScale, GraphicsLayer, Image, LayerShape, Modifier,
    RenderEffect, Size, Text, TextStyle, composable,
};
use cranpose_ui_graphics::{ImageBitmap, RoundedCornerShape};

use crate::support;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const FRAME: Duration = Duration::from_nanos(16_666_667);
const WIDTH: u32 = 320;
const HEIGHT: u32 = 320;
const SCALES: [(f32, u32, u32); 2] = [(1.0, WIDTH, HEIGHT), (1.5, 480, 480)];

const TARGET_USAGES: wgpu::TextureUsages = wgpu::TextureUsages::RENDER_ATTACHMENT
    .union(wgpu::TextureUsages::COPY_SRC)
    .union(wgpu::TextureUsages::COPY_DST)
    .union(wgpu::TextureUsages::TEXTURE_BINDING);

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameMode {
    Fresh,
    Kept,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct MixedPageState {
    plain_a: MutableState<u32>,
    plain_b: MutableState<u32>,
    mixed_c: MutableState<u32>,
}

fn make_bitmap(rgba: [u8; 4]) -> ImageBitmap {
    ImageBitmap::from_rgba8(2, 2, rgba.repeat(4)).expect("solid test bitmap")
}

#[composable]
fn static_mixed_card(still_image: ImageBitmap) {
    // Top-left: static image, drop shadow, and blurred layer composite
    // so the scene as a whole contains every non-plain op/composite kind.
    Box(
        Modifier::empty()
            .offset(8.0, 8.0)
            .size(Size::new(116.0, 92.0))
            .drop_shadow(
                LayerShape::Rounded(RoundedCornerShape::uniform(8.0)),
                |shadow| {
                    shadow.radius = 6.0;
                    shadow.offset.y = 2.0;
                },
            )
            .rounded_corners(8.0)
            .background(Color(0.18, 0.22, 0.30, 1.0)),
        BoxSpec::default(),
        move || {
            Image(
                still_image.clone(),
                None,
                Modifier::empty()
                    .offset(8.0, 8.0)
                    .size(Size::new(36.0, 28.0)),
                Alignment::CENTER,
                ContentScale::FillBounds,
                1.0,
                None,
            );
            Box(
                Modifier::empty()
                    .offset(52.0, 16.0)
                    .size(Size::new(48.0, 48.0))
                    .graphics_layer(|| GraphicsLayer {
                        render_effect: Some(RenderEffect::blur(4.0)),
                        ..GraphicsLayer::default()
                    })
                    .background(Color(0.85, 0.35, 0.25, 0.9)),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

#[composable]
fn plain_cut_card(plain_a: MutableState<u32>) {
    // Top-right (plain cut A): solid fill + rounded rect + text, no image/shadow/composite.
    let a = plain_a.get();
    Box(
        Modifier::empty()
            .offset(196.0, 14.0)
            .size(Size::new(112.0, 76.0))
            .rounded_corners(6.0)
            .background(Color(0.14 + 0.14 * (a % 4) as f32, 0.34, 0.56, 1.0)),
        BoxSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .offset(8.0, 8.0)
                    .size(Size::new(24.0, 16.0))
                    .background(Color(0.92, 0.72 - 0.12 * (a % 3) as f32, 0.22, 1.0)),
                BoxSpec::default(),
                || {},
            );
            Text(
                format!("CutA {a}"),
                Modifier::empty().offset(8.0, 34.0),
                TextStyle::default(),
            );
        },
    );
}

#[composable]
fn clipped_plain_card(plain_b: MutableState<u32>) {
    // Bottom-left (plain cut B): clipped container with solid fill, rounded rect, and overflowing text.
    let b = plain_b.get();
    Box(
        Modifier::empty()
            .offset(12.0, 212.0)
            .size(Size::new(118.0, 84.0))
            .clip_to_bounds()
            .background(Color(0.16, 0.28 + 0.12 * (b % 4) as f32, 0.22, 1.0)),
        BoxSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .offset(6.0, 8.0)
                    .size(Size::new(42.0, 18.0))
                    .rounded_corners(5.0)
                    .background(Color(0.82, 0.42, 0.25 + 0.15 * (b % 3) as f32, 1.0)),
                BoxSpec::default(),
                || {},
            );
            Text(
                format!("ClippedCutB {b} overflow_text"),
                Modifier::empty().offset(6.0, 36.0),
                TextStyle::default(),
            );
        },
    );
}

#[composable]
fn mixed_cut_card(mixed_c: MutableState<u32>, mixed_image: ImageBitmap) {
    // Bottom-right (mixed cut C): dynamic text and fill beside an image and drop shadow.
    let c = mixed_c.get();
    Box(
        Modifier::empty()
            .offset(184.0, 206.0)
            .size(Size::new(124.0, 96.0))
            .drop_shadow(
                LayerShape::Rounded(RoundedCornerShape::uniform(6.0)),
                |shadow| {
                    shadow.radius = 4.0;
                    shadow.offset.y = 1.0;
                },
            )
            .rounded_corners(6.0)
            .background(Color(0.28, 0.18 + 0.12 * (c % 4) as f32, 0.36, 1.0)),
        BoxSpec::default(),
        move || {
            Image(
                mixed_image.clone(),
                None,
                Modifier::empty()
                    .offset(8.0, 8.0)
                    .size(Size::new(28.0, 24.0)),
                Alignment::CENTER,
                ContentScale::FillBounds,
                1.0,
                None,
            );
            Text(
                format!("MixC {c}"),
                Modifier::empty().offset(8.0, 44.0),
                TextStyle::default(),
            );
        },
    );
}

#[composable]
fn mixed_damage_page(state: MixedPageState, still_image: ImageBitmap, mixed_image: ImageBitmap) {
    Box(
        Modifier::empty()
            .fill_max_size()
            .background(Color(0.08, 0.09, 0.12, 1.0)),
        BoxSpec::default(),
        move || {
            static_mixed_card(still_image.clone());
            plain_cut_card(state.plain_a);
            clipped_plain_card(state.plain_b);
            mixed_cut_card(state.mixed_c, mixed_image.clone());
        },
    );
}

struct MixedCutHarness {
    shell: AppShell<WgpuRenderer>,
    state: MixedPageState,
    device: wgpu::Device,
    queue: wgpu::Queue,
    kept: (wgpu::Texture, wgpu::TextureView),
    fresh: (wgpu::Texture, wgpu::TextureView),
    buffer_width: u32,
    whole_pixels: u64,
}

impl MixedCutHarness {
    fn new(renderer: WgpuRenderer, (scale, buffer_width, buffer_height): (f32, u32, u32)) -> Self {
        let device = renderer.try_device().expect("device").clone();
        let queue = renderer.try_queue_for_tests().expect("queue").clone();
        let kept =
            support::render_target(&device, buffer_width, buffer_height, FORMAT, TARGET_USAGES);
        let fresh =
            support::render_target(&device, buffer_width, buffer_height, FORMAT, TARGET_USAGES);
        let still_image = make_bitmap([220, 90, 50, 255]);
        let mixed_image = make_bitmap([55, 165, 225, 255]);
        let slot = std::rc::Rc::new(std::cell::Cell::new(None::<MixedPageState>));
        let capture = std::rc::Rc::clone(&slot);
        let shell = AppShell::new_with_size_and_density(
            renderer,
            location_key(file!(), line!(), column!()),
            move || {
                let state = MixedPageState {
                    plain_a: remember(|| mutableStateOf(0u32)).with(|s| *s),
                    plain_b: remember(|| mutableStateOf(0u32)).with(|s| *s),
                    mixed_c: remember(|| mutableStateOf(0u32)).with(|s| *s),
                };
                capture.set(Some(state));
                mixed_damage_page(state, still_image.clone(), mixed_image.clone());
            },
            (buffer_width, buffer_height),
            (WIDTH as f32, HEIGHT as f32),
            scale,
        );
        let state = slot.get().expect("mixed page state initialized");
        Self {
            shell,
            state,
            device,
            queue,
            kept,
            fresh,
            buffer_width,
            whole_pixels: u64::from(buffer_width) * u64::from(buffer_height),
        }
    }

    fn draw_and_compare(&mut self, label: &str, mode: FrameMode) -> RenderStatsSnapshot {
        self.shell.update_after_exact_interval(FRAME);
        let kept = mode == FrameMode::Kept;
        support::draw_settled(self.shell.renderer(), |renderer| {
            renderer.render_swapchain_image_for_tests(&self.kept.0, &self.kept.1, 0, 1, kept)
        })
        .expect("kept frame renders");
        let stats = self
            .shell
            .renderer()
            .last_frame_stats()
            .expect("frame statistics");
        let kept_pixels = support::read_texture(&self.device, &self.queue, &self.kept.0);

        support::render_drawn(self.shell.renderer(), &self.fresh.0, &self.fresh.1)
            .expect("fresh frame renders");
        let fresh_pixels = support::read_texture(&self.device, &self.queue, &self.fresh.0);
        support::assert_same_bytes(label, self.buffer_width, &kept_pixels, &fresh_pixels);
        stats
    }
}

#[test]
fn window_cut_plain_and_mixed_damage_regions_match_fresh_frames() {
    for (scale, buffer_width, buffer_height) in SCALES {
        let Some((_lock, renderer)) = support::headless_renderer_parts_with_display_format(FORMAT)
            .map_err(|err| eprintln!("skipping (headless WGPU init failed): {err}"))
            .ok()
        else {
            return;
        };
        let mut harness = MixedCutHarness::new(renderer, (scale, buffer_width, buffer_height));

        harness.draw_and_compare(&format!("scale {scale} initial"), FrameMode::Fresh);

        // Single plain region changes (one damage rect, non-overlapping composites cleared).
        harness.shell.debug_enter_app_context(|| {
            harness.state.plain_a.set(1);
        });
        let single_plain =
            harness.draw_and_compare(&format!("scale {scale} single plain"), FrameMode::Kept);
        assert!(
            single_plain.repainted_pixels < harness.whole_pixels,
            "scale {scale}: single plain update should repaint partially, got {} / {}",
            single_plain.repainted_pixels,
            harness.whole_pixels
        );

        // Two separated plain regions change (multi-cut, both CutPlain -> plain_ops).
        harness.shell.debug_enter_app_context(|| {
            harness.state.plain_a.set(2);
            harness.state.plain_b.set(1);
        });
        let two_plain =
            harness.draw_and_compare(&format!("scale {scale} two plain cuts"), FrameMode::Kept);
        assert!(
            two_plain.repainted_pixels < harness.whole_pixels,
            "scale {scale}: two plain cuts should repaint partially, got {} / {}",
            two_plain.repainted_pixels,
            harness.whole_pixels
        );

        // Plain cuts + mixed cut containing an image and shadow (CutPlain + CutMixed).
        harness.shell.debug_enter_app_context(|| {
            harness.state.plain_a.set(3);
            harness.state.plain_b.set(2);
            harness.state.mixed_c.set(1);
        });
        let plain_and_mixed = harness.draw_and_compare(
            &format!("scale {scale} plain and mixed cuts"),
            FrameMode::Kept,
        );
        assert!(
            plain_and_mixed.repainted_pixels < harness.whole_pixels,
            "scale {scale}: plain+mixed cuts should repaint partially, got {} / {}",
            plain_and_mixed.repainted_pixels,
            harness.whole_pixels
        );

        // Mixed cut alone (shadow + image + text).
        harness.shell.debug_enter_app_context(|| {
            harness.state.mixed_c.set(2);
        });
        let mixed_only =
            harness.draw_and_compare(&format!("scale {scale} mixed only"), FrameMode::Kept);
        assert!(
            mixed_only.repainted_pixels < harness.whole_pixels,
            "scale {scale}: mixed-only update should repaint partially, got {} / {}",
            mixed_only.repainted_pixels,
            harness.whole_pixels
        );
    }
}
