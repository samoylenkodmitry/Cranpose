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

const ODD_CELL_W: u32 = 19;
const ODD_CELL_H: u32 = 13;
const ODD_CELL_COUNT: u32 = 8;

fn gradient_shader_cell(
    variant: u32,
    size: (u32, u32),
    origin: (f32, f32),
) -> cranpose_render_common::graph::RenderNode {
    use cranpose_ui_graphics::{RUNTIME_SHADER_PRELUDE_WGSL, RuntimeShader};

    let denom = f32::from(u16::try_from(ODD_CELL_COUNT + 2).expect("denom fits u16"));
    let v = variant % 17;
    let shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
         // kept-variant-{variant}\n\
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
             let c = f32({v}u + 1u) / {denom:.1};\n\
             let r = clamp(0.12 + 0.72 * input.uv.x * (0.4 + 0.6 * fract(c)), 0.0, 1.0);\n\
             let g = clamp(0.10 + 0.80 * input.uv.y, 0.0, 1.0);\n\
             let b = clamp(0.92 - 0.55 * fract(c * 1.7) + 0.20 * input.uv.x * input.uv.y, 0.0, 1.0);\n\
             return vec4<f32>(r, g, b, 1.0);\n\
         }}"
    ));
    crate::offscreen_shader_layers::offscreen_shader_cell_node(shader, size, origin)
}

fn odd_width_shader_cell(variant: u32, slot: u32) -> cranpose_render_common::graph::RenderNode {
    gradient_shader_cell(
        variant,
        (ODD_CELL_W, ODD_CELL_H),
        ((slot * ODD_CELL_W) as f32, 0.0),
    )
}

fn odd_width_page(variants: &[u32; ODD_CELL_COUNT as usize]) -> LayerNode {
    let width = ODD_CELL_W * ODD_CELL_COUNT;
    let cells = variants
        .iter()
        .enumerate()
        .map(|(slot, &variant)| {
            odd_width_shader_cell(variant, u32::try_from(slot).expect("slot fits u32"))
        })
        .collect();
    support::page_graph(width, ODD_CELL_H, cells)
}

fn draw_settled_swapchain_page(
    renderer: &mut support::LockedRenderer,
    page: &LayerNode,
    width: u32,
    height: u32,
) -> Vec<u8> {
    let device = renderer.try_device().expect("device").clone();
    let queue = renderer.try_queue_for_tests().expect("queue").clone();
    let (texture, view) = support::swapchain_target(&device, width, height);
    renderer.scene_mut().describe(page);
    for _ in 0..64 {
        support::draw_settled(renderer, |r| {
            r.render_swapchain_image_for_tests(&texture, &view, 0, 2, false)
        })
        .expect("draw odd-width shader page");
        if renderer
            .last_frame_stats()
            .is_some_and(|s| s.placeholder_draws == 0)
        {
            return support::read_texture(&device, &queue, &texture);
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "wait for deferred shader fill pacing between frames"
        )]
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("odd-width shader page never settled");
}

fn draw_first_relaunch_frame(
    renderer: &mut support::LockedRenderer,
    page: &LayerNode,
    width: u32,
    height: u32,
) -> (cranpose_render_wgpu::RenderStatsSnapshot, Vec<u8>) {
    let device = renderer.try_device().expect("device").clone();
    let queue = renderer.try_queue_for_tests().expect("queue").clone();
    let (texture, view) = support::swapchain_target(&device, width, height);
    renderer.scene_mut().describe(page);
    support::draw_settled(renderer, |r| {
        r.render_swapchain_image_for_tests(&texture, &view, 0, 2, false)
    })
    .expect("first relaunch draw");
    let stats = renderer.last_frame_stats().expect("first relaunch stats");
    let pixels = support::read_texture(&device, &queue, &texture);
    (stats, pixels)
}

fn assert_first_and_last_rows_match(label: &str, width: u32, expected: &[u8], actual: &[u8]) {
    let stride = (width as usize) * 4;
    let first_expected = &expected[..stride];
    let first_actual = &actual[..stride];
    let last_offset = ((ODD_CELL_H as usize) - 1) * stride;
    let last_expected = &expected[last_offset..last_offset + stride];
    let last_actual = &actual[last_offset..last_offset + stride];
    assert_ne!(
        first_expected, last_expected,
        "{label}: first and last rows must differ visibly to catch stride bugs"
    );
    assert_eq!(first_actual, first_expected, "{label}: first row mismatch");
    assert_eq!(last_actual, last_expected, "{label}: last row mismatch");
    support::assert_same_bytes(label, width, expected, actual);
}

