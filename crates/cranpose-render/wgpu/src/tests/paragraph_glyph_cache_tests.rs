use cranpose_core::NodeId;
use cranpose_ui::text::{ParagraphStyle, SpanStyle, TextAlign, TextMotion, TextStyle, TextUnit};
use cranpose_ui_graphics::Color;

use super::{super::*, styled_text_draw as paragraph_draw};
use crate::{
    draw_pass::{PassSegment, PassTarget, SegmentLayout},
    frame_graph::WgpuFrameGraphExecutor,
    geometry::SegmentTransform,
    render::text_glyph_cache::TextGlyphRunCacheKey,
    scenes::test_layers::WrittenLayer,
};

const TARGET_W: u32 = 320;
const TARGET_H: u32 = 448;

struct ParagraphHarness {
    cached: GpuRenderer,
    plain_ref: GpuRenderer,
}

impl ParagraphHarness {
    fn new() -> (std::sync::MutexGuard<'static, ()>, Self) {
        let (lock, device, queue) = crate::frame_graph::upload_test_device();
        let device = Arc::new(device);
        let queue = Arc::new(queue);
        let cached = make_renderer(&device, &queue, 0);
        let plain_ref = make_renderer(&device, &queue, 1);
        (lock, Self { cached, plain_ref })
    }

    fn assert_matches_plain(&mut self, draw: &TextDraw, label: &str) {
        let expected = render_plain_uncached_pixels(&mut self.plain_ref, draw);
        let actual = render_paragraph_pixels(&mut self.cached, draw);
        assert_eq!(
            actual, expected,
            "{label}: cached pixels must match plain uncached pixels"
        );
    }

    fn warm_twelve_lines(
        &mut self,
        node: NodeId,
        rect: Rect,
        style: &TextStyle,
    ) -> (String, usize) {
        let text_v1 = make_lines(12, None);
        let draw_v1 = paragraph_draw(node, &text_v1, rect, Color::WHITE, style.clone(), None);
        let full_quads = draw_v1.layout.glyph_count();
        assert!(
            full_quads >= 256,
            "test paragraph must exceed retained quad threshold"
        );
        self.assert_matches_plain(&draw_v1, "frame 1 cold paragraph");

        let text_v2 = make_lines(12, Some((5, "line 05 alpha FIRST gamma delta")));
        let draw_v2 = paragraph_draw(node, &text_v2, rect, Color::WHITE, style.clone(), None);
        self.assert_matches_plain(&draw_v2, "frame 2 retained band build");
        (text_v2, full_quads)
    }
}

fn make_renderer(device: &Arc<wgpu::Device>, queue: &Arc<wgpu::Queue>, epoch: u64) -> GpuRenderer {
    let backend = device.adapter_info().backend;
    let device_errors = DeviceErrorSentry::watching(device, None);
    let mut renderer = GpuRenderer::new(crate::gpu_target::GpuRendererInit {
        target: crate::GpuTarget {
            device: Arc::clone(device),
            queue: Arc::clone(queue),
            surface_format: wgpu::TextureFormat::Rgba8Unorm,
            adapter_backend: backend,
            adapter_downlevel: wgpu::DownlevelFlags::empty(),
        },
        atlas_viewport: crate::gpu_target::AtlasViewportConfig::default(),
        font_hinting: cranpose_text::FontHinting::None,
        renderer_epoch: epoch,
        pipeline_compilation: crate::PipelineCompilation::Inline,
        #[cfg(not(target_arch = "wasm32"))]
        startup_workers: crate::gpu_target::StartupWorkers::StartNow,
        device_errors,
        #[cfg(not(target_arch = "wasm32"))]
        shared_images: None,
    });
    renderer.text.glyph_atlas.prepare();
    renderer
}

fn default_rect() -> Rect {
    Rect {
        x: 8.0,
        y: 8.0,
        width: 300.0,
        height: 432.0,
    }
}

