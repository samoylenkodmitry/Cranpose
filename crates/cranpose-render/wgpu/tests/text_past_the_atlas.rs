//! Text that stays while other text fills the glyph atlas and pushes its
//! masks out of the mask cache.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key};
use cranpose_render_wgpu::{CapturedFrame, RenderStatsSnapshot, WgpuRenderer};
use cranpose_ui::{
    Box, BoxSpec, Color, Modifier, Text, TextStyle, composable,
    text::{SpanStyle, TextUnit},
};

use crate::support::{
    self,
    device::{HeadlessDevice, Pipelines},
};

const FRAME_WIDTH: u32 = 320;
const FRAME_HEIGHT: u32 = 220;
const TITLE_TOP: u32 = 100;
// The pixels of the largest atlas: 4096 a side.
const LARGEST_ATLAS: u64 = 1 << 24;

fn ink(size: f32) -> TextStyle {
    TextStyle::from_span_style(SpanStyle {
        color: Some(Color::WHITE),
        font_size: TextUnit::Sp(size),
        ..Default::default()
    })
}

// A label over `title` in `size`, which starts at `TITLE_TOP` and runs out of
// the page.
#[composable]
fn Page(title: &'static str, size: MutableState<f32>) {
    let size = size.get();
    Box(
        Modifier::empty()
            .size_points(FRAME_WIDTH as f32, FRAME_HEIGHT as f32)
            .background(Color::BLACK)
            .clip_to_bounds(),
        BoxSpec::default(),
        move || {
            Text(
                "A label that stays",
                Modifier::empty().absolute_offset(18.0, 28.0),
                ink(16.0),
            );
            Text(
                title,
                Modifier::empty().absolute_offset(0.0, TITLE_TOP as f32),
                ink(size),
            );
        },
    );
}

struct PageDraws {
    shell: AppShell<WgpuRenderer>,
    size: Rc<Cell<Option<MutableState<f32>>>>,
}

impl PageDraws {
    fn new(renderer: WgpuRenderer, title: &'static str) -> Self {
        let size = Rc::new(Cell::new(None));
        let held = Rc::clone(&size);
        let shell = AppShell::new_with_size_and_density(
            renderer,
            location_key(file!(), line!(), column!()),
            move || {
                let size = cranpose_core::rememberMutableStateOf(|| 20.0_f32);
                held.set(Some(size));
                Page(title, size);
            },
            (FRAME_WIDTH, FRAME_HEIGHT),
            (FRAME_WIDTH as f32, FRAME_HEIGHT as f32),
            1.0,
        );
        Self { shell, size }
    }

    fn draw(&mut self, size: f32) -> (CapturedFrame, RenderStatsSnapshot) {
        self.size.get().expect("a composed page").set(size);
        self.shell.update();
        let renderer = self.shell.renderer();
        let frame = renderer
            .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
            .expect("a frame");
        let stats = renderer.last_frame_stats().expect("the frame's stats");
        (frame, stats)
    }
}

// The rows over the title: the label alone.
fn label(frame: &CapturedFrame) -> &[u8] {
    &frame.pixels[..(FRAME_WIDTH * TITLE_TOP * 4) as usize]
}

fn text_images(stats: &RenderStatsSnapshot) -> u32 {
    stats.text_image_cache_hits + stats.text_image_cache_misses
}

#[test]
fn a_still_label_draws_from_the_atlas_after_a_growing_title_has_filled_it() {
    let (_lock, renderer) = support::headless_renderer_parts().expect("a device");
    let mut page = PageDraws::new(renderer, "MWQ@");
    let (first, _) = page.draw(20.0);
    assert!(label(&first).iter().any(|&byte| byte > 200));

    // The atlas grows until the title fits. It then grows to its largest size
    // and fills, which resets it.
    let mut placed = page.draw(900.0).1.text_glyph_atlas_miss_pixels;
    let mut size = 900.0;
    while placed < LARGEST_ATLAS * 4 / 3 {
        size += 1.0;
        let (frame, stats) = page.draw(size);
        assert!(stats.text_glyph_atlas_miss_pixels > 0, "{size}: {stats:?}");
        assert_eq!(text_images(&stats), 0, "{size}: {stats:?}");
        assert!(label(&frame) == label(&first), "{size}: the label changed");
        placed += stats.text_glyph_atlas_miss_pixels;
    }
}

#[test]
fn a_text_larger_than_the_atlas_leaves_it_to_the_others() {
    let _lock = support::lock_gpu_test();
    let limits = wgpu::Limits {
        max_texture_dimension_2d: 1024,
        ..wgpu::Limits::default()
    };
    let device = HeadlessDevice::request(wgpu::Backends::all(), limits, "Small Atlas Test Device")
        .expect("a device");
    let mut renderer = WgpuRenderer::new(&[support::TEST_FONT]);
    let format = wgpu::TextureFormat::Bgra8UnormSrgb;
    device.attach(&mut renderer, format, Pipelines::Inline);
    let mut page = PageDraws::new(renderer, "ABCDEFGHKLMNOPQRSTUVWXYZ023456789@&%$#");
    let (first, _) = page.draw(20.0);

    // The atlas grows to its largest size, fills and stays.
    let frames: Vec<_> = (0..5).map(|_| page.draw(320.0)).collect();
    assert!(frames[0].1.text_glyph_atlas_miss_pixels > 1024 * 1024 / 2);
    let (last, stats) = frames.last().expect("frames");
    assert_eq!(stats.text_glyph_atlas_misses, 0, "{stats:?}");
    assert_eq!(text_images(stats), 1, "{stats:?}");
    assert!(label(last) == label(&first), "the label changed");
}
