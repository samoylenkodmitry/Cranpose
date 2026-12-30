use bytemuck::Zeroable;
use cranpose_core::{NodeId, collections::bounded_lru::BoundedLruCache};
use cranpose_render_common::{
    glyph_mask::{GlyphMaskKey, GlyphRaster},
    text_fonts::{TextFonts, default_typeface},
    text_mask_gamma::TextLuminance,
};
use cranpose_text::GlyphId;
use cranpose_ui::text::{SharedTextStyle, TextLayoutOptions, TextStyle};
use cranpose_ui_graphics::{Color, ImageSampling, Point};

use super::*;
#[path = "paragraph_glyph_cache_tests.rs"]
mod paragraph_glyph_cache_tests;
use crate::{
    draw_pass::{PassSegment, PassTarget, SegmentLayout},
    frame_graph::WgpuFrameGraphExecutor,
    geometry::SegmentTransform,
    offscreen::COMPOSITION_BYTES_PER_PIXEL,
    render::{
        glyph_atlas::GlyphAtlasEntry,
        glyph_instance::{AtlasTexels, GlyphColor},
        glyph_table::GlyphStyleKey,
        text_glyph_cache::TextGlyphRunCacheKey,
        text_resources::TextResources,
    },
    scene::DrawnText,
    scenes::{SceneBank, SceneView, test_layers::WrittenLayer},
};

fn test_renderer() -> (std::sync::MutexGuard<'static, ()>, GpuRenderer) {
    let (lock, device, queue) = crate::frame_graph::upload_test_device();
    let backend = device.adapter_info().backend;
    let device = Arc::new(device);
    let device_errors = DeviceErrorSentry::watching(&device, None);
    let mut renderer = GpuRenderer::new(crate::gpu_target::GpuRendererInit {
        target: crate::GpuTarget {
            device,
            queue: Arc::new(queue),
            surface_format: wgpu::TextureFormat::Rgba8Unorm,
            adapter_backend: backend,
            adapter_downlevel: wgpu::DownlevelFlags::empty(),
        },
        atlas_viewport: crate::gpu_target::AtlasViewportConfig::default(),
        font_hinting: cranpose_text::FontHinting::None,
        renderer_epoch: 0,
        pipeline_compilation: crate::PipelineCompilation::Inline,
        #[cfg(not(target_arch = "wasm32"))]
        startup_workers: crate::gpu_target::StartupWorkers::StartNow,
        device_errors,
        #[cfg(not(target_arch = "wasm32"))]
        shared_images: None,
    });
    renderer.text.glyph_atlas.prepare();
    (lock, renderer)
}

// Two by two texels that the filled square of 40 pixels per em covers when
// it is the first glyph in the atlas.
const WHITE: GlyphAtlasEntry = GlyphAtlasEntry {
    x: 12,
    y: 12,
    width: 2,
    height: 2,
};

// A white 2×2 glyph at `x` of an atlas of `side` texels a side.
fn quad_at(x: f32, side: u32) -> GlyphInstance {
    GlyphInstance {
        place: [x, 0.0],
        texels: AtlasTexels::of_atlas(side).moved(WHITE.x, WHITE.y),
        size: [WHITE.width, WHITE.height],
        color: GlyphColor::of(Color::WHITE),
    }
}

// Keeps `quad` on the GPU as the retained run `key`.
fn retain_quad(
    renderer: &mut GpuRenderer,
    key: TextGlyphRunCacheKey,
    quad: GlyphInstance,
) -> Option<Rc<CachedGpuTextGlyphRun>> {
    let staged = renderer.text.glyph_run_arena.staged();
    let start = staged.len();
    staged.push(quad);
    renderer.text.retain_staged(key, start, &renderer.device)
}

// Queues the retained run `key` of one white glyph, drawn at `x` with the
// atlas the renderer holds now.
fn queue_glyph(renderer: &mut GpuRenderer, key: u64, x: f32, commands: &mut Vec<GlyphDrawCmd>) {
    let key = TextGlyphRunCacheKey(key);
    let quad = quad_at(0.0, renderer.text.glyph_atlas.size());
    let run = renderer
        .text
        .retained_text_glyph_run(key)
        .or_else(|| retain_quad(renderer, key, quad))
        .expect("a buffer holds one quad");
    let viewport = ViewportUniformParams {
        width: 8,
        height: 8,
        offset: [0.0; 2],
        ..viewport(SegmentTransform::Identity)
    };
    let raster = Rect {
        x,
        y: 0.0,
        width: 8.0,
        height: 8.0,
    };
    let instances = run.span.instances();
    commands.push(GlyphDrawCmd::retained(
        (
            run,
            instances,
            TextResources::retained_glyph_viewport(viewport, raster),
            GlyphQuads::Aligned,
        ),
        (0, 0, 8, 8),
        renderer
            .text
            .glyph_atlas
            .bind_group(SegmentTransform::Identity),
    ));
}

