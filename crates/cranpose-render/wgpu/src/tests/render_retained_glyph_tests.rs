use bytemuck::Zeroable;
use cranpose_core::{NodeId, collections::bounded_lru::BoundedLruCache};
use cranpose_render_common::{
    glyph_mask::{GlyphInk, GlyphMask, GlyphMaskKey, GlyphRaster},
    text_atlas::{AtlasGlyph, RunInk},
    text_fonts::{TextFonts, default_typeface},
};
use cranpose_ui::text::{SharedTextStyle, TextLayoutOptions, TextStyle};
use cranpose_ui_graphics::{Color, ImageSampling, Point};

use super::*;
use crate::{
    draw_pass::{PassSegment, PassTarget, SegmentLayout},
    geometry::SegmentTransform,
    glyph_run::{RunGlyphScratch, RunGlyphs},
    render::{
        text_glyph_cache::{
            CachedTextGlyphQuad, CachedTextGlyphRun, RunGlyphSource, RunToPlace,
            TextGlyphRunCacheKey, cached_text_glyph_quad,
        },
        text_resources::TextResources,
    },
    scene::DrawnText,
    scenes::{SceneBank, SceneView, test_layers::WrittenLayer},
};

// The bounds of a test run: its one glyph's mask holds coverage in every
// pixel.
fn run_bounds(run: &TestRun) -> GlyphRunBounds {
    let [glyph] = run.0;
    let at =
        |origin: i32, side: usize| origin + i32::try_from(side).expect("a test glyph is small");
    GlyphRunBounds {
        min: [glyph.x, glyph.y],
        max: [at(glyph.x, glyph.width), at(glyph.y, glyph.height)],
    }
}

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

fn test_quads() -> [CachedTextGlyphQuad; 1] {
    [CachedTextGlyphQuad {
        x: 0,
        y: 0,
        width: 2,
        height: 2,
        color: (1.0, 1.0, 1.0, 1.0),
        uv: ImageUvRect {
            min: [0.0, 0.0],
            max: [1.0, 1.0],
            sample_bounds: [0.0, 0.0, 1.0, 1.0],
        },
    }]
}

/// A one-glyph run drawn at `x`: a white 2×2 glyph over the atlas's
/// top-left corner.
type TestRun = ([AtlasGlyph; 1], [GlyphAtlasEntry; 1]);

fn test_run_at(x: i32, entry: GlyphAtlasEntry) -> TestRun {
    let key = GlyphMaskKey {
        font_hash: 0,
        glyph_id: 0,
        size_bits: 0,
        stroke_bits: 0,
        embolden_bits: 0,
        skew_bits: 0,
    };
    (
        [AtlasGlyph {
            key,
            x,
            y: 0,
            width: 2,
            height: 2,
            color: Color(1.0, 1.0, 1.0, 1.0),
        }],
        [entry],
    )
}

fn test_run(x: i32) -> TestRun {
    test_run_at(
        x,
        GlyphAtlasEntry {
            x: 1,
            y: 1,
            width: 2,
            height: 2,
        },
    )
}

fn run_glyphs(run: &TestRun) -> RunGlyphs {
    RunGlyphs::of(run.0.iter().copied(), &mut RunGlyphScratch::default())
        .expect("a test run has a compact form")
}

fn run_quads<'a>(
    renderer: &GpuRenderer,
    glyphs: &'a RunGlyphs,
    run: &'a TestRun,
) -> GlyphRunQuads<'a> {
    GlyphRunQuads {
        glyphs: RunGlyphSource::Cached(glyphs),
        entries: &run.1,
        texel: renderer.text.glyph_atlas.texel(),
        bounds: run_bounds(run),
    }
}

fn queue_glyph(renderer: &mut GpuRenderer, key: u64, x: f32, commands: &mut Vec<GlyphDrawCmd>) {
    queue_run(renderer, key, x, &test_run(0), commands);
}