#[test]
fn relaunch_kept_pixels_pack_odd_width_cells_and_handle_missing_entries() {
    let _lock = support::gpu_test_lock();
    let files = crate::pipeline_cache_lifecycle::CacheFiles::new();
    let width = ODD_CELL_W * ODD_CELL_COUNT;
    let eight_page = odd_width_page(&[0, 1, 2, 3, 4, 5, 6, 7]);
    let two_page = odd_width_page(&[0, 1, 0, 1, 0, 1, 0, 1]);
    let missing_page = odd_width_page(&[0, 1, 2, 3, 4, 5, 6, 99]);

    // Capture fully drawn references under an isolated empty cache.
    let _ref_cache = files.select("kept-odd-width-ref.bin");
    let (expected_eight, expected_two, expected_missing) = {
        let mut reference = support::LockedRenderer::beside_locked().expect("GPU required");
        let eight = draw_settled_swapchain_page(&mut reference, &eight_page, width, ODD_CELL_H);
        let two = draw_settled_swapchain_page(&mut reference, &two_page, width, ODD_CELL_H);
        let missing = draw_settled_swapchain_page(&mut reference, &missing_page, width, ODD_CELL_H);
        drop(reference);
        (eight, two, missing)
    };

    // Persist the 8 distinct odd-width cells into a clean cache file.
    let _cache = files.select("kept-odd-width-packed.bin");
    seed_odd_width_kept_cache(&eight_page, width, &expected_eight);

    let check_relaunch_pair = |label: &str, strict_align: bool| {
        let make_renderer = || {
            if strict_align {
                let headless = support::device::HeadlessDevice::request_without_features(
                    wgpu::Backends::all(),
                    wgpu::Limits::default(),
                    "kept-odd-strict-align",
                    wgpu::Features::UNRESTRICTED_BYTES_PER_ROW,
                )
                .expect("strict headless device");
                support::LockedRenderer::on_device(&headless)
            } else {
                support::LockedRenderer::beside_locked().expect("GPU required")
            }
        };

        let mut relaunch_eight = make_renderer();
        let (stats_eight, pixels_eight) =
            draw_first_relaunch_frame(&mut relaunch_eight, &eight_page, width, ODD_CELL_H);
        drop(relaunch_eight);

        let mut relaunch_two = make_renderer();
        let (stats_two, pixels_two) =
            draw_first_relaunch_frame(&mut relaunch_two, &two_page, width, ODD_CELL_H);
        drop(relaunch_two);

        assert_first_and_last_rows_match(
            &format!("{label} eight-unique"),
            width,
            &expected_eight,
            &pixels_eight,
        );
        assert_first_and_last_rows_match(
            &format!("{label} two-alternating"),
            width,
            &expected_two,
            &pixels_two,
        );
        for (tag, stats) in [
            ("eight-unique", stats_eight),
            ("two-alternating", stats_two),
        ] {
            assert_eq!(stats.effect_applies, 0, "{label} {tag}: {stats:?}");
            assert_eq!(stats.placeholder_draws, 0, "{label} {tag}: {stats:?}");
            assert_eq!(stats.submit_count, 1, "{label} {tag}: {stats:?}");
        }
        assert_eq!(
            stats_eight.pass_count, stats_two.pass_count,
            "{label}: pass counts must match across 8-unique and 2-alternating pages: eight={stats_eight:?}, two={stats_two:?}"
        );
        assert_eq!(
            stats_eight.upload_writes, stats_two.upload_writes,
            "{label}: packed restore must use one staged upload write regardless of distinct card count: eight={stats_eight:?}, two={stats_two:?}"
        );
    };

    check_relaunch_pair("default", false);
    check_relaunch_pair("strict-256", true);

    // A missing entry beside 7 valid hits must reuse the hits and settle identically.
    let mut relaunch_missing = support::LockedRenderer::beside_locked().expect("GPU required");
    let settled_missing =
        draw_settled_swapchain_page(&mut relaunch_missing, &missing_page, width, ODD_CELL_H);
    drop(relaunch_missing);
    assert_first_and_last_rows_match(
        "missing-beside-hits",
        width,
        &expected_missing,
        &settled_missing,
    );
}

