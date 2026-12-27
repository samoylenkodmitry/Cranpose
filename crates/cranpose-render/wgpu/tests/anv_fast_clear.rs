use cranpose_render_common::{Renderer, graph::LayerNode};
use cranpose_render_wgpu::{PresentOutcome, WgpuRenderer};
use cranpose_ui_graphics::{Color, Rect};

use crate::support;

const WIDTH: u32 = 1081;
const HEIGHT: u32 = 2244;
const ROUNDS: usize = 32;
const GRID_COLS: u32 = 120;
const GRID_ROWS: u32 = 8;

const TRANSLUCENT_WHITE: Color = Color::rgba(1.0, 1.0, 1.0, 108.0 / 255.0);
const LIGHT_SURFACE: Color = Color::rgba(242.0 / 255.0, 242.0 / 255.0, 247.0 / 255.0, 1.0);
// 108/255 white over #121218 clear colour: R=G=118, B=122, A=255.
const EXPECTED_OVER_CLEAR: [u8; 4] = [118, 118, 122, 255];
// 108/255 white over #F2F2F7 opaque cover: R=G=247, B=250, A=255.
const EXPECTED_OVER_COVER: [u8; 4] = [247, 247, 250, 255];

fn build_prime_scene() -> LayerNode {
    // Inset by 1 px so the prime pass rasterizes `#007AFF` into backing memory
    // rather than collapsing to a whole-page `LoadOp::Clear`.
    let prime_rect = Rect {
        x: 1.0,
        y: 1.0,
        width: (WIDTH - 2) as f32,
        height: (HEIGHT - 2) as f32,
    };
    support::layer_node(
        None,
        WIDTH as f32,
        HEIGHT as f32,
        vec![support::solid_rect(
            prime_rect,
            Color::rgba(0.0, 122.0 / 255.0, 1.0, 1.0),
        )],
    )
}

fn build_blend_scene() -> LayerNode {
    let mut children = Vec::with_capacity((GRID_COLS * GRID_ROWS) as usize + 2);
    for row in 0..GRID_ROWS {
        for col in 0..GRID_COLS {
            children.push(support::solid_rect(
                Rect {
                    x: (col * 8 + 40) as f32,
                    y: (row * 20 + 160) as f32,
                    width: 7.0,
                    height: 16.0,
                },
                TRANSLUCENT_WHITE,
            ));
        }
    }
    children.push(support::solid_rect(
        Rect {
            x: 0.0,
            y: 360.0,
            width: WIDTH as f32,
            height: 200.0,
        },
        LIGHT_SURFACE,
    ));
    children.push(support::solid_rect(
        Rect {
            x: 40.0,
            y: 380.0,
            width: (WIDTH - 80) as f32,
            height: 120.0,
        },
        TRANSLUCENT_WHITE,
    ));
    support::layer_node(None, WIDTH as f32, HEIGHT as f32, children)
}

fn build_depth_scene() -> LayerNode {
    let card_color = Color::rgba(36.0 / 255.0, 96.0 / 255.0, 180.0 / 255.0, 1.0);
    let mut children = Vec::new();
    for i in 0..64u32 {
        let y = 600.0 + (i % 16) as f32 * 80.0;
        let x = 20.0 + (i / 16) as f32 * 260.0;
        children.push(support::solid_rect(
            Rect {
                x,
                y,
                width: 240.0,
                height: 70.0,
            },
            card_color,
        ));
        children.push(support::solid_rect(
            Rect {
                x: x + 16.0,
                y: y + 12.0,
                width: 208.0,
                height: 46.0,
            },
            LIGHT_SURFACE,
        ));
    }
    children.push(support::solid_rect(
        Rect {
            x: 40.0,
            y: 160.0,
            width: 120.0,
            height: 40.0,
        },
        TRANSLUCENT_WHITE,
    ));
    support::layer_node(None, WIDTH as f32, HEIGHT as f32, children)
}

