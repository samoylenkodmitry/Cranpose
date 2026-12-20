// The frame a renderer collects to tell whether a surface shows its scene,
// and keeps for the next draw.

use cranpose_render_common::{Renderer, graph::LayerNode};
use cranpose_ui_graphics::{Color, Rect};

use crate::support;

const WIDTH: u32 = 64;
const HEIGHT: u32 = 48;

fn page(color: Color) -> LayerNode {
    support::page_graph(
        WIDTH,
        HEIGHT,
        vec![support::solid_rect(
            Rect {
                x: 0.0,
                y: 0.0,
                width: WIDTH as f32,
                height: HEIGHT as f32,
            },
            color,
        )],
    )
}

// A scene put in place of the one a kept frame was collected from draws
// itself: the kept frame belongs to the scene before, even where both
// scenes are at the same update.
#[test]
fn a_replaced_scene_draws_itself_and_not_the_frame_kept_for_the_one_before() {
    let (_lock, mut renderer) =
        match support::headless_renderer_parts_with_display_format(wgpu::TextureFormat::Rgba8Unorm)
        {
            Ok(parts) => parts,
            Err(error) => {
                eprintln!("skipping kept frame check: {error}");
                return;
            }
        };
    let device = renderer.try_device().expect("device").clone();
    let queue = renderer.try_queue_for_tests().expect("queue").clone();
    let (texture, view) = support::render_target(
        &device,
        WIDTH,
        HEIGHT,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let drawn = |renderer: &mut cranpose_render_wgpu::WgpuRenderer| {
        support::render_drawn(renderer, &texture, &view).expect("the frame renders");
        support::read_texture(&device, &queue, &texture)
    };

    renderer.scene_mut().describe(&page(Color::RED));
    let red = drawn(&mut renderer);
    renderer.scene_mut().describe(&page(Color::BLUE));
    let blue = drawn(&mut renderer);
    assert_ne!(red, blue, "the two pages draw apart");

    renderer.scene_mut().describe(&page(Color::RED));
    assert!(
        !renderer.shows_scene(WIDTH, HEIGHT),
        "the surface shows the blue page"
    );
    renderer.scene_mut().describe(&page(Color::BLUE));
    assert_eq!(
        drawn(&mut renderer),
        blue,
        "the blue page draws itself, not the red frame kept before it"
    );
}

#[test]
fn shows_scene_advances_kept_pixels_and_settles_warmup() {
    use std::fs;

    let _lock = support::gpu_test_lock();
    let files = crate::pipeline_cache_lifecycle::CacheFiles::new();
    let cache = files.select("kept-shows-scene.bin");
    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    let device = renderer.try_device().expect("device").clone();
    let (width, height) = (96, 16);
    let (texture, view) = support::swapchain_target(&device, width, height);
    let page = support::page_graph(
        width,
        height,
        crate::offscreen_shader_layers::distinct_offscreen_shader_cells(1, 16),
    );
    renderer.scene_mut().describe(&page);
    support::draw_settled(&mut renderer, |r| {
        r.render_swapchain_image_for_tests(&texture, &view, 0, 2, false)
    })
    .expect("draw shader page to swapchain");
    let stats = renderer.last_frame_stats().expect("frame stats");
    assert_eq!(
        (stats.placeholder_draws, stats.effect_applies),
        (0, 1),
        "single shader cell fills in Frame 1 with no deferred fill: {stats:?}"
    );
    assert!(
        renderer.needs_frame_warmup(),
        "kept pixels awaits a follow-up frame after drawing fresh shader outputs"
    );

    for _ in 0..16 {
        if !renderer.needs_frame_warmup() {
            break;
        }
        assert!(
            renderer.shows_scene(width, height),
            "unchanged shader scene stays shown while kept-pixel readbacks advance"
        );
        #[expect(
            clippy::disallowed_methods,
            reason = "poll background shader readback persistence in integration test"
        )]
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        !renderer.needs_frame_warmup(),
        "kept-pixel warmup must settle across unchanged shows_scene frames"
    );
    drop(renderer);
    assert!(
        fs::metadata(cache.with_extension("pixels")).is_ok_and(|meta| meta.len() > 0),
        "unchanged shows_scene ticks must persist kept shader outputs to disk"
    );
}