fn paragraph_style(align: TextAlign, line_height: Option<f32>) -> TextStyle {
    TextStyle {
        span_style: SpanStyle {
            font_size: TextUnit::Sp(12.0),
            ..Default::default()
        },
        paragraph_style: ParagraphStyle {
            text_align: align,
            line_height: line_height.map_or(TextUnit::Unspecified, TextUnit::Sp),
            text_motion: Some(TextMotion::Static),
            ..Default::default()
        },
    }
}

fn make_lines(count: usize, edit: Option<(usize, &str)>) -> String {
    (0..count)
        .map(|i| match edit {
            Some((target, replacement)) if i == target => replacement.to_string(),
            _ => format!("line {i:02} alpha beta gamma delta"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_scene_pixels(renderer: &mut GpuRenderer, scene: &WrittenLayer) -> (Vec<u8>, u64, u64) {
    let target = crate::offscreen::create_2d_texture(
        &renderer.device,
        renderer.pipelines.composition_format,
        TARGET_W,
        TARGET_H,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        Some("Paragraph glyph cache test"),
    );
    let view = target.create_view(&Default::default());
    renderer.viewport_uniforms.begin_frame();
    renderer.run_store.begin_frame(false);
    renderer.text.begin_text_glyph_run_frame();
    renderer.frame_stats.reset();
    let segments = [PassSegment::plain(scene.view(), [0.0, 0.0], 1.0)];
    let (device, queue) = (Arc::clone(&renderer.device), Arc::clone(&renderer.queue));
    let mut pass_scratch = crate::draw_pass::PassScratch::default();
    let mut executor = WgpuFrameGraphExecutor::new();
    let execution = executor
        .execute_single_recorded_pass(&device, &queue, None, |recorder| {
            renderer.encode_pass(
                (recorder, &mut pass_scratch),
                PassTarget {
                    view: &view,
                    width: TARGET_W,
                    height: TARGET_H,
                },
                (&segments, SegmentLayout::Stacked),
                wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                "Paragraph glyph cache test",
            )?;
            renderer.stage_frame_uploads(recorder);
            renderer.viewport_uniforms.uploads.finish_frame();
            renderer.run_store.finish_frame();
            Ok(())
        })
        .expect("encode paragraph frame");
    let staged_uploads = renderer.frame_stats.snapshot().upload_bytes;
    renderer.frame_stats.record_command_stats(execution.stats);
    let total_uploads = execution.stats.upload_bytes;
    let pixels = crate::frame_graph::read_test_texture(&renderer.device, &renderer.queue, &target);
    assert_eq!(
        renderer.device_error_count(),
        0,
        "GPU paragraph render must report zero device errors"
    );
    (pixels, total_uploads, staged_uploads)
}

fn render_paragraph_pixels(renderer: &mut GpuRenderer, draw: &TextDraw) -> Vec<u8> {
    let scene = WrittenLayer::of(|scene| scene.push_text(draw.clone()));
    render_scene_pixels(renderer, &scene).0
}

// Renders `draw` through the plain uncached shared-quad path: `usize::MAX`
// bypasses both `TextItemCache` and `ParagraphGlyphCache`, and clearing the
// retained run cache guarantees no whole-run retention intercepts it.
fn render_plain_uncached_pixels(renderer: &mut GpuRenderer, draw: &TextDraw) -> Vec<u8> {
    let mut plain = draw.clone();
    plain.node_id = NodeId(usize::MAX);
    renderer.text.glyph_gpu_run_cache.clear();
    render_paragraph_pixels(renderer, &plain)
}

fn collect_glyph_counts(renderer: &mut GpuRenderer, draw: &TextDraw, rect: Rect) -> (usize, usize) {
    renderer.text.begin_text_glyph_run_frame();
    let vp = ViewportUniformParams {
        width: TARGET_W,
        height: TARGET_H,
        offset: [0.0, 0.0],
        transform: SegmentTransform::Identity,
        origin: [0.0; 2],
        depth_base: 0.0,
        viewport: None,
    };
    let mut instances = GlyphInstances::default();
    let mut cmds = Vec::new();
    let mut parts = renderer.draw_parts();
    let mut sink = GlyphCmdSink::new(&mut cmds);
    assert!(
        parts.text.append_text_glyph_draws(
            (draw, (rect, 1.0)),
            (&vp, PassDepth::Off),
            1.0,
            &mut instances,
            &mut sink,
            &mut parts.upload,
        ),
        "changing paragraph draws through the glyph atlas"
    );
    let retained_cmds = GlyphDraws::new(&cmds)
        .filter(|step| matches!(step.step, GlyphDrawStep::Retained(_)))
        .count();
    (instances.plain.len(), retained_cmds)
}

#[test]
fn middle_edit_and_line_insertion_reuse_retained_lines_and_match_plain_pixels() {
    let (_lock, mut h) = ParagraphHarness::new();
    let rect = default_rect();
    let style = paragraph_style(TextAlign::Start, Some(16.0));
    let node = NodeId(42);
    let (text_v2, full_quads) = h.warm_twelve_lines(node, rect, &style);

    let text_v3 = make_lines(12, Some((5, "line 05 alpha SECOND gamma delta")));
    let draw_v3 = paragraph_draw(node, &text_v3, rect, Color::WHITE, style.clone(), None);
    h.assert_matches_plain(&draw_v3, "middle edit");

    let text_v3b = make_lines(12, Some((5, "line 05 alpha THIRD gamma delta")));
    let draw_v3b = paragraph_draw(node, &text_v3b, rect, Color::WHITE, style.clone(), None);
    let (shared_v3, retained_v3) = collect_glyph_counts(&mut h.cached, &draw_v3b, rect);
    assert!(
        retained_v3 >= 2,
        "middle edit must reuse prefix and suffix retained slices (got {retained_v3})"
    );
    assert!(
        shared_v3 > 0 && shared_v3 * 5 < full_quads,
        "middle edit must emit only the changed line (shared={shared_v3}, full={full_quads})"
    );
    h.assert_matches_plain(&draw_v3, "stabilized paragraph promotion");

    let mut inserted: Vec<String> = text_v2.lines().map(str::to_string).collect();
    inserted.insert(4, "inserted middle line extra words".to_string());
    let draw_v4 = paragraph_draw(
        node,
        &inserted.join("\n"),
        rect,
        Color::WHITE,
        style.clone(),
        None,
    );
    h.assert_matches_plain(&draw_v4, "shifted suffix line insertion");

    let mut inserted_b: Vec<String> = text_v2.lines().map(str::to_string).collect();
    inserted_b.insert(4, "inserted middle line second text".to_string());
    let draw_v4b = paragraph_draw(
        node,
        &inserted_b.join("\n"),
        rect,
        Color::WHITE,
        style,
        None,
    );
    let (shared_v4, retained_v4) = collect_glyph_counts(&mut h.cached, &draw_v4b, rect);
    assert!(
        retained_v4 >= 2,
        "line insertion must reuse prefix and shifted suffix (got {retained_v4})"
    );
    assert!(
        shared_v4 > 0 && shared_v4 * 5 < full_quads,
        "line insertion must emit only the inserted line (shared={shared_v4}, full={full_quads})"
    );
}

#[test]
fn streaming_growth_rebuilds_and_reuses_prefix_matching_plain_pixels() {
    let (_lock, mut h) = ParagraphHarness::new();
    let rect = default_rect();
    let style = paragraph_style(TextAlign::Start, Some(16.0));
    let node = NodeId(44);
    let (mut streamed, _) = h.warm_twelve_lines(node, rect, &style);

    // One matching edit marks the retained entry active before streaming past 2x.
    let active = format!("{streamed} tick");
    let draw_active = paragraph_draw(node, &active, rect, Color::WHITE, style.clone(), None);
    h.assert_matches_plain(&draw_active, "streaming match before growth");

    for extra in 12..25 {
        streamed.push_str(&format!("\nstream line {extra:02} payload tokens here now"));
    }
    let draw_grown = paragraph_draw(node, &streamed, rect, Color::WHITE, style.clone(), None);
    h.assert_matches_plain(&draw_grown, "streaming growth rebuild");

    let next_a = format!("{streamed} more");
    let draw_a = paragraph_draw(node, &next_a, rect, Color::WHITE, style.clone(), None);
    h.assert_matches_plain(&draw_a, "streaming append after growth");

    let next_b = format!("{streamed} next");
    let draw_b = paragraph_draw(node, &next_b, rect, Color::WHITE, style, None);
    let (shared, retained) = collect_glyph_counts(&mut h.cached, &draw_b, rect);
    assert_eq!(
        retained, 1,
        "streaming append must reuse retained prefix in one draw (got {retained})"
    );
    assert!(
        shared > 0 && shared * 8 < draw_b.layout.glyph_count(),
        "streaming append must emit only the active final line (shared={shared})"
    );
}

#[test]
fn clipped_offscreen_and_visible_edits_cull_and_match_plain_pixels() {
    let (_lock, mut h) = ParagraphHarness::new();
    let rect = default_rect();
    let style = paragraph_style(TextAlign::Start, Some(16.0));
    let node = NodeId(45);
    h.warm_twelve_lines(node, rect, &style);

    let top_clip = Some(Rect {
        x: 0.0,
        y: 0.0,
        width: 320.0,
        height: 60.0,
    });
    let off_a = make_lines(12, Some((10, "line 10 OFFSCREEN EDIT gamma delta")));
    let draw_off_a = paragraph_draw(node, &off_a, rect, Color::WHITE, style.clone(), top_clip);
    h.assert_matches_plain(&draw_off_a, "clipped offscreen edit");

    let off_b = make_lines(12, Some((10, "line 10 OFFSCREEN TWO gamma delta")));
    let draw_off_b = paragraph_draw(node, &off_b, rect, Color::WHITE, style.clone(), top_clip);
    let (shared_off, retained_off) = collect_glyph_counts(&mut h.cached, &draw_off_b, rect);
    assert_eq!(
        shared_off, 0,
        "offscreen changed line under clip must emit zero shared quads"
    );
    assert!(
        retained_off >= 1,
        "visible clipped prefix must still draw from retained slice"
    );

    let vis = make_lines(12, Some((1, "line 01 VISIBLE EDIT gamma delta")));
    let draw_vis = paragraph_draw(node, &vis, rect, Color::WHITE, style, top_clip);
    h.assert_matches_plain(&draw_vis, "clipped visible edit");
}

#[test]
fn color_change_atlas_reset_and_justified_expansion_invalidate_and_match_plain_pixels() {
    let (_lock, mut h) = ParagraphHarness::new();
    let rect = default_rect();
    let style = paragraph_style(TextAlign::Start, Some(16.0));
    let node = NodeId(46);
    h.warm_twelve_lines(node, rect, &style);

    let text_edit = make_lines(12, Some((5, "line 05 alpha COLORED gamma delta")));
    let draw_colored = paragraph_draw(
        node,
        &text_edit,
        rect,
        Color(0.2, 0.9, 0.4, 1.0),
        style.clone(),
        None,
    );
    h.assert_matches_plain(&draw_colored, "color change invalidation");
    {
        let DrawParts {
            text, mut upload, ..
        } = h.cached.draw_parts();
        assert!(
            text.empty_full_atlas(TextGlyphRunCacheKey(77), &mut false, &mut upload),
            "atlas reset clears cached paragraph entries"
        );
    }
    let text_reset = make_lines(12, Some((5, "line 05 alpha RESET gamma delta")));
    let draw_reset = paragraph_draw(node, &text_reset, rect, Color::WHITE, style, None);
    h.assert_matches_plain(&draw_reset, "post-atlas-reset redraw");

    let justify_style = paragraph_style(TextAlign::Justify, Some(16.0));
    let j_node = NodeId(47);
    let j1 = "word ".repeat(60);
    let j2 = format!("{j1}extra");
    let j3 = format!("{j1}extra more words to wrap onto a new final line here");
    for (label, text) in [("j1", &j1), ("j2", &j2), ("j3", &j3)] {
        let draw = paragraph_draw(
            j_node,
            text,
            rect,
            Color::WHITE,
            justify_style.clone(),
            None,
        );
        h.assert_matches_plain(&draw, &format!("justified paragraph {label}"));
    }
}

fn assert_cools_down_to_shared(h: &mut ParagraphHarness, label: &str, step: u32, draw: TextDraw) {
    let scene = WrittenLayer::of(|s| s.push_text(draw.clone()));
    let mut plain_draw = draw;
    plain_draw.node_id = NodeId(usize::MAX);
    let plain_scene = WrittenLayer::of(|s| s.push_text(plain_draw));
    h.plain_ref.text.glyph_gpu_run_cache.clear();
    let (expected_px, expected_total, expected_staged) =
        render_scene_pixels(&mut h.plain_ref, &plain_scene);
    let (actual_px, actual_total, actual_staged) = render_scene_pixels(&mut h.cached, &scene);
    assert_eq!(
        actual_px, expected_px,
        "{label} frame {step} pixels match plain"
    );
    if step >= 3 {
        assert_eq!(
            actual_total, expected_total,
            "{label} frame {step} cools down to plain shared total upload bytes"
        );
        assert_eq!(
            actual_staged, expected_staged,
            "{label} frame {step} performs zero retained arena uploads"
        );
    }
}

#[test]
fn animating_color_and_width_fall_back_to_shared_uploads_and_match_plain_pixels() {
    let (_lock, mut h) = ParagraphHarness::new();
    let rect = default_rect();
    let style = paragraph_style(TextAlign::Start, Some(16.0));

    // A paragraph whose color changes every frame never matches its retained
    // entry, drops it on mismatch, and cools down onto the plain shared path
    // with the exact same GPU uploads and pixels as plain rendering.
    let color_node = NodeId(60);
    let body = make_lines(12, None);
    for step in 0..8u32 {
        let shade = 0.2 + (step as f32) * 0.1;
        let color = Color(shade, 1.0 - shade * 0.5, 0.5, 1.0);
        let draw = paragraph_draw(color_node, &body, rect, color, style.clone(), None);
        assert_cools_down_to_shared(&mut h, "animating color", step, draw);
    }
    let color_after = paragraph_draw(
        color_node,
        &body,
        rect,
        Color(0.95, 0.35, 0.5, 1.0),
        style.clone(),
        None,
    );
    let (shared_c, retained_c) = collect_glyph_counts(&mut h.cached, &color_after, rect);
    assert_eq!(
        retained_c, 0,
        "cooled-down animating color paragraph must emit zero retained draws"
    );
    assert!(
        shared_c >= 256,
        "cooled-down animating color paragraph must draw on plain shared quads"
    );

    // A paragraph whose wrap width changes every frame breaks all its lines
    // each frame, drops its unmatched entry, and cools down onto shared quads.
    let width_node = NodeId(61);
    let prose = "alpha beta gamma delta epsilon zeta ".repeat(14);
    for step in 0..8u32 {
        let width_rect = Rect {
            width: 120.0 + (step as f32) * 35.0,
            ..rect
        };
        let draw = paragraph_draw(
            width_node,
            &prose,
            width_rect,
            Color::WHITE,
            style.clone(),
            None,
        );
        assert_cools_down_to_shared(&mut h, "animating width", step, draw);
    }
    let width_after_rect = Rect {
        width: 145.0,
        ..rect
    };
    let width_after = paragraph_draw(
        width_node,
        &prose,
        width_after_rect,
        Color::WHITE,
        style.clone(),
        None,
    );
    let (shared_w, retained_w) =
        collect_glyph_counts(&mut h.cached, &width_after, width_after_rect);
    assert_eq!(
        retained_w, 0,
        "cooled-down animating width paragraph must emit zero retained draws"
    );
    assert!(
        shared_w >= 256,
        "cooled-down animating width paragraph must draw on plain shared quads"
    );

    // A paragraph admitted into a retained slot that then animates color
    // before ever matching drops its entry and cools down to plain shared quads.
    let late_node = NodeId(62);
    h.warm_twelve_lines(late_node, rect, &style);
    for step in 0..6u32 {
        let color = Color(0.15 + (step as f32) * 0.12, 0.5, 0.8, 1.0);
        let draw = paragraph_draw(late_node, &body, rect, color, style.clone(), None);
        assert_cools_down_to_shared(&mut h, "late animating color", step + 2, draw);
    }
    let late_after = paragraph_draw(
        late_node,
        &body,
        rect,
        Color(0.92, 0.5, 0.8, 1.0),
        style,
        None,
    );
    let (shared_l, retained_l) = collect_glyph_counts(&mut h.cached, &late_after, rect);
    assert_eq!(
        retained_l, 0,
        "dropped unmatched entry must stay cooled down on shared quads"
    );
    assert!(
        shared_l >= 256,
        "dropped unmatched entry must draw on plain shared quads"
    );
}

#[test]
fn more_than_eight_changing_paragraphs_fall_back_without_thrashing_slots() {
    let (_lock, mut h) = ParagraphHarness::new();
    let style = paragraph_style(TextAlign::Start, Some(14.0));
    let count = 10usize;
    let rect_for = |i: usize| Rect {
        x: 4.0,
        y: 4.0 + (i as f32) * 40.0,
        width: 300.0,
        height: 36.0,
    };

    for step in 0..6u32 {
        let mut draws: Vec<TextDraw> = (0..count)
            .map(|i| {
                let text = make_lines(12, Some((2, &format!("line 02 node {i} tick {step} word"))));
                paragraph_draw(
                    NodeId(70 + i),
                    &text,
                    rect_for(i),
                    Color::WHITE,
                    style.clone(),
                    None,
                )
            })
            .collect();
        assert!(
            draws[0].layout.glyph_count() >= 256,
            "each changing paragraph must exceed retained quad threshold"
        );
        if step % 2 == 1 {
            draws.reverse();
        }
        let cached_scene = WrittenLayer::of(|s| {
            for draw in &draws {
                s.push_text(draw.clone());
            }
        });
        let plain_scene = WrittenLayer::of(|s| {
            for draw in &draws {
                let mut plain = draw.clone();
                plain.node_id = NodeId(usize::MAX);
                s.push_text(plain);
            }
        });
        h.plain_ref.text.glyph_gpu_run_cache.clear();
        let (expected_px, expected_total, _) = render_scene_pixels(&mut h.plain_ref, &plain_scene);
        let (actual_px, actual_total, _) = render_scene_pixels(&mut h.cached, &cached_scene);
        assert_eq!(
            actual_px, expected_px,
            "10 changing paragraphs frame {step} pixels match plain"
        );
        if step >= 2 {
            // Slots 0..8 retain their 11 unchanged lines while 8..10 stay on
            // the shared path without evicting slots written in this or the
            // prior frame, keeping uploads under half the plain uncached cost.
            assert!(
                actual_total * 2 < expected_total,
                "frame {step}: 8 retained + 2 shared fallback ({actual_total} B) must stay under \
                 half of plain uncached ({expected_total} B) without slot thrashing"
            );
        }
    }
}