// Repeats the back-to-back prime-then-clear-and-blend sequence that triggers
// Intel Mesa ANV Gen12 `FCV_CCS_E` fast-clear pixel leaks: frame 2k renders
// `#007AFF` into the `Bgra8Unorm` composition target without a readback drain,
// and frame 2k+1 lets the `#121218` clear stand beneath partial-tile
// translucent quads (`7x16` spaced by 8 px), plus a lower band covered by an
// opaque `#F2F2F7` rect.
#[test]
fn blended_draws_over_cleared_target_do_not_bleed_prior_frame_pixels() {
    let _lock = support::gpu_test_lock();
    let Ok(device) = support::device::HeadlessDevice::request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "anv-fast-clear-test",
    ) else {
        return;
    };
    let mut renderer = WgpuRenderer::new(&[support::TEST_FONT]);
    device.attach(
        &mut renderer,
        wgpu::TextureFormat::Bgra8Unorm,
        support::device::Pipelines::Inline,
    );
    let (sink_texture, sink_view) = support::render_target(
        device.device(),
        WIDTH,
        HEIGHT,
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let prime_scene = build_prime_scene();
    let blend_scene = build_blend_scene();

    for round in 0..ROUNDS {
        renderer.scene_mut().describe(&prime_scene);
        assert_eq!(
            renderer
                .render(&sink_texture, &sink_view, WIDTH, HEIGHT)
                .expect("prime render succeeds"),
            PresentOutcome::Presented,
            "round {round}: prime render must present"
        );

        renderer.scene_mut().describe(&blend_scene);
        let frame = renderer
            .capture_frame(WIDTH, HEIGHT)
            .expect("blended capture succeeds");
        let stats = renderer.last_frame_stats().expect("blended frame stats");
        assert_eq!(
            stats.composite_passes, 0,
            "round {round}: ANV pre-clear must not increment composite_passes: {stats:?}"
        );
        verify_blend_frame(&frame.pixels, round);
    }

    verify_depth_on_scene(&mut renderer, &sink_texture, &sink_view, &prime_scene);
    verify_partial_cover_subtraction(&mut renderer, &sink_texture, &sink_view, &prime_scene);
    verify_large_blended_over_clear(&mut renderer, &sink_texture, &sink_view, &prime_scene);
    verify_many_ops_after_cover(&mut renderer, &sink_texture, &sink_view, &prime_scene);
}

fn verify_blend_frame(pixels: &[u8], round: usize) {
    for row in 0..GRID_ROWS {
        let y0 = row * 20 + 161;
        let y1 = row * 20 + 175;
        for col in 0..GRID_COLS {
            let x0 = col * 8 + 41;
            let x1 = col * 8 + 46;
            check_region(
                pixels,
                (x0, y0, x1, y1),
                EXPECTED_OVER_CLEAR,
                round,
                "un-occluded blended over clear",
            );
        }
    }
    check_region(
        pixels,
        (44, 384, WIDTH - 44, 496),
        EXPECTED_OVER_COVER,
        round,
        "blended over opaque cover",
    );
}

fn verify_depth_on_scene(
    renderer: &mut WgpuRenderer,
    sink_texture: &wgpu::Texture,
    sink_view: &wgpu::TextureView,
    prime_scene: &LayerNode,
) {
    let depth_scene = build_depth_scene();
    renderer.scene_mut().describe(prime_scene);
    assert_eq!(
        renderer
            .render(sink_texture, sink_view, WIDTH, HEIGHT)
            .expect("depth prime render succeeds"),
        PresentOutcome::Presented,
        "depth prime render must present"
    );
    renderer.scene_mut().describe(&depth_scene);
    let depth_frame = renderer
        .capture_frame(WIDTH, HEIGHT)
        .expect("depth capture succeeds");
    check_region(
        &depth_frame.pixels,
        (44, 164, 156, 196),
        EXPECTED_OVER_CLEAR,
        ROUNDS,
        "depth-on blended over clear",
    );
    check_region(
        &depth_frame.pixels,
        (44, 620, 236, 650),
        [242, 242, 247, 255],
        ROUNDS,
        "depth-on opaque card interior",
    );
}