#[test]
fn bounded_multi_surface_kept_pixels_persist_and_reuse_on_relaunch() {
    let _lock = support::gpu_test_lock();
    let files = crate::pipeline_cache_lifecycle::CacheFiles::new();
    let _cache = files.select("kept-multi-surface.bin");
    let (width, height) = (128, 32);
    let cells = crate::offscreen_shader_layers::distinct_offscreen_shader_cells(8, 16);
    let page = support::page_graph(width, height, cells);

    let first_pixels = {
        let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
        let device = renderer.try_device().expect("device").clone();
        let queue = renderer.try_queue_for_tests().expect("queue").clone();
        let (texture, view) = support::swapchain_target(&device, width, height);
        renderer.scene_mut().describe(&page);
        let mut final_drawn = false;
        for _ in 0..64 {
            support::draw_settled(&mut renderer, |r| {
                r.render_swapchain_image_for_tests(&texture, &view, 0, 2, false)
            })
            .expect("draw 8 shader cells to swapchain");
            if renderer
                .last_frame_stats()
                .is_some_and(|s| s.placeholder_draws == 0)
            {
                final_drawn = true;
                break;
            }
            #[expect(
                clippy::disallowed_methods,
                reason = "wait for deferred shader fill pacing between frames"
            )]
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(final_drawn, "all 8 shader cells must finish filling");
        let pixels = support::read_texture(&device, &queue, &texture);
        for _ in 0..64 {
            if !renderer.needs_frame_warmup() {
                break;
            }
            assert!(
                renderer.shows_scene(width, height),
                "unchanged 8-cell shader page stays shown while bounded readbacks advance"
            );
            #[expect(
                clippy::disallowed_methods,
                reason = "poll bounded background readback batches in integration test"
            )]
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let settled = !renderer.needs_frame_warmup();
        drop(renderer);
        assert!(
            settled,
            "bounded multi-surface kept-pixel readbacks must settle"
        );
        pixels
    };

    let (stats, second_pixels) = {
        let mut relaunched = support::LockedRenderer::beside_locked().expect("GPU required");
        let device = relaunched.try_device().expect("device").clone();
        let queue = relaunched.try_queue_for_tests().expect("queue").clone();
        let (texture, view) = support::swapchain_target(&device, width, height);
        relaunched.scene_mut().describe(&page);
        support::draw_settled(&mut relaunched, |r| {
            r.render_swapchain_image_for_tests(&texture, &view, 0, 2, false)
        })
        .expect("relaunch draw from persisted kept pixels");
        let stats = relaunched.last_frame_stats().expect("relaunch frame stats");
        drop(relaunched);
        (stats, support::read_texture(&device, &queue, &texture))
    };
    assert_eq!(
        stats.effect_applies, 0,
        "all 8 persisted shader cells must reuse kept pixels on relaunch: {stats:?}"
    );
    assert_eq!(
        first_pixels, second_pixels,
        "relaunch pixels loaded from kept-pixels cache must match initial render"
    );
}

fn make_swapchain_catchup_scene(width: u32, height: u32) -> LayerNode {
    // Cover the window > 2x so `keeps_copy` routes swapchain catch-up images
    // through the composition target (`Repaint::Nothing`, 1 copy pass).
    let mut children: Vec<_> = (0..130)
        .map(|i| {
            support::solid_rect(
                Rect {
                    x: (i % 16) as f32 * 8.0,
                    y: (i / 16) as f32 * 6.0,
                    width: 6.0,
                    height: 4.0,
                },
                Color(0.1, 0.12, 0.15 + (i % 4) as f32 * 0.05, 1.0),
            )
        })
        .collect();
    children.extend(crate::offscreen_shader_layers::distinct_offscreen_shader_cells(1, 16));
    support::page_graph(width, height, children)
}

fn settle_three_swapchain_images(
    renderer: &mut support::LockedRenderer,
    images: &[(wgpu::Texture, wgpu::TextureView)],
) -> bool {
    let mut saw_copy_frame = false;
    support::settle_swapchain_images(renderer, images, [true; 3], 0, |st| {
        if st.pipelines_settled() && st.layer_cache_hits == 0 && st.layer_cache_misses == 0 {
            saw_copy_frame = true;
        }
    });
    saw_copy_frame
}

#[test]
fn swapchain_catch_up_copy_frames_persist_kept_pixels_to_disk() {
    let _lock = support::gpu_test_lock();
    let files = crate::pipeline_cache_lifecycle::CacheFiles::new();
    let cache = files.select("kept-swapchain-catchup.bin");
    let (width, height) = (160, 64);
    let headless = support::device::HeadlessDevice::request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "kept-swapchain-catchup",
    )
    .expect("GPU required");
    let mut renderer = support::LockedRenderer::on_device_compiling_in_background(&headless);
    let device = renderer.try_device().expect("device").clone();
    let desc = cranpose_render_wgpu::texture_2d_descriptor(
        Some("kept-swapchain-catchup"),
        (width, height),
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let images: Vec<_> = (0..3)
        .map(|_| {
            let tex = device.create_texture(&desc);
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            (tex, view)
        })
        .collect();
    renderer
        .scene_mut()
        .describe(&make_swapchain_catchup_scene(width, height));
    // Hold background compiles through Frame 0..2 so all 3 swapchain images
    // show stand-ins; once compiles land, image 0 catches up via the
    // composition target and images 1..2 copy it via `Repaint::Nothing`.
    let hold = cranpose_render_wgpu::CompileHoldGuard::install();
    for (idx, (tex, view)) in images.iter().enumerate() {
        let idx_u32 = u32::try_from(idx).expect("swapchain index fits in u32");
        support::draw_settled(&mut renderer, |r| {
            r.render_swapchain_image_for_tests(tex, view, idx_u32, 3, false)
        })
        .expect("stand-in swapchain frame");
    }
    drop(hold);
    let saw_copy_frame = settle_three_swapchain_images(&mut renderer, &images);
    assert!(
        saw_copy_frame,
        "swapchain images 1..2 after settling must catch up via Repaint::Nothing copy frames"
    );
    for _ in 0..32 {
        if !renderer.needs_frame_warmup() {
            break;
        }
        assert!(renderer.shows_scene(width, height));
        std::thread::yield_now();
    }
    assert!(!renderer.needs_frame_warmup());
    drop(renderer);
    assert!(
        std::fs::metadata(cache.with_extension("pixels")).is_ok_and(|meta| meta.len() > 0),
        "swapchain catch-up copy frames must persist kept shader outputs to disk"
    );
}