fn seed_kept_cache(page: &LayerNode, width: u32, height: u32, expected: &[u8]) {
    let mut seed = support::LockedRenderer::beside_locked().expect("GPU required");
    let seeded = draw_settled_swapchain_page(&mut seed, page, width, height);
    support::assert_same_bytes("kept cache seed", width, expected, &seeded);
    for _ in 0..128 {
        if !seed.needs_frame_warmup() {
            break;
        }
        assert!(
            seed.shows_scene(width, height),
            "unchanged seed page stays shown while readbacks advance"
        );
        #[expect(
            clippy::disallowed_methods,
            reason = "poll bounded background readback batches in integration test"
        )]
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let settled = !seed.needs_frame_warmup();
    drop(seed);
    assert!(settled, "kept cache seed readbacks must settle");
}

fn seed_odd_width_kept_cache(eight_page: &LayerNode, width: u32, expected_eight: &[u8]) {
    seed_kept_cache(eight_page, width, ODD_CELL_H, expected_eight);
}

fn relaunch_with_fill_limit(
    first_page: &LayerNode,
    (width, height): (u32, u32),
    fills: u32,
    span: std::time::Duration,
) -> (support::LockedRenderer, wgpu::Texture, wgpu::TextureView) {
    let mut relaunch = support::LockedRenderer::beside_locked().expect("GPU required");
    drop(draw_first_relaunch_frame(
        &mut relaunch,
        first_page,
        width,
        height,
    ));
    relaunch.set_fresh_fill_limit(Some(cranpose_render_wgpu::FreshFillLimit {
        fills: std::num::NonZeroU32::new(fills).expect("non-zero fills"),
        span,
        idle_bytes: 0,
    }));
    let device = relaunch.try_device().expect("device").clone();
    let (texture, view) = support::swapchain_target(&device, width, height);
    (relaunch, texture, view)
}

fn draw_until_restored_and_idle(
    relaunch: &mut support::LockedRenderer,
    texture: &wgpu::Texture,
    view: &wgpu::TextureView,
    label: &str,
) -> (Vec<u8>, u64) {
    let device = relaunch.try_device().expect("device").clone();
    let queue = relaunch.try_queue_for_tests().expect("queue").clone();
    let mut total_effect_applies = 0u64;
    let mut restored_pixels = None;
    let mut settled_idle = false;
    for _ in 0..64 {
        support::draw_settled(relaunch, |r| {
            r.render_swapchain_image_for_tests(texture, view, 0, 2, false)
        })
        .expect("draw paced restore frame");
        let stats = relaunch.last_frame_stats().expect("stats");
        total_effect_applies += u64::from(stats.effect_applies);
        if stats.placeholder_draws == 0 && restored_pixels.is_none() {
            restored_pixels = Some(support::read_texture(&device, &queue, texture));
        }
        if restored_pixels.is_some() && !relaunch.needs_frame_warmup() {
            settled_idle = true;
            break;
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "poll off-frame restore worker completion in integration test"
        )]
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let pixels = restored_pixels.unwrap_or_else(|| panic!("{label}: cards never settled"));
    assert!(
        settled_idle,
        "{label}: renderer must report !needs_frame_warmup() once settled"
    );
    (pixels, total_effect_applies)
}

fn assert_paced_late_restore(
    two_page: &LayerNode,
    eight_page: &LayerNode,
    width: u32,
    expected_eight: &[u8],
) {
    let (mut relaunch, texture, view) = relaunch_with_fill_limit(
        two_page,
        (width, ODD_CELL_H),
        2,
        std::time::Duration::from_millis(500),
    );
    relaunch.scene_mut().describe(eight_page);
    let (settled_pixels, total_effect_applies) =
        draw_until_restored_and_idle(&mut relaunch, &texture, &view, "paced late restore");
    drop(relaunch);
    assert_eq!(
        total_effect_applies, 2,
        "only the 2 Frame-1 paced fills may run shaders; remaining 6 cards must restore off-frame"
    );
    assert_first_and_last_rows_match(
        "paced late off-frame restore",
        width,
        expected_eight,
        &settled_pixels,
    );
}