fn build_partial_cover_scene() -> LayerNode {
    // 12 disjoint opaque covers far below plus 4 opaque islands inside a large
    // blended band: forces `record_blended` to skip disjoint covers, subtract
    // multiple overlapping islands into pieces, and bail on a fully covered rect.
    let mut children = Vec::with_capacity(18);
    for i in 0..12u32 {
        children.push(support::solid_rect(
            Rect {
                x: 40.0 + (i % 4) as f32 * 200.0,
                y: 800.0 + (i / 4) as f32 * 100.0,
                width: 120.0,
                height: 60.0,
            },
            LIGHT_SURFACE,
        ));
    }
    for (ix, iy) in [
        (100.0f32, 180.0f32),
        (220.0, 180.0),
        (100.0, 250.0),
        (220.0, 250.0),
    ] {
        children.push(support::solid_rect(
            Rect {
                x: ix,
                y: iy,
                width: 60.0,
                height: 40.0,
            },
            LIGHT_SURFACE,
        ));
    }
    children.push(support::solid_rect(
        Rect {
            x: 40.0,
            y: 160.0,
            width: 300.0,
            height: 160.0,
        },
        TRANSLUCENT_WHITE,
    ));
    // Fully covered by the first disjoint cover at (40..160, 800..860).
    children.push(support::solid_rect(
        Rect {
            x: 56.0,
            y: 816.0,
            width: 80.0,
            height: 28.0,
        },
        TRANSLUCENT_WHITE,
    ));
    support::layer_node(None, WIDTH as f32, HEIGHT as f32, children)
}

fn verify_partial_cover_subtraction(
    renderer: &mut WgpuRenderer,
    sink_texture: &wgpu::Texture,
    sink_view: &wgpu::TextureView,
    prime_scene: &LayerNode,
) {
    let scene = build_partial_cover_scene();

    for round in 0..8 {
        renderer.scene_mut().describe(prime_scene);
        assert_eq!(
            renderer
                .render(sink_texture, sink_view, WIDTH, HEIGHT)
                .expect("partial-cover prime render succeeds"),
            PresentOutcome::Presented,
            "partial-cover round {round}: prime render must present"
        );
        renderer.scene_mut().describe(&scene);
        let frame = renderer
            .capture_frame(WIDTH, HEIGHT)
            .expect("partial-cover capture succeeds");
        let stats = renderer.last_frame_stats().expect("partial-cover stats");
        assert_eq!(
            stats.composite_passes, 0,
            "partial-cover round {round}: ANV pre-clear must not increment composite_passes: {stats:?}"
        );
        // Un-occluded blended margins and central gap between the 4 islands.
        check_region(
            &frame.pixels,
            (48, 168, 92, 312),
            EXPECTED_OVER_CLEAR,
            round,
            "partial-cover left clear strip",
        );
        check_region(
            &frame.pixels,
            (168, 168, 212, 312),
            EXPECTED_OVER_CLEAR,
            round,
            "partial-cover middle clear gap",
        );
        check_region(
            &frame.pixels,
            (288, 168, 332, 312),
            EXPECTED_OVER_CLEAR,
            round,
            "partial-cover right clear strip",
        );
        check_region(
            &frame.pixels,
            (108, 188, 152, 212),
            EXPECTED_OVER_COVER,
            round,
            "partial-cover opaque island",
        );
        check_region(
            &frame.pixels,
            (64, 822, 128, 838),
            EXPECTED_OVER_COVER,
            round,
            "fully covered blended rect",
        );
    }
}