/// Queues `run` drawn at `x` with the atlas the renderer holds now.
fn queue_run(
    renderer: &mut GpuRenderer,
    key: u64,
    x: f32,
    run: &TestRun,
    commands: &mut Vec<GlyphDrawCmd>,
) {
    let glyphs = run_glyphs(run);
    let quads = run_quads(renderer, &glyphs, run);
    let DrawParts {
        text, mut upload, ..
    } = renderer.draw_parts();
    assert!(text.emit_retained_text_glyph_run_if_ready(
        TextGlyphRunCacheKey(key),
        quads,
        (
            ViewportUniformParams {
                width: 8,
                height: 8,
                offset: [0.0, 0.0],
                transform: SegmentTransform::IDENTITY,
                origin: [0.0; 2],
                depth_base: 0.0,
                viewport: None,
            },
            PassDepth::Off,
            Rect {
                x,
                y: 0.0,
                width: 8.0,
                height: 8.0
            },
        ),
        (0, 0, 8, 8),
        commands,
        &mut upload,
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
    let mut graph = WgpuFrameGraph::new(None);
    graph.add_fallible_command_pass(None, &[], &[], |recorder| {
        renderer.stage_frame_uploads(recorder);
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
    WgpuFrameGraphExecutor::new()
        .execute_recorded_graph(&device, &queue, graph)
        .expect("draw queued glyphs");
    target
}

fn whiten_atlas(renderer: &mut GpuRenderer) {
    let run = test_run(0);
    let mask = GlyphMask {
        alpha: Arc::from([255u8; 4]),
        width: 2,
        height: 2,
        left: 0,
        top: 0,
        ink: GlyphInk {
            left: 0,
            top: 0,
            right: 2,
            bottom: 2,
        },
    };
    let entry = renderer
        .text
        .glyph_atlas
        .upload_glyph((&run.0[0], &mask), &mut renderer.frame_stats)
        .expect("upload 2x2 white glyph mask");
    assert_eq!(
        (entry.x, entry.y, entry.width, entry.height),
        (run.1[0].x, run.1[0].y, run.1[0].width, run.1[0].height),
        "first glyph lands at padding origin"
    );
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
    let moved = test_run(4);
    let glyphs = run_glyphs(&moved);
    let quads = run_quads(&renderer, &glyphs, &moved);
    assert!(renderer.text.ensure_retained_text_glyph_run(
        TextGlyphRunCacheKey(2),
        quads,
        &renderer.device
    ));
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
        viewport(SegmentTransform::IDENTITY),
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
    let identity = viewport(SegmentTransform::IDENTITY);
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
        TextResources::retained_glyph_viewport(viewport(SegmentTransform::IDENTITY), raster);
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
            sampling_under(sampling, SegmentTransform::IDENTITY),
            sampling
        );
        assert_eq!(
            sampling_under(sampling, quarter_turn()),
            ImageSampling::Linear
        );
    }
}

#[test]
fn a_glyph_run_no_frame_draws_leaves_the_cpu_cache() {
    let (_lock, mut renderer) = test_renderer();
    let run = |renderer: &GpuRenderer| CachedTextGlyphRun {
        glyphs: RunGlyphs::of(std::iter::empty(), &mut RunGlyphScratch::default())
            .expect("an empty run has a compact form"),
        bounds: GlyphRunBounds::from(RunInk::EMPTY),
        atlas_entries: None,
        atlas_generation: 0,
        last_frame: Cell::new(renderer.text.glyph_run_frame),
    };
    let idle = run(&renderer);
    renderer
        .text
        .glyph_run_cache
        .put(TextGlyphRunCacheKey(1), idle);
    let drawn = run(&renderer);
    renderer
        .text
        .glyph_run_cache
        .put(TextGlyphRunCacheKey(2), drawn);
    for _ in 0..TEXT_GLYPH_RUN_IDLE_FRAMES {
        renderer.text.begin_text_glyph_run_frame();
        let frame = renderer.text.glyph_run_frame;
        if let Some(drawn) = renderer.text.glyph_run_cache.get(&TextGlyphRunCacheKey(2)) {
            drawn.last_frame.set(frame);
        }
    }
    assert!(
        renderer
            .text
            .glyph_run_cache
            .peek(&TextGlyphRunCacheKey(1))
            .is_some()
    );
    renderer.text.begin_text_glyph_run_frame();
    assert!(
        renderer
            .text
            .glyph_run_cache
            .peek(&TextGlyphRunCacheKey(1))
            .is_none(),
        "a run no frame drew leaves after its idle frames"
    );
    assert!(
        renderer
            .text
            .glyph_run_cache
            .peek(&TextGlyphRunCacheKey(2))
            .is_some(),
        "a run drawn every frame stays"
    );
}

#[test]
fn a_retained_run_no_frame_draws_gives_its_quads_back() {
    let (_lock, mut renderer) = test_renderer();
    let run = test_run(0);
    let glyphs = run_glyphs(&run);
    let quads = run_quads(&renderer, &glyphs, &run);
    assert!(renderer.text.ensure_retained_text_glyph_run(
        TextGlyphRunCacheKey(1),
        quads,
        &renderer.device
    ));
    assert!(renderer.text.ensure_retained_text_glyph_run(
        TextGlyphRunCacheKey(2),
        quads,
        &renderer.device
    ));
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
        .bind_group(SegmentTransform::IDENTITY);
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
            GlyphDrawStep::Retained { .. } => (None, draw.scissor),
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
    let mut graph = WgpuFrameGraph::new(None);
    graph.add_fallible_command_pass(None, &[], &[], |recorder| {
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
    WgpuFrameGraphExecutor::new()
        .execute_recorded_graph(&device, &queue, graph)
        .expect("draw the scene");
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
fn a_glyph_quad_becomes_one_instance_at_its_raster_origin() {
    let [quad] = test_quads();
    let origin = Rect {
        x: 3.0,
        y: 5.0,
        width: 8.0,
        height: 8.0,
    };
    assert_eq!(
        cached_text_glyph_instance(origin, &quad),
        Some(GlyphInstance {
            rect: [3.0, 5.0, 5.0, 7.0],
            uv: [0.0, 0.0, 1.0, 1.0],
            uv_bounds: [0.0, 0.0, 1.0, 1.0],
            color: [1.0, 1.0, 1.0, 1.0],
        })
    );
    let clear = CachedTextGlyphQuad {
        color: (1.0, 1.0, 1.0, 0.0),
        ..quad
    };
    assert_eq!(cached_text_glyph_instance(origin, &clear), None);
}

#[test]
fn shared_glyphs_inside_their_scissor_draw_unclipped_within_their_bounds() {
    let [quad] = test_quads();
    let glyphs = [
        Rect {
            x: 1.0,
            y: 1.0,
            width: 0.0,
            height: 0.0,
        },
        Rect {
            x: 4.5,
            y: 2.0,
            width: 0.0,
            height: 0.0,
        },
    ]
    .map(|origin| cached_text_glyph_instance(origin, &quad).expect("a drawn quad"));
    let extent = glyphs.iter().fold(GlyphExtent::EMPTY, |mut extent, glyph| {
        extent.add(glyph.rect);
        extent
    });
    let identity = ViewportUniformParams {
        offset: [0.0, 0.0],
        ..viewport(SegmentTransform::IDENTITY)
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

#[test]
fn a_runs_quads_are_derived_from_its_glyphs_and_atlas_entries() {
    let (_lock, renderer) = test_renderer();
    let (mut glyphs, mut entries) = test_run(3);
    glyphs[0].color = Color(2.0, 0.5, -1.0, 1.0);
    entries[0] = GlyphAtlasEntry {
        x: 6,
        y: 10,
        width: 4,
        height: 8,
    };
    let run = (glyphs, entries);
    let glyphs = run_glyphs(&run);
    let quads = run_quads(&renderer, &glyphs, &run);
    let texel = renderer.text.glyph_atlas.texel();

    let derived: Vec<_> = quads.iter().collect();

    assert_eq!(quads.len(), 1);
    let [quad] = derived.as_slice() else {
        panic!("one glyph derives one quad");
    };
    let first = glyphs.boxes().next().expect("one glyph");
    let expected = cached_text_glyph_quad(&first, run.1[0], texel);
    assert_eq!((quad.x, quad.y, quad.width, quad.height), (3, 0, 2, 2));
    assert_eq!(quad.color, (1.0, 0.5, 0.0, 1.0), "colour is clamped");
    assert_eq!(quad.uv.min, expected.uv.min);
    assert_eq!(quad.uv.max, expected.uv.max);
    assert_eq!(quad.uv.sample_bounds, expected.uv.sample_bounds);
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

// The filled square of the embedded font at `size` pixels per em, its mask
// in the renderer's mask cache.
fn square_glyph(renderer: &mut GpuRenderer, size: f32) -> AtlasGlyph {
    let typeface = default_typeface().expect("the embedded font");
    let glyph = typeface.glyph('\u{25A0}').expect("a filled square");
    let raster = GlyphRaster::default();
    let mask = renderer
        .text
        .glyph_mask_cache
        .mask(&typeface, glyph, size, raster)
        .expect("a square draws a mask");
    AtlasGlyph {
        key: GlyphMaskKey::of(&typeface, glyph, size, raster),
        x: 0,
        y: 0,
        width: mask.width,
        height: mask.height,
        color: Color(1.0, 1.0, 1.0, 1.0),
    }
}

#[test]
fn a_glyph_placed_before_the_atlas_fills_reaches_the_atlas_its_draws_bind() {
    let (_lock, mut renderer) = test_renderer();
    let square = square_glyph(&mut renderer, 40.0);
    let DrawParts {
        text, mut upload, ..
    } = renderer.draw_parts();
    let typefaces = [default_typeface().expect("the embedded font")];
    let squares = RunToPlace {
        key: TextGlyphRunCacheKey(0),
        typefaces: &typefaces,
    };
    let placed = text
        .glyph_atlas_entry_for(&square, squares, &mut upload)
        .expect("the glyph fits");
    let mut run = test_run(0);
    // Two texels from the middle of the square, which its mask fills.
    let half = |length: usize| u16::try_from(length / 2).expect("a small glyph");
    run.1 = [GlyphAtlasEntry {
        x: placed.x + half(square.width),
        y: placed.y + half(square.height),
        width: 2,
        height: 2,
    }];
    let mut commands = Vec::new();
    queue_run(&mut renderer, 1, 0.0, &run, &mut commands);
    let side = renderer.text.glyph_atlas.size() as f32;
    let huge = square_glyph(&mut renderer, side * 2.0);
    let DrawParts {
        text, mut upload, ..
    } = renderer.draw_parts();
    assert!(
        text.glyph_atlas_entry_for(&huge, squares, &mut upload)
            .is_none(),
        "a glyph larger than the atlas fills it"
    );
    let target = draw_queued(&mut renderer, &mut commands);
    assert_white_columns(
        &renderer,
        &target,
        |x| x < 2,
        "the glyph placed before the atlas filled",
    );
}