#[cfg(feature = "test-support")]
fn assert_worker_spawn_failure_fallback(
    two_page: &LayerNode,
    eight_page: &LayerNode,
    width: u32,
    expected_eight: &[u8],
) {
    let mut relaunch = support::LockedRenderer::beside_locked().expect("GPU required");
    drop(draw_first_relaunch_frame(
        &mut relaunch,
        two_page,
        width,
        ODD_CELL_H,
    ));
    let guard = cranpose_render_wgpu::WorkerSpawnFailureGuard::install();
    relaunch.set_fresh_fill_limit(Some(cranpose_render_wgpu::FreshFillLimit {
        fills: std::num::NonZeroU32::new(2).expect("two fills"),
        span: std::time::Duration::from_millis(15),
        idle_bytes: 0,
    }));
    let settled = draw_settled_swapchain_page(&mut relaunch, eight_page, width, ODD_CELL_H);
    drop(relaunch);
    let rejected = guard.rejected_spawns();
    drop(guard);
    assert!(
        rejected >= 1,
        "restore worker spawn failure must be exercised under WorkerSpawnFailureGuard"
    );
    assert_first_and_last_rows_match(
        "worker spawn failure fallback",
        width,
        expected_eight,
        &settled,
    );
}

#[cfg(feature = "test-support")]
fn assert_aborted_restore_worker_goes_idle(
    two_page: &LayerNode,
    eight_page: &LayerNode,
    width: u32,
    expected_eight: &[u8],
) {
    use std::time::{Duration, Instant};

    let (mut relaunch, texture, view) =
        relaunch_with_fill_limit(two_page, (width, ODD_CELL_H), 2, Duration::from_secs(10));
    let exit_guard = cranpose_render_wgpu::KeptRestoreExitGuard::install();
    relaunch.scene_mut().describe(eight_page);
    support::draw_settled(&mut relaunch, |r| {
        r.render_swapchain_image_for_tests(&texture, &view, 0, 2, false)
    })
    .expect("dispatch paced demand to aborting restore worker");

    let wait_abort = Instant::now();
    while exit_guard.aborted_requests() == 0 {
        assert!(
            wait_abort.elapsed() < Duration::from_secs(2),
            "restore worker never consumed the aborted request"
        );
        #[expect(
            clippy::disallowed_methods,
            reason = "wait for background restore worker to exit unanswered"
        )]
        std::thread::sleep(Duration::from_millis(5));
    }

    // Switch back to the already-cached two-cell page: once the worker thread
    // exits unanswered, `in_flight_keys` must clear and the renderer must go idle.
    relaunch.scene_mut().describe(two_page);
    drop(draw_until_restored_and_idle(
        &mut relaunch,
        &texture,
        &view,
        "aborted worker idle",
    ));
    drop(exit_guard);

    // Keys released after the worker exit must remain re-demandable and restore cleanly.
    relaunch.scene_mut().describe(eight_page);
    let (pixels, recovery_applies) =
        draw_until_restored_and_idle(&mut relaunch, &texture, &view, "aborted worker recovery");
    drop(relaunch);
    assert_eq!(
        recovery_applies, 0,
        "released keys must restore from the fresh worker without running shaders"
    );
    assert_first_and_last_rows_match("aborted worker recovery", width, expected_eight, &pixels);
}