fn verify_large_blended_over_clear(
    renderer: &mut WgpuRenderer,
    sink_texture: &wgpu::Texture,
    sink_view: &wgpu::TextureView,
    prime_scene: &LayerNode,
) {
    let large_blended = support::layer_node(
        None,
        WIDTH as f32,
        HEIGHT as f32,
        vec![support::solid_rect(
            Rect {
                x: 40.0,
                y: 40.0,
                width: (WIDTH - 80) as f32,
                height: (HEIGHT - 80) as f32,
            },
            TRANSLUCENT_WHITE,
        )],
    );

    for round in 0..4 {
        renderer.scene_mut().describe(prime_scene);
        assert_eq!(
            renderer
                .render(sink_texture, sink_view, WIDTH, HEIGHT)
                .expect("large-blended prime render succeeds"),
            PresentOutcome::Presented,
            "large-blended round {round}: prime render must present"
        );
        renderer.scene_mut().describe(&large_blended);
        let frame = renderer
            .capture_frame(WIDTH, HEIGHT)
            .expect("large-blended capture succeeds");
        assert_eq!(
            renderer.last_frame_stats().expect("stats").composite_passes,
            0,
            "large-blended round {round}: ANV pre-clear must not increment composite_passes"
        );
        check_region(
            &frame.pixels,
            (48, 48, 120, 120),
            EXPECTED_OVER_CLEAR,
            round,
            "large blended top-left",
        );
        check_region(
            &frame.pixels,
            (WIDTH - 120, HEIGHT - 120, WIDTH - 48, HEIGHT - 48),
            EXPECTED_OVER_CLEAR,
            round,
            "large blended bottom-right",
        );
    }
}

fn verify_many_ops_after_cover(
    renderer: &mut WgpuRenderer,
    sink_texture: &wgpu::Texture,
    sink_view: &wgpu::TextureView,
    prime_scene: &LayerNode,
) {
    let mut after_cover = Vec::with_capacity(602);
    after_cover.push(support::solid_rect(
        Rect {
            x: 0.0,
            y: 360.0,
            width: WIDTH as f32,
            height: 200.0,
        },
        LIGHT_SURFACE,
    ));
    for idx in 0..600u32 {
        let col = idx % 120;
        let row = idx / 120;
        after_cover.push(support::solid_rect(
            Rect {
                x: (col * 8 + 40) as f32,
                y: (row * 20 + 160) as f32,
                width: 7.0,
                height: 16.0,
            },
            TRANSLUCENT_WHITE,
        ));
    }
    after_cover.push(support::solid_rect(
        Rect {
            x: 40.0,
            y: 380.0,
            width: (WIDTH - 80) as f32,
            height: 120.0,
        },
        TRANSLUCENT_WHITE,
    ));
    let many_after_cover = support::layer_node(None, WIDTH as f32, HEIGHT as f32, after_cover);

    for round in 0..4 {
        renderer.scene_mut().describe(prime_scene);
        assert_eq!(
            renderer
                .render(sink_texture, sink_view, WIDTH, HEIGHT)
                .expect("many-ops prime render succeeds"),
            PresentOutcome::Presented,
            "many-ops round {round}: prime render must present"
        );
        renderer.scene_mut().describe(&many_after_cover);
        let frame = renderer
            .capture_frame(WIDTH, HEIGHT)
            .expect("many-ops capture succeeds");
        assert_eq!(
            renderer.last_frame_stats().expect("stats").composite_passes,
            0,
            "many-ops round {round}: ANV pre-clear must not increment composite_passes"
        );
        check_region(
            &frame.pixels,
            (41, 161, 46, 175),
            EXPECTED_OVER_CLEAR,
            round,
            "many-ops first rect over clear",
        );
        check_region(
            &frame.pixels,
            (41 + 119 * 8, 161 + 4 * 20, 46 + 119 * 8, 175 + 4 * 20),
            EXPECTED_OVER_CLEAR,
            round,
            "many-ops 600th rect over clear",
        );
        check_region(
            &frame.pixels,
            (44, 384, WIDTH - 44, 496),
            EXPECTED_OVER_COVER,
            round,
            "many-ops blended over opaque cover",
        );
    }
}

fn check_region(
    pixels: &[u8],
    (x0, y0, x1, y1): (u32, u32, u32, u32),
    expected: [u8; 4],
    round: usize,
    label: &str,
) {
    for y in y0..y1 {
        let row = (y * WIDTH * 4) as usize;
        for x in x0..x1 {
            let off = row + (x * 4) as usize;
            let px = &pixels[off..off + 4];
            for ch in 0..4 {
                assert!(
                    px[ch].abs_diff(expected[ch]) <= 2,
                    "round {round} {label} at ({x}, {y}) channel {ch}: got {px:?}, expected {expected:?}"
                );
            }
        }
    }
}