fn draw_queued(renderer: &mut GpuRenderer, commands: &mut [GlyphDrawCmd]) -> wgpu::Texture {
    for command in commands.iter_mut() {
        command.place(None, &mut renderer.viewport_uniforms, &renderer.pipelines);
    }
    let commands = &*commands;
    let (device, queue) = (Arc::clone(&renderer.device), Arc::clone(&renderer.queue));
    let target = crate::offscreen::create_2d_texture(
        &renderer.device,
        renderer.pipelines.composition_format,
        8,
        8,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        Some("Queued glyph test"),
    );
    let view = target.create_view(&Default::default());
    let mut executor = WgpuFrameGraphExecutor::new();
    let execution = executor.execute_single_recorded_pass(&device, &queue, None, |recorder| {
        renderer.stage_frame_uploads(recorder);
        recorder.record_pass();
        let mut pass = recorder.begin_color_pass(
            "Queued glyph test",
            &view,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
        renderer.draw_glyph_cmds(
            &mut TrackedPass::new(&mut pass, (8, 8), crate::AtlasViewportBounds::FixedLimit),
            (SharedGlyphs::Own(None), SharedGlyphs::Own(None)),
            0,
            commands,
            None,
            PassFrame {
                size: (8, 8),
                depth: PassDepth::Off,
            },
        )
    });
    let execution = execution.expect("draw queued glyphs");
    assert_eq!(
        execution.stats.refused_writes, 0,
        "each quad reaches its mapped memory"
    );
    target
}

// Puts a filled square into the empty atlas, over the texels of `WHITE`.
fn whiten_atlas(renderer: &mut GpuRenderer) {
    placed_square(renderer, 40.0).expect("the glyph fits");
    renderer
        .text
        .glyph_atlas
        .flush_uploads(&renderer.queue, &mut renderer.frame_stats);
}

/// Asserts the glyph rows of `target` are white in the columns `is_white`
/// accepts and clear elsewhere.
fn assert_white_columns(
    renderer: &GpuRenderer,
    target: &wgpu::Texture,
    is_white: impl Fn(usize) -> bool,
    message: &str,
) {
    let pixels = crate::frame_graph::read_test_texture(&renderer.device, &renderer.queue, target);
    assert_eq!(renderer.device_error_count(), 0);
    let white: &[u8] = &[255; 4];
    for y in 0..2 {
        for x in 0..8 {
            let offset = (y * 8 + x) * white.len();
            let pixel = &pixels[offset..offset + white.len()];
            if is_white(x) {
                assert_eq!(pixel, white, "{message}");
            } else {
                assert!(pixel.iter().all(|byte| *byte == 0), "{message}");
            }
        }
    }
}

#[test]
fn queued_glyph_draw_keeps_its_atlas_after_growth() {
    let (_lock, mut renderer) = test_renderer();
    let size = renderer.text.glyph_atlas.size();
    whiten_atlas(&mut renderer);
    let mut commands = Vec::new();
    queue_glyph(&mut renderer, 1, 0.0, &mut commands);
    renderer.text.glyph_atlas.reset(
        &renderer.device,
        &renderer.pipelines.image_bind_group_layout,
        GlyphSamplers {
            nearest: &renderer.pipelines.image_nearest_sampler,
            linear: &renderer.pipelines.image_linear_sampler,
        },
    );
    assert_eq!(renderer.text.glyph_atlas.size(), size * 2);
    queue_glyph(&mut renderer, 2, 4.0, &mut commands);
    let target = draw_queued(&mut renderer, &mut commands);
    assert_white_columns(
        &renderer,
        &target,
        |x| x < 2,
        "the queued glyph keeps its original atlas; new draws use the new one",
    );
}

#[test]
fn queued_glyph_draw_keeps_its_quads_after_cache_eviction() {
    let (_lock, mut renderer) = test_renderer();
    whiten_atlas(&mut renderer);
    renderer.text.glyph_gpu_run_cache = BoundedLruCache::with_capacity_at_least_one(1);
    let mut commands = Vec::new();
    queue_glyph(&mut renderer, 1, 0.0, &mut commands);
    let moved = quad_at(4.0, renderer.text.glyph_atlas.size());
    let kept = retain_quad(&mut renderer, TextGlyphRunCacheKey(2), moved);
    assert!(kept.is_some());
    assert!(
        renderer
            .text
            .glyph_gpu_run_cache
            .peek(&TextGlyphRunCacheKey(1))
            .is_none()
    );
    let target = draw_queued(&mut renderer, &mut commands);
    assert_white_columns(
        &renderer,
        &target,
        |x| x < 2,
        "the evicted run's quads stay its own for the frame",
    );
}

#[test]
fn retained_glyph_runs_draw_together_and_again_on_later_frames() {
    let (_lock, mut renderer) = test_renderer();
    whiten_atlas(&mut renderer);
    let mut commands = Vec::new();
    queue_glyph(&mut renderer, 1, 0.0, &mut commands);
    queue_glyph(&mut renderer, 2, 4.0, &mut commands);
    let target = draw_queued(&mut renderer, &mut commands);
    assert_white_columns(
        &renderer,
        &target,
        |x| x < 2 || (4..6).contains(&x),
        "both runs",
    );
    renderer.text.glyph_run_arena.begin_frame();
    let mut second = Vec::new();
    queue_glyph(&mut renderer, 2, 4.0, &mut second);
    let target = draw_queued(&mut renderer, &mut second);
    assert_white_columns(
        &renderer,
        &target,
        |x| (4..6).contains(&x),
        "a cached run draws again",
    );
}

fn quarter_turn() -> SegmentTransform {
    SegmentTransform::affine([0.0, -1.0, 1.0, 0.0], [100.0, 0.0]).expect("a turn is invertible")
}

fn viewport(transform: SegmentTransform) -> ViewportUniformParams {
    ViewportUniformParams {
        width: 100,
        height: 50,
        offset: [10.0, 20.0],
        transform,
        origin: [0.0; 2],
        depth_base: 0.0,
        viewport: None,
    }
}

#[test]
fn the_viewport_uniform_lays_out_as_the_shaders_declare_it() {
    assert_eq!(std::mem::offset_of!(Uniforms, transform), 16);
    assert_eq!(std::mem::offset_of!(Uniforms, inverse), 48);
    assert_eq!(std::mem::offset_of!(Uniforms, origin), 64);
    assert_eq!(std::mem::offset_of!(Uniforms, placement), 80);
    let identity = Uniforms::of(
        viewport(SegmentTransform::Identity),
        PlacementData::zeroed(),
        RunTier::Arena,
    );
    assert_eq!(identity.transform, [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(identity.translation, [0.0, 0.0]);
    let turned = Uniforms::of(
        viewport(quarter_turn()),
        PlacementData::zeroed(),
        RunTier::Arena,
    );
    assert_eq!(turned.transform, [0.0, -1.0, 1.0, 0.0]);
    assert_eq!(turned.translation, [100.0, 0.0]);
    assert_eq!(turned.inverse, [0.0, 1.0, -1.0, 0.0]);
}

#[test]
fn a_turned_viewport_shows_and_scissors_the_bounds_its_turn_maps() {
    let identity = viewport(SegmentTransform::Identity);
    assert_eq!(
        identity.scene_rect(2.0),
        Rect {
            x: 5.0,
            y: 10.0,
            width: 50.0,
            height: 25.0
        }
    );
    let turned = viewport(quarter_turn());
    assert_eq!(
        turned.scene_rect(2.0),
        Rect {
            x: 10.0,
            y: -5.0,
            width: 25.0,
            height: 50.0
        }
    );
    let drawn = Rect {
        x: 5.0,
        y: 10.0,
        width: 10.0,
        height: 5.0,
    };
    assert_eq!(
        scissor_rect_for_rect(drawn, 2.0, identity),
        Some((0, 0, 20, 10))
    );
    assert_eq!(
        scissor_rect_for_rect(drawn, 2.0, turned),
        Some((60, 0, 10, 10))
    );
}

#[test]
fn a_retained_glyph_run_under_a_turn_adds_its_raster_origin_before_the_turn() {
    let raster = Rect {
        x: 7.0,
        y: 3.0,
        width: 8.0,
        height: 8.0,
    };
    let untransformed =
        TextResources::retained_glyph_viewport(viewport(SegmentTransform::Identity), raster);
    assert_eq!(untransformed.offset, [3.0, 17.0]);
    assert_eq!(untransformed.origin, [0.0, 0.0]);
    let turned = TextResources::retained_glyph_viewport(viewport(quarter_turn()), raster);
    assert_eq!(turned.offset, [10.0, 20.0]);
    assert_eq!(turned.transform, quarter_turn());
    assert_eq!(turned.origin, [7.0, 3.0]);
}

#[test]
fn a_draw_samples_as_it_asks_on_the_pixel_grid_and_filtered_off_it() {
    for sampling in [ImageSampling::Nearest, ImageSampling::Linear] {
        assert_eq!(
            sampling_under(sampling, SegmentTransform::Identity),
            sampling
        );
        assert_eq!(
            sampling_under(sampling, quarter_turn()),
            ImageSampling::Linear
        );
    }
}

#[test]
fn a_retained_run_no_frame_draws_gives_its_quads_back() {
    let (_lock, mut renderer) = test_renderer();
    let quad = quad_at(0.0, renderer.text.glyph_atlas.size());
    for key in [1, 2].map(TextGlyphRunCacheKey) {
        let kept = retain_quad(&mut renderer, key, quad);
        assert!(kept.is_some());
    }
    for _ in 0..TEXT_GLYPH_GPU_RUN_IDLE_FRAMES {
        renderer.text.begin_text_glyph_run_frame();
        assert!(
            renderer
                .text
                .retained_text_glyph_run(TextGlyphRunCacheKey(2))
                .is_some()
        );
    }
    assert!(
        renderer
            .text
            .glyph_gpu_run_cache
            .peek(&TextGlyphRunCacheKey(1))
            .is_some()
    );
    renderer.text.begin_text_glyph_run_frame();
    assert!(
        renderer
            .text
            .glyph_gpu_run_cache
            .peek(&TextGlyphRunCacheKey(1))
            .is_none(),
        "an idle run leaves after its idle frames"
    );
    assert!(
        renderer
            .text
            .glyph_gpu_run_cache
            .peek(&TextGlyphRunCacheKey(2))
            .is_some()
    );
}

#[test]
fn consecutive_shared_glyph_quads_draw_as_one_until_a_state_changes() {
    let (_lock, mut renderer) = test_renderer();
    let texel = renderer
        .text
        .glyph_atlas
        .bind_group(SegmentTransform::Identity);
    let filtered = renderer.text.glyph_atlas.bind_group(quarter_turn());
    let full = (0, 0, 8, 8);
    let half = (0, 0, 4, 8);
    let plain = GlyphQuads::Plain;
    let mut cmds = vec![
        GlyphDrawCmd::shared((0..1, plain), Some(full), full, Rc::clone(&texel)),
        GlyphDrawCmd::shared((1..3, plain), Some(full), full, Rc::clone(&texel)),
        GlyphDrawCmd::shared((3..4, plain), Some(half), half, Rc::clone(&texel)),
        GlyphDrawCmd::shared((4..5, plain), Some(half), half, Rc::clone(&filtered)),
        GlyphDrawCmd::shared((6..7, plain), Some(half), half, Rc::clone(&filtered)),
    ];
    queue_glyph(&mut renderer, 1, 0.0, &mut cmds);
    cmds.push(GlyphDrawCmd::shared(
        (7..8, plain),
        Some(half),
        half,
        Rc::clone(&filtered),
    ));
    cmds.push(GlyphDrawCmd::shared(
        (8..9, GlyphQuads::Aligned),
        Some(half),
        half,
        Rc::clone(&filtered),
    ));

    let draws: Vec<_> = GlyphDraws::new(&cmds)
        .map(|draw| match draw.step {
            GlyphDrawStep::Shared(instances, _) => (Some(instances), draw.scissor),
            GlyphDrawStep::Retained(_) => (None, draw.scissor),
        })
        .collect();

    assert_eq!(
        draws,
        vec![
            (Some(0..3), Some(full)),
            (Some(3..4), Some(half)),
            (Some(4..5), Some(half)),
            (Some(6..7), Some(half)),
            (None, Some((0, 0, 8, 8))),
            (Some(7..8), Some(half)),
            (Some(8..9), Some(half)),
        ],
        "a new scissor, a new atlas, a gap in the quads, a retained run and a new quad kind each \
         start a draw"
    );
}

fn filled_run(x: f32, width: f32, color: Color) -> RunDraw {
    let mut recorder = cranpose_ui_graphics::ShapeRecorder::default();
    recorder.push_primitive(cranpose_ui_graphics::DrawPrimitive::Rect {
        rect: Rect {
            x,
            y: 0.0,
            width,
            height: 32.0,
        },
        brush: cranpose_ui_graphics::Brush::solid(color),
        stroke: None,
    });
    RunDraw::whole(
        Arc::new(recorder),
        crate::scene::Placement::at(Point::default(), None, None),
    )
    .expect("a run with a rect")
}

fn push_label(scene: &mut SceneBank, x: f32, color: Color, clip: Option<Rect>) {
    let style = TextStyle {
        span_style: cranpose_ui::text::SpanStyle {
            font_size: cranpose_ui::text::TextUnit::Sp(18.0),
            ..Default::default()
        },
        paragraph_style: cranpose_ui::text::ParagraphStyle {
            text_motion: Some(cranpose_ui::text::TextMotion::Static),
            ..Default::default()
        },
    };
    let text = cranpose_ui::text::shared_plain_annotated_string("MM");
    let layout = cranpose_ui::AppContext::new().enter(|| {
        cranpose_ui::text::set_text_fonts(TextFonts::from_fonts_or_default(&[]).resolver());
        cranpose_ui::text::prepare_text_layout(
            &text,
            &style,
            TextLayoutOptions::default(),
            Some(30.0),
        )
        .layout
        .clone()
    });
    scene.push_text(TextDraw::new(crate::scene::TextDrawInit {
        node_id: NodeId(1),
        rect: Rect {
            x,
            y: 4.0,
            width: 30.0,
            height: 24.0,
        },
        snap_anchor: None,
        text: DrawnText::of(
            cranpose_ui::text::shared_plain_render_string("MM"),
            &style,
            Default::default(),
        ),
        layout,
        color,
        layer_paint: cranpose_render_common::layer_paint::LayerPaint::NONE,
        text_style: SharedTextStyle::new(style),
        font_size: 18.0,
        scale: 1.0,
        clip,
    }));
}

/// Draws `scene` into a 128×32 target; the target's pixels and the draws
/// the pass issued.
fn draw_scene(renderer: &mut GpuRenderer, scene: &WrittenLayer) -> (Vec<u8>, u32) {
    draw_scenes(renderer, &[scene.view()])
}

// Draws `scenes` into one 128×32 target, each in a pass of its own over
// the ones before; the target's pixels and the draws the passes issued.
fn draw_scenes(renderer: &mut GpuRenderer, scenes: &[SceneView<'_>]) -> (Vec<u8>, u32) {
    let target = crate::offscreen::create_2d_texture(
        &renderer.device,
        renderer.pipelines.composition_format,
        128,
        32,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        Some("Batched text test"),
    );
    let view = target.create_view(&Default::default());
    renderer.viewport_uniforms.begin_frame();
    renderer.run_store.begin_frame(false);
    renderer.text.glyph_run_arena.begin_frame();
    renderer.frame_stats.draw_calls.set(0);
    let passes: Vec<_> = scenes
        .iter()
        .map(|&scene| [PassSegment::plain(scene, [0.0, 0.0], 1.0)])
        .collect();
    let (device, queue) = (Arc::clone(&renderer.device), Arc::clone(&renderer.queue));
    let mut pass_scratch = crate::draw_pass::PassScratch::default();
    let mut executor = WgpuFrameGraphExecutor::new();
    let execution = executor.execute_single_recorded_pass(&device, &queue, None, |recorder| {
        for (index, segments) in passes.iter().enumerate() {
            let load = if index == 0 {
                wgpu::LoadOp::Clear(wgpu::Color::BLACK)
            } else {
                wgpu::LoadOp::Load
            };
            renderer.encode_pass(
                (recorder, &mut pass_scratch),
                PassTarget {
                    view: &view,
                    width: 128,
                    height: 32,
                },
                (segments, SegmentLayout::Stacked),
                load,
                "Batched text test",
            )?;
        }
        renderer.stage_frame_uploads(recorder);
        renderer.viewport_uniforms.uploads.finish_frame();
        renderer.run_store.finish_frame();
        Ok(())
    });
    execution.expect("draw the scene");
    let pixels = crate::frame_graph::read_test_texture(&renderer.device, &renderer.queue, &target);
    assert_eq!(renderer.device_error_count(), 0);
    (pixels, renderer.frame_stats.draw_calls.get())
}

fn pixel_at(pixels: &[u8], x: usize, y: usize) -> &[u8] {
    let bytes = COMPOSITION_BYTES_PER_PIXEL as usize;
    let offset = (y * 128 + x) * bytes;
    &pixels[offset..offset + bytes]
}

fn has_text_pixels(pixels: &[u8], columns: std::ops::Range<usize>, background: &[u8]) -> bool {
    columns
        .flat_map(|x| (0..32).map(move |y| (x, y)))
        .any(|(x, y)| pixel_at(pixels, x, y) != background)
}

#[test]
fn labels_between_shapes_they_do_not_touch_draw_in_one_batch() {
    let (_lock, mut renderer) = test_renderer();
    let red = Color(1.0, 0.0, 0.0, 1.0);
    let scene = WrittenLayer::of(|scene| {
        for x in [0.0, 64.0] {
            scene.push_run(filled_run(x, 40.0, red));
            push_label(scene, x + 4.0, Color::WHITE, None);
        }
    });
    let (pixels, draws) = draw_scene(&mut renderer, &scene);
    let background = pixel_at(&pixels, 2, 2).to_vec();
    assert!(
        has_text_pixels(&pixels, 4..34, &background),
        "the first label shows over its card"
    );
    assert!(
        has_text_pixels(&pixels, 68..98, &background),
        "the second label shows over its card"
    );
    assert_eq!(
        draws, 3,
        "one interior pre-pass draw, one shape draw and one glyph draw for both cards: \
         a label's quads past its draw rect are cut, so it needs no scissor of its own"
    );
}

#[test]
fn a_shape_over_a_label_still_draws_over_it() {
    let (_lock, mut renderer) = test_renderer();
    let red = Color(1.0, 0.0, 0.0, 1.0);
    let blue = Color(0.0, 0.0, 1.0, 1.0);
    let scene = WrittenLayer::of(|scene| {
        scene.push_run(filled_run(0.0, 40.0, red));
        push_label(scene, 4.0, Color::WHITE, None);
        scene.push_run(filled_run(0.0, 128.0, blue));
    });
    let (pixels, _) = draw_scene(&mut renderer, &scene);
    let covered = pixel_at(&pixels, 20, 16).to_vec();
    for x in 0..128 {
        for y in 0..32 {
            assert_eq!(
                pixel_at(&pixels, x, y),
                covered.as_slice(),
                "the blue shape covers the label at {x},{y}"
            );
        }
    }
}

// A 4 pixel square at (8, `y`) under `snap`.
fn dot_run(y: f32, snap: Option<SnapAnchor>, color: Color) -> RunDraw {
    let mut recorder = cranpose_ui_graphics::ShapeRecorder::default();
    recorder.push_primitive(cranpose_ui_graphics::DrawPrimitive::Rect {
        rect: Rect {
            x: 8.0,
            y,
            width: 4.0,
            height: 4.0,
        },
        brush: cranpose_ui_graphics::Brush::solid(color),
        stroke: None,
    });
    RunDraw::whole(
        Arc::new(recorder),
        crate::scene::Placement::at(Point::default(), snap, None),
    )
    .expect("a run with a rect")
}

// A card, a label on it cut off below row 16, then `dot`, each when asked.
fn card_label_dot(label: bool, dot: Option<RunDraw>) -> WrittenLayer {
    WrittenLayer::of(|scene| {
        scene.push_run(filled_run(0.0, 40.0, Color(1.0, 0.0, 0.0, 1.0)));
        if label {
            let clip = Rect {
                x: 0.0,
                y: 0.0,
                width: 40.0,
                height: 16.0,
            };
            push_label(scene, 4.0, Color::WHITE, Some(clip));
        }
        if let Some(dot) = dot {
            scene.push_run(dot);
        }
    })
}

#[test]
fn a_shape_that_shares_no_pixel_with_a_held_label_joins_its_batch() {
    let (_lock, mut renderer) = test_renderer();
    let blue = Color(0.0, 0.0, 1.0, 1.0);
    for snap in [Some(SnapAnchor::rigid(Point::default())), None] {
        let dot = || Some(dot_run(16.0, snap, blue));
        let (pixels, draws) = draw_scene(&mut renderer, &card_label_dot(true, dot()));
        let (label_alone, _) = draw_scene(&mut renderer, &card_label_dot(true, None));
        let (dot_alone, _) = draw_scene(&mut renderer, &card_label_dot(false, dot()));
        assert_eq!(
            draws, 3,
            "the label ends at row 16 and the dot under {snap:?} starts there, so the dot joins \
             the card's shape draw: one interior pre-pass draw, one shape draw and one glyph draw"
        );
        for y in 0..32 {
            let expected = if y < 16 { &label_alone } else { &dot_alone };
            for x in 0..128 {
                assert_eq!(
                    pixel_at(&pixels, x, y),
                    pixel_at(expected, x, y),
                    "the label and the dot under {snap:?} share no pixel, so drawing the dot \
                     first changes none, at {x},{y}"
                );
            }
        }
    }
}

// A 45 degree line 0.2 wide under `snap` whose butt end's right corner
// lies 0.58 pixel left of the centre of pixel (`x`, `y`): across and along
// the line that centre is 0.46 pixel from the line's edges, so it still
// takes coverage, and the shape stage snaps no line to the pixel grid.
fn slanted_line_run(x: usize, y: usize, snap: Option<SnapAnchor>, color: Color) -> RunDraw {
    let end = Point {
        x: x as f32 - 0.15,
        y: y as f32 + 0.5,
    };
    let start = Point {
        x: end.x - 8.0,
        y: end.y - 8.0,
    };
    let mut recorder = cranpose_ui_graphics::ShapeRecorder::default();
    recorder.push_primitive(cranpose_ui_graphics::DrawPrimitive::Line {
        rect: Rect {
            x: start.x,
            y: start.y,
            width: 8.0,
            height: 8.0,
        },
        brush: cranpose_ui_graphics::Brush::solid(color),
        start,
        end,
        stroke: cranpose_ui_graphics::Stroke::new(0.2),
    });
    RunDraw::whole(
        Arc::new(recorder),
        crate::scene::Placement::at(Point::default(), snap, None),
    )
    .expect("a run with a line")
}

// Writes the red card with a white label on it cut to `clip`.
fn push_card_and_label(scene: &mut SceneBank, clip: Rect) {
    scene.push_run(filled_run(0.0, 40.0, Color(1.0, 0.0, 0.0, 1.0)));
    push_label(scene, 4.0, Color::WHITE, Some(clip));
}

// The red card with a white label on it cut to `clip`, as one scene.
fn card_and_label(clip: Rect) -> WrittenLayer {
    WrittenLayer::of(|scene| push_card_and_label(scene, clip))
}

#[test]
fn a_slanted_line_whose_corner_reaches_a_held_label_draws_after_it() {
    let (_lock, mut renderer) = test_renderer();
    let blue = Color(0.0, 0.0, 1.0, 1.0);
    let whole = Rect {
        x: 0.0,
        y: 0.0,
        width: 128.0,
        height: 32.0,
    };
    let white = WrittenLayer::of(|white| white.push_run(filled_run(0.0, 128.0, Color::WHITE)));
    let (white, _) = draw_scene(&mut renderer, &white);
    let (label, _) = draw_scene(&mut renderer, &card_and_label(whole));
    let (x, y) = (12..34)
        .flat_map(|x| (10..28).map(move |y| (x, y)))
        .find(|&(x, y)| pixel_at(&label, x, y) == pixel_at(&white, x, y))
        .expect("the label inks a pixel whole");
    // Cut at column `x`, the label's glyphs hold no column the line's own
    // rect reaches.
    let cut = Rect {
        x: x as f32,
        ..whole
    };
    for snap in [Some(SnapAnchor::rigid(Point::default())), None] {
        let line = WrittenLayer::of(|scene| scene.push_run(slanted_line_run(x, y, snap, blue)));
        let both = WrittenLayer::of(|scene| {
            push_card_and_label(scene, cut);
            scene.push_run(slanted_line_run(x, y, snap, blue));
        });
        let (pixels, _) = draw_scene(&mut renderer, &both);
        let card = card_and_label(cut);
        let (in_turn, _) = draw_scenes(&mut renderer, &[card.view(), line.view()]);
        assert_ne!(
            pixel_at(&in_turn, x, y),
            pixel_at(&label, x, y),
            "the line under {snap:?} tints the label's whole pixel {x},{y} it draws over"
        );
        for row in 0..32 {
            for column in 0..128 {
                assert_eq!(
                    pixel_at(&pixels, column, row),
                    pixel_at(&in_turn, column, row),
                    "the line under {snap:?} draws after the label its corner reaches, as a \
                     pass of its own would, at {column},{row}"
                );
            }
        }
    }
}

#[test]
fn shared_glyphs_inside_their_scissor_draw_unclipped_within_their_bounds() {
    let glyphs = [(1.0, 1.0), (4.5, 2.0)].map(|(x, y)| GlyphInstance {
        place: [x, y],
        ..quad_at(x, 512)
    });
    let extent = glyphs.iter().fold(GlyphExtent::EMPTY, |mut extent, glyph| {
        extent.add(glyph.rect());
        extent
    });
    let identity = ViewportUniformParams {
        offset: [0.0, 0.0],
        ..viewport(SegmentTransform::Identity)
    };
    assert_eq!(
        shared_glyph_clip(extent, (0, 0, 8, 8), identity),
        (None, (1, 1, 6, 3)),
        "glyphs inside the scissor need none, and draw within their own bounds"
    );
    assert_eq!(
        shared_glyph_clip(extent, (2, 0, 6, 8), identity),
        (Some((2, 0, 6, 8)), (2, 0, 6, 8)),
        "a glyph past the scissor keeps it"
    );
}

/// A full-height rect across the target, clipped to `columns`.
fn clipped_run(columns: std::ops::Range<f32>, color: Color) -> RunDraw {
    let run = filled_run(0.0, 128.0, color);
    let clip = Rect {
        x: columns.start,
        y: 0.0,
        width: columns.end - columns.start,
        height: 32.0,
    };
    let mut run = run;
    run.placement = crate::scene::Placement::at(Point::default(), None, Some(clip));
    run
}

#[test]
fn runs_under_different_clips_each_keep_their_own_pixels() {
    let (_lock, mut renderer) = test_renderer();
    let red = Color(1.0, 0.0, 0.0, 1.0);
    let blue = Color(0.0, 0.0, 1.0, 1.0);
    let scene = WrittenLayer::of(|scene| {
        scene.push_run(clipped_run(10.25..40.5, red));
        scene.push_run(clipped_run(60.5..90.0, blue));
    });
    let (pixels, _) = draw_scene(&mut renderer, &scene);
    let black = pixel_at(&pixels, 0, 16).to_vec();
    let red_pixel = pixel_at(&pixels, 20, 16).to_vec();
    let blue_pixel = pixel_at(&pixels, 70, 16).to_vec();
    assert_ne!(red_pixel, black);
    assert_ne!(blue_pixel, black);
    // A pixel shows a run when its centre lies within the run's clip.
    for x in 0..128 {
        let centre = x as f32 + 0.5;
        let expected = if (10.25..=40.5).contains(&centre) {
            &red_pixel
        } else if (60.5..=90.0).contains(&centre) {
            &blue_pixel
        } else {
            &black
        };
        for y in [0, 16, 31] {
            assert_eq!(
                pixel_at(&pixels, x, y),
                expected.as_slice(),
                "pixel {x},{y}"
            );
        }
    }
}

// Where the atlas of `renderer` holds the filled square of the embedded font
// at `size` pixels per em, put there now; `None` when the atlas is full.
fn placed_square(renderer: &mut GpuRenderer, size: f32) -> Option<[u16; 2]> {
    let typeface = default_typeface().expect("the embedded font");
    let glyph = typeface.glyph('\u{25A0}').expect("a filled square");
    let key = GlyphStyleKey {
        masks: GlyphMaskKey::of(&typeface, glyph, size, GlyphRaster::default()),
        luminance: TextLuminance::of_color(Color::WHITE),
    };
    let TextResources {
        glyph_atlas,
        glyph_mask_cache,
        ..
    } = &mut renderer.text;
    let style = glyph_atlas.style(key);
    glyph_atlas
        .find_place(
            (style, &key),
            (&typeface, glyph),
            glyph_mask_cache,
            &mut renderer.frame_stats,
        )
        .map(|place| place.size)
}

#[test]
fn a_glyph_placed_before_the_atlas_fills_reaches_the_atlas_its_draws_bind() {
    let (_lock, mut renderer) = test_renderer();
    placed_square(&mut renderer, 40.0).expect("the glyph fits");
    let mut commands = Vec::new();
    queue_glyph(&mut renderer, 1, 0.0, &mut commands);
    let side = renderer.text.glyph_atlas.size() as f32;
    assert!(
        placed_square(&mut renderer, side * 2.0).is_none(),
        "a glyph larger than the atlas fills it"
    );
    let DrawParts {
        text, mut upload, ..
    } = renderer.draw_parts();
    let filled = TextGlyphRunCacheKey(2);
    assert!(text.empty_full_atlas(filled, &mut false, &mut upload));
    let target = draw_queued(&mut renderer, &mut commands);
    assert_white_columns(
        &renderer,
        &target,
        |x| x < 2,
        "the glyph placed before the atlas filled",
    );
}

pub(super) fn styled_text_draw(
    node_id: NodeId,
    content: &str,
    rect: Rect,
    color: Color,
    style: TextStyle,
    clip: Option<Rect>,
) -> TextDraw {
    let font_size = match style.span_style.font_size {
        cranpose_ui::text::TextUnit::Sp(size) => size,
        _ => 16.0,
    };
    let annotated = cranpose_ui::text::shared_plain_annotated_string(content);
    let layout = cranpose_ui::AppContext::new().enter(|| {
        cranpose_ui::text::set_text_fonts(TextFonts::from_fonts_or_default(&[]).resolver());
        cranpose_ui::text::prepare_text_layout(
            &annotated,
            &style,
            TextLayoutOptions::default(),
            Some(rect.width),
        )
        .layout
        .clone()
    });
    TextDraw::new(crate::scene::TextDrawInit {
        node_id,
        rect,
        snap_anchor: None,
        text: DrawnText::of(
            cranpose_ui::text::shared_plain_render_string(content),
            &style,
            Default::default(),
        ),
        layout,
        color,
        layer_paint: cranpose_render_common::layer_paint::LayerPaint::NONE,
        text_style: SharedTextStyle::new(style),
        font_size,
        scale: 1.0,
        clip,
    })
}

fn plain_static_style() -> TextStyle {
    TextStyle {
        span_style: cranpose_ui::text::SpanStyle {
            font_size: cranpose_ui::text::TextUnit::Sp(16.0),
            ..Default::default()
        },
        paragraph_style: cranpose_ui::text::ParagraphStyle {
            text_motion: Some(cranpose_ui::text::TextMotion::Static),
            ..Default::default()
        },
    }
}

fn italic_bold_static_style() -> TextStyle {
    let mut style = plain_static_style();
    style.span_style.font_style = Some(cranpose_ui::text::FontStyle::Italic);
    style.span_style.font_weight = Some(cranpose_ui::text::FontWeight::BOLD);
    style
}

fn append_text_into_sink(
    renderer: &mut GpuRenderer,
    draw: &TextDraw,
    rect: Rect,
    vp: ViewportUniformParams,
    instances: &mut GlyphInstances,
    cmds: &mut Vec<GlyphDrawCmd>,
    merge_from: usize,
) -> Option<TargetRect> {
    let mut parts = renderer.draw_parts();
    let mut sink = GlyphCmdSink {
        cmds,
        merge_from,
        merged_bounds: None,
    };
    assert!(
        parts.text.append_text_glyph_draws(
            (draw, (rect, 1.0)),
            (vp, PassDepth::Off),
            1.0,
            instances,
            &mut sink,
            &mut parts.upload,
        ),
        "text draw succeeds through glyph atlas"
    );
    sink.merged_bounds
}

fn test_viewport_128x32() -> ViewportUniformParams {
    ViewportUniformParams {
        width: 128,
        height: 32,
        offset: [0.0, 0.0],
        ..viewport(SegmentTransform::Identity)
    }
}

#[test]
fn unclipped_interior_bypass_matches_tight_margin_and_empty_text() {
    let (_lock, mut renderer) = test_renderer();
    let vp = test_viewport_128x32();
    let rect = Rect {
        x: 12.0,
        y: 4.0,
        width: 40.0,
        height: 24.0,
    };
    let interior = styled_text_draw(
        NodeId(10),
        "MM",
        rect,
        Color::WHITE,
        plain_static_style(),
        None,
    );
    // Clip with < 1 px margin on the left skips the unclipped interior bypass
    // while still enclosing every glyph.
    let tight = styled_text_draw(
        NodeId(11),
        "MM",
        rect,
        Color::WHITE,
        plain_static_style(),
        Some(Rect {
            x: 11.5,
            y: 0.0,
            width: 110.0,
            height: 32.0,
        }),
    );

    let mut interior_instances = GlyphInstances::default();
    let mut interior_cmds = Vec::new();
    let mut tight_instances = GlyphInstances::default();
    let mut tight_cmds = Vec::new();
    append_text_into_sink(
        &mut renderer,
        &interior,
        rect,
        vp,
        &mut interior_instances,
        &mut interior_cmds,
        0,
    );
    append_text_into_sink(
        &mut renderer,
        &tight,
        rect,
        vp,
        &mut tight_instances,
        &mut tight_cmds,
        0,
    );
    assert_eq!(
        interior_instances.plain.as_slice(),
        tight_instances.plain.as_slice(),
        "unclipped interior bypass must emit identical glyph quads"
    );
    assert_eq!(
        interior_cmds.len(),
        1,
        "interior label emits one draw command"
    );
    assert_eq!(
        tight_cmds.len(),
        1,
        "tight-margin label emits one draw command"
    );
    assert_eq!(
        interior_cmds[0].bounds(),
        tight_cmds[0].bounds(),
        "unclipped interior bypass must compute identical command bounds"
    );

    // Spaces-only text in the interior emits zero quads/commands on both miss
    // and cached exact hit.
    let spaces = styled_text_draw(
        NodeId(12),
        "   ",
        rect,
        Color::WHITE,
        plain_static_style(),
        None,
    );
    let mut space_instances = GlyphInstances::default();
    let mut space_cmds = Vec::new();
    for _ in 0..2 {
        append_text_into_sink(
            &mut renderer,
            &spaces,
            rect,
            vp,
            &mut space_instances,
            &mut space_cmds,
            0,
        );
    }
    assert!(
        space_instances.plain.is_empty() && space_cmds.is_empty(),
        "whitespace label emits no glyph instances or draw commands"
    );
}

#[test]
fn unclipped_interior_italic_bold_overshoot_matches_tight_clip_pixels() {
    let (_lock, mut renderer) = test_renderer();
    let box_rect = Rect {
        x: 20.0,
        y: 4.0,
        width: 30.0,
        height: 22.0,
    };
    let tight_clip = Rect {
        x: 19.5,
        y: 0.0,
        width: 100.0,
        height: 32.0,
    };
    let italic_interior = WrittenLayer::of(|scene| {
        scene.push_text(styled_text_draw(
            NodeId(13),
            "Wf",
            box_rect,
            Color::WHITE,
            italic_bold_static_style(),
            None,
        ));
    });
    let italic_tight = WrittenLayer::of(|scene| {
        scene.push_text(styled_text_draw(
            NodeId(14),
            "Wf",
            box_rect,
            Color::WHITE,
            italic_bold_static_style(),
            Some(tight_clip),
        ));
    });
    let (pixels_interior, _) = draw_scene(&mut renderer, &italic_interior);
    let (pixels_tight, _) = draw_scene(&mut renderer, &italic_tight);
    assert_eq!(
        pixels_interior, pixels_tight,
        "synthesized italic+bold renders identically with or without interior bypass"
    );
}

fn push_three_labels(scene: &mut SceneBank, first_id: usize) {
    for (offset, x) in [4.0, 44.0, 84.0].into_iter().enumerate() {
        scene.push_text(styled_text_draw(
            NodeId(first_id + offset),
            "MM",
            Rect {
                x,
                y: 4.0,
                width: 30.0,
                height: 24.0,
            },
            Color::WHITE,
            plain_static_style(),
            None,
        ));
    }
}

#[test]
fn coalesced_front_glyphs_preserve_painter_ordering_and_held_cap() {
    let (_lock, mut renderer) = test_renderer();
    let red = Color(1.0, 0.0, 0.0, 1.0);
    let blue = Color(0.0, 0.0, 1.0, 1.0);
    let green = Color(0.0, 1.0, 0.0, 1.0);
    let top_rect = Rect {
        x: 44.0,
        y: 4.0,
        width: 30.0,
        height: 24.0,
    };
    let overlapping_box = filled_run(44.0, 24.0, blue);

    // Three consecutive interior labels coalesce into one held front draw; a
    // shape overlapping only the middle label still triggers Behind/Flush
    // ordering, and a later label over that shape draws on top of it.
    let combined = WrittenLayer::of(|scene| {
        scene.push_run(filled_run(0.0, 128.0, red));
        push_three_labels(scene, 20);
        scene.push_run(overlapping_box.clone());
        scene.push_text(styled_text_draw(
            NodeId(23),
            "MM",
            top_rect,
            green,
            plain_static_style(),
            None,
        ));
    });
    let layer_bg = WrittenLayer::of(|scene| scene.push_run(filled_run(0.0, 128.0, red)));
    let layer_front = WrittenLayer::of(|scene| push_three_labels(scene, 24));
    let layer_mid = WrittenLayer::of(|scene| scene.push_run(overlapping_box));
    let layer_top = WrittenLayer::of(|scene| {
        scene.push_text(styled_text_draw(
            NodeId(27),
            "MM",
            top_rect,
            green,
            plain_static_style(),
            None,
        ));
    });
    let (actual, _) = draw_scene(&mut renderer, &combined);
    let (expected, _) = draw_scenes(
        &mut renderer,
        &[
            layer_bg.view(),
            layer_front.view(),
            layer_mid.view(),
            layer_top.view(),
        ],
    );
    assert_eq!(
        actual, expected,
        "coalesced front labels preserve exact painter ordering against shapes and later labels"
    );

    // More than MAX_HELD_DRAWS (256) coalesced front labels still flush once
    // the held cap is reached and draw underneath a later covering shape.
    let many_labels = WrittenLayer::of(|scene| {
        for index in 0..270usize {
            let x = 4.0 + ((index % 20) as f32) * 5.0;
            scene.push_text(styled_text_draw(
                NodeId(100 + index),
                "I",
                Rect {
                    x,
                    y: 4.0,
                    width: 12.0,
                    height: 20.0,
                },
                Color::WHITE,
                plain_static_style(),
                None,
            ));
        }
        scene.push_run(filled_run(0.0, 128.0, blue));
    });
    let (covered, _) = draw_scene(&mut renderer, &many_labels);
    let blue_pixel = pixel_at(&covered, 0, 0).to_vec();
    for x in 0..128 {
        for y in 0..32 {
            assert_eq!(
                pixel_at(&covered, x, y),
                blue_pixel.as_slice(),
                "covering shape draws over >256 coalesced held labels at {x},{y}"
            );
        }
    }
}

fn sink_test_pair(first: (u64, &str), second: (u64, &str)) -> ((Rect, TextDraw), (Rect, TextDraw)) {
    let style = plain_static_style();
    let rect_a = Rect {
        x: 6.0,
        y: 4.0,
        width: 24.0,
        height: 22.0,
    };
    let rect_b = Rect {
        x: 40.0,
        y: 4.0,
        width: 24.0,
        height: 22.0,
    };
    let draw_a = styled_text_draw(
        NodeId(first.0 as usize),
        first.1,
        rect_a,
        Color::WHITE,
        style.clone(),
        None,
    );
    let draw_b = styled_text_draw(
        NodeId(second.0 as usize),
        second.1,
        rect_b,
        Color::WHITE,
        style,
        None,
    );
    ((rect_a, draw_a), (rect_b, draw_b))
}

#[test]
fn glyph_cmd_sink_coalesces_within_generation_and_splits_on_atlas_reset() {
    let (_lock, mut renderer) = test_renderer();
    let vp = test_viewport_128x32();
    let ((rect_a, draw_a), (rect_b, draw_b)) = sink_test_pair((400, "A"), (401, "B"));
    let mut instances = GlyphInstances::default();
    let mut cmds = Vec::new();

    let merged_a = append_text_into_sink(
        &mut renderer,
        &draw_a,
        rect_a,
        vp,
        &mut instances,
        &mut cmds,
        0,
    );
    assert!(
        merged_a.is_none(),
        "first command has nothing prior to merge into"
    );

    let merged_b = append_text_into_sink(
        &mut renderer,
        &draw_b,
        rect_b,
        vp,
        &mut instances,
        &mut cmds,
        0,
    );
    assert!(
        merged_b.is_some(),
        "second compatible text coalesces into the tail command"
    );
    assert_eq!(
        cmds.len(),
        1,
        "two compatible texts coalesce into one GlyphDrawCmd"
    );

    {
        let DrawParts {
            text, mut upload, ..
        } = renderer.draw_parts();
        assert!(
            text.empty_full_atlas(TextGlyphRunCacheKey(99), &mut false, &mut upload),
            "atlas reset advances generation"
        );
    }

    let merged_c = append_text_into_sink(
        &mut renderer,
        &draw_b,
        rect_b,
        vp,
        &mut instances,
        &mut cmds,
        0,
    );
    assert!(
        merged_c.is_none(),
        "command after atlas reset must not coalesce across atlas generations"
    );
    assert_eq!(
        cmds.len(),
        2,
        "atlas generation change starts a separate GlyphDrawCmd"
    );
}

#[test]
fn glyph_table_mru_style_luminance_and_clear_reset_invariants() {
    let (_lock, mut renderer) = test_renderer();
    let typeface = default_typeface().expect("the embedded font");
    let glyph = typeface.glyph('A').expect("letter A");
    let TextResources {
        glyph_atlas,
        glyph_mask_cache,
        ..
    } = &mut renderer.text;

    let colors = [
        Color(0.0, 0.0, 0.0, 1.0),
        Color(0.0, 0.0, 0.0, 0.4),
        Color(1.0, 1.0, 1.0, 1.0),
        Color(0.4, 0.6, 0.2, 0.8),
        Color(0.5_f32.next_down() / 255.0, 0.5 / 255.0, 1.2, 1.0),
        Color(-0.01, f32::NAN, 0.5, 1.0),
    ];
    for color in colors {
        assert_eq!(
            TextLuminance::of_srgb(GlyphColor::of(color).rgb()),
            TextLuminance::of_color(color),
            "GlyphColor sRGB luminance must match TextLuminance::of_color for {color:?}"
        );
    }

    let key_a = GlyphStyleKey {
        masks: GlyphMaskKey::of(&typeface, GlyphId(0), 16.0, GlyphRaster::default()),
        luminance: TextLuminance::of_color(Color::WHITE),
    };
    let key_b = GlyphStyleKey {
        masks: GlyphMaskKey::of(&typeface, GlyphId(0), 20.0, GlyphRaster::default()),
        luminance: TextLuminance::of_color(Color::BLACK),
    };
    let style_a = glyph_atlas.style(key_a);
    assert_eq!(
        glyph_atlas.style(key_a),
        style_a,
        "repeated lookup hits MRU style"
    );
    let style_b = glyph_atlas.style(key_b);
    assert_ne!(style_a, style_b, "distinct style keys get distinct ids");
    assert_eq!(
        glyph_atlas.style(key_a),
        style_a,
        "alternating back finds prior style via reverse scan"
    );

    let placed = glyph_atlas
        .find_place(
            (style_a, &key_a),
            (&typeface, glyph),
            glyph_mask_cache,
            &mut renderer.frame_stats,
        )
        .expect("glyph places in atlas");
    assert!(placed.size[0] > 0, "placed glyph has non-zero width");
    assert!(
        glyph_atlas.recent_place(style_a, glyph).is_some(),
        "placed glyph hits table slot within the same frame"
    );

    // Below LRU eviction pressure, begin_frame keeps the direct-mapped table warm.
    glyph_atlas.begin_frame();
    assert_eq!(
        glyph_atlas.style(key_a),
        style_a,
        "begin_frame keeps style warm while atlas entries stay below eviction pressure"
    );
    assert!(
        glyph_atlas.recent_place(style_a, glyph).is_some(),
        "warm table keeps cached glyph place across frames"
    );

    // Atlas reset discards the old table and starts fresh.
    glyph_atlas.reset(
        &renderer.pipelines.device,
        &renderer.pipelines.image_bind_group_layout,
        GlyphSamplers {
            nearest: &renderer.pipelines.image_nearest_sampler,
            linear: &renderer.pipelines.image_linear_sampler,
        },
    );
    let style_a_next = glyph_atlas.style(key_a);
    assert!(
        glyph_atlas.recent_place(style_a_next, glyph).is_none(),
        "fresh atlas after reset has empty table slots"
    );
}

#[test]
fn turned_glyph_commands_never_coalesce_eagerly_in_sink() {
    let (_lock, mut renderer) = test_renderer();
    renderer.text.glyph_atlas.prepare();
    let ((rect_a, draw_a), (rect_b, draw_b)) = sink_test_pair((410, "TurnA"), (411, "TurnB"));
    let turned_vp = ViewportUniformParams {
        transform: SegmentTransform::affine([0.866, -0.5, 0.5, 0.866], [0.0, 0.0])
            .expect("invertible rotation"),
        ..test_viewport_128x32()
    };

    let mut instances = GlyphInstances::default();
    let mut cmds = Vec::new();
    let merged_a = append_text_into_sink(
        &mut renderer,
        &draw_a,
        rect_a,
        turned_vp,
        &mut instances,
        &mut cmds,
        0,
    );
    assert!(merged_a.is_none(), "first turned text pushes its own cmd");
    let merged_b = append_text_into_sink(
        &mut renderer,
        &draw_b,
        rect_b,
        turned_vp,
        &mut instances,
        &mut cmds,
        0,
    );
    assert!(
        merged_b.is_none(),
        "turned commands must not coalesce eagerly before group_glyph_kinds"
    );
    assert_eq!(
        cmds.len(),
        2,
        "two turned texts keep separate per-cell bounds in GlyphDrawCmd"
    );
}