#[test]
fn late_kept_pixel_hits_follow_miss_path_and_recover_from_worker_spawn_failure() {
    let _lock = support::gpu_test_lock();
    let files = crate::pipeline_cache_lifecycle::CacheFiles::new();
    let width = ODD_CELL_W * ODD_CELL_COUNT;
    let eight_page = odd_width_page(&[0, 1, 2, 3, 4, 5, 6, 7]);
    let two_page = odd_width_page(&[0, 1, 0, 1, 0, 1, 0, 1]);

    let _ref_cache = files.select("kept-late-ref.bin");
    let expected_eight = {
        let mut reference = support::LockedRenderer::beside_locked().expect("GPU required");
        let pixels = draw_settled_swapchain_page(&mut reference, &eight_page, width, ODD_CELL_H);
        drop(reference);
        pixels
    };

    let _cache = files.select("kept-late-hits.bin");
    seed_odd_width_kept_cache(&eight_page, width, &expected_eight);

    // Unpaced late disk hit: Frame 0 uses [0, 1] and drops the launch batch at
    // end_frame; Frame 1 switches to [0..8] so [2..8] are late disk hits and
    // must draw exact reference pixels with 0 placeholder_draws.
    {
        let mut relaunch = support::LockedRenderer::beside_locked().expect("GPU required");
        let (f0_stats, _) = draw_first_relaunch_frame(&mut relaunch, &two_page, width, ODD_CELL_H);
        assert_eq!(
            f0_stats.effect_applies, 0,
            "Frame 0 restores from launch batch"
        );
        let (f1_stats, f1_pixels) =
            draw_first_relaunch_frame(&mut relaunch, &eight_page, width, ODD_CELL_H);
        drop(relaunch);
        assert_eq!(
            f1_stats.placeholder_draws, 0,
            "unpaced late disk hit must draw without placeholders: {f1_stats:?}"
        );
        assert_first_and_last_rows_match(
            "late disk hit pending frame",
            width,
            &expected_eight,
            &f1_pixels,
        );
    }

    assert_paced_late_restore(&two_page, &eight_page, width, &expected_eight);
    #[cfg(feature = "test-support")]
    assert_worker_spawn_failure_fallback(&two_page, &eight_page, width, &expected_eight);
    #[cfg(feature = "test-support")]
    assert_aborted_restore_worker_goes_idle(&two_page, &eight_page, width, &expected_eight);
}

#[test]
fn over_budget_late_kept_pixel_demand_settles_idle_and_restores_all_cards() {
    const CELL_W: u32 = 1024;
    const CELL_H: u32 = 512;
    const COLS: u32 = 2;
    const ROWS: u32 = 3;
    const PAGE_W: u32 = CELL_W * COLS;
    const PAGE_H: u32 = CELL_H * ROWS;

    let _lock = support::gpu_test_lock();
    let files = crate::pipeline_cache_lifecycle::CacheFiles::new();
    let cells: Vec<_> = (0..(COLS * ROWS))
        .map(|slot| {
            let col = slot % COLS;
            let row = slot / COLS;
            gradient_shader_cell(
                40 + slot,
                (CELL_W, CELL_H),
                ((col * CELL_W) as f32, (row * CELL_H) as f32),
            )
        })
        .collect();
    let large_page = support::page_graph(PAGE_W, PAGE_H, cells);
    let empty_page = support::page_graph(PAGE_W, PAGE_H, Vec::new());

    let _ref_cache = files.select("kept-over-budget-ref.bin");
    let expected_large = {
        let mut reference = support::LockedRenderer::beside_locked().expect("GPU required");
        let pixels = draw_settled_swapchain_page(&mut reference, &large_page, PAGE_W, PAGE_H);
        drop(reference);
        pixels
    };

    let _cache = files.select("kept-over-budget.bin");
    seed_kept_cache(&large_page, PAGE_W, PAGE_H, &expected_large);

    // Relaunch: Frame 0 draws an empty page so the 4 MiB launch preload batch
    // is dropped. Frame 1 then demands 5 late 2 MiB cards (10 MiB > 8 MiB
    // DEMAND_BATCH_BUDGET) in a single frame under a 10 s fill limit.
    let (mut relaunch, texture, view) = relaunch_with_fill_limit(
        &empty_page,
        (PAGE_W, PAGE_H),
        1,
        std::time::Duration::from_secs(10),
    );
    relaunch.scene_mut().describe(&large_page);
    let (pixels, total_effect_applies) =
        draw_until_restored_and_idle(&mut relaunch, &texture, &view, "over-budget late restore");
    drop(relaunch);

    assert_eq!(
        total_effect_applies, 1,
        "only the 1 synchronous Frame-1 fill may run shaders; the other 5 cards (10 MiB) must restore off-frame across batches"
    );
    support::assert_same_bytes("over-budget late restore", PAGE_W, &expected_large, &pixels);
}
