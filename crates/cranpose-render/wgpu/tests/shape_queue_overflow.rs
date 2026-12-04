use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_render_common::Renderer;
use cranpose_ui::{
    BlendMode, Brush, Canvas, Color, CornerRadii, DrawStyle, Modifier, Path, Point, Rect, Size,
    Stroke,
    widgets::{Box, BoxSpec},
};

use crate::support;

const WIDTH: u32 = 440;
const HEIGHT: u32 = 440;
const CELL: f32 = 20.0;
const COLUMNS: usize = 18;

fn cell_brush(kind: usize) -> Brush {
    match kind {
        0 => Brush::solid(Color(0.85, 0.22, 0.18, 1.0)),
        1 => Brush::linear_gradient_range(
            vec![Color(0.12, 0.48, 0.92, 1.0), Color(0.95, 0.72, 0.16, 1.0)],
            Point::new(0.0, 0.0),
            Point::new(CELL, CELL),
        ),
        2 => Brush::radial_gradient(
            vec![Color(0.18, 0.78, 0.42, 1.0), Color(0.12, 0.24, 0.62, 1.0)],
            Point::new(CELL * 0.5, CELL * 0.5),
            CELL * 0.6,
        ),
        _ => Brush::sweep_gradient(
            vec![
                Color(0.92, 0.30, 0.52, 1.0),
                Color(0.24, 0.80, 0.74, 1.0),
                Color(0.92, 0.30, 0.52, 1.0),
            ],
            Point::new(CELL * 0.5, CELL * 0.5),
        ),
    }
}

fn draw_shape_kind(
    scope: &mut dyn cranpose_ui::DrawScope,
    shape_kind: usize,
    brush: Brush,
    blend: BlendMode,
) {
    let inset = Rect {
        x: 2.0,
        y: 2.0,
        width: CELL - 4.0,
        height: CELL - 4.0,
    };
    match shape_kind {
        0 => scope.draw_rect_at_blend(inset, brush, blend),
        1 => scope.draw_rect_at_stroked_blend(inset, brush, Stroke::new(2.0), blend),
        2 => scope.draw_line(
            brush,
            Point::new(2.0, 3.0),
            Point::new(CELL - 2.0, CELL - 3.0),
            Stroke::new(2.5),
        ),
        3 => {
            let mut path = Path::new();
            path.move_to(Point::new(CELL * 0.5, 2.0));
            path.line_to(Point::new(CELL - 2.0, CELL - 3.0));
            path.line_to(Point::new(2.0, CELL - 3.0));
            path.close();
            scope.draw_path(&path, brush, DrawStyle::Fill);
        }
        _ => scope.draw_round_rect_stroked_blend(
            brush,
            CornerRadii::uniform(5.0),
            Stroke::new(2.0),
            blend,
        ),
    }
}

fn many_shapes_scene() {
    Box(
        Modifier::empty()
            .size_points(WIDTH as f32, HEIGHT as f32)
            .background(Color(0.08, 0.09, 0.12, 1.0)),
        BoxSpec::default(),
        || {
            let mut index = 0usize;
            for shape_kind in 0..5 {
                for brush_kind in 0..4 {
                    for clip_kind in 0..3 {
                        for (rotated, blend) in [
                            (false, BlendMode::SrcOver),
                            (true, BlendMode::SrcOver),
                            (false, BlendMode::Src),
                            (true, BlendMode::Src),
                            (false, BlendMode::DstOut),
                        ] {
                            let col = (index % COLUMNS) as f32;
                            let row = (index / COLUMNS) as f32;
                            let x = 4.0 + col * (CELL + 2.0);
                            let y = 4.0 + row * (CELL + 2.0);
                            index += 1;
                            let mut modifier =
                                Modifier::empty().offset(x, y).size(Size::new(CELL, CELL));
                            modifier = match clip_kind {
                                1 => modifier.clip_to_bounds(),
                                2 => modifier.rounded_corners(6.0),
                                _ => modifier,
                            };
                            if rotated {
                                modifier = modifier.rotate(18.0);
                            }
                            Canvas(modifier, move |scope| {
                                draw_shape_kind(scope, shape_kind, cell_brush(brush_kind), blend);
                            });
                        }
                    }
                }
            }
        },
    );
}

fn build_shell(
    renderer: cranpose_render_wgpu::WgpuRenderer,
) -> AppShell<cranpose_render_wgpu::WgpuRenderer> {
    let mut shell = AppShell::new(
        renderer,
        location_key(file!(), line!(), column!()),
        many_shapes_scene,
    );
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.set_buffer_size(WIDTH, HEIGHT);
    shell
}

// Overflowing the bounded 64-job compiler queue with more than 64 distinct
// shape pipeline variants must clear dropped jobs' queued flags so every shape
// is re-queued, compiles, and lands byte-identical to synchronous rendering.
#[test]
fn overflowing_shape_compile_queue_still_readies_every_shape() {
    let (_sync_lock, sync_renderer) = support::headless_renderer_parts().expect("GPU required");
    let mut sync_shell = build_shell(sync_renderer);
    sync_shell.update();
    let reference = sync_shell
        .renderer()
        .capture_frame(WIDTH, HEIGHT)
        .expect("synchronous reference");
    assert!(
        support::distinct_colors(&reference.pixels) > 20,
        "test scene must render distinct visible shapes"
    );
    drop(sync_shell);
    drop(_sync_lock);

    let (_lock, renderer) =
        support::headless_renderer_parts_compiling_in_background().expect("GPU required");
    let mut shell = build_shell(renderer);
    let before_off = cranpose_render_wgpu::pipelines_created_off_frame();
    shell.update();

    let deadline = web_time::Instant::now() + std::time::Duration::from_secs(30);
    let final_frame = loop {
        let frame = shell
            .renderer()
            .capture_frame(WIDTH, HEIGHT)
            .expect("background frame");
        let stats = shell.renderer().last_frame_stats().expect("frame stats");
        if stats.placeholder_draws == 0
            && stats.shape_pipeline_fallback_draws == 0
            && !shell.renderer().awaits_pipelines()
            && !shell.renderer().needs_frame_warmup()
        {
            break frame;
        }
        assert!(
            web_time::Instant::now() < deadline,
            "shapes stayed stuck on fallback after queue overflow (placeholders={}, fallbacks={}, created_off={})",
            stats.placeholder_draws,
            stats.shape_pipeline_fallback_draws,
            cranpose_render_wgpu::pipelines_created_off_frame() - before_off,
        );
        std::thread::yield_now();
        shell.update();
    };

    let created_off = cranpose_render_wgpu::pipelines_created_off_frame() - before_off;
    assert!(
        created_off > 64,
        "test must overflow the 64-job queue, created only {created_off} off-frame pipelines"
    );
    support::assert_same_bytes(
        "overflowed shapes vs synchronous reference",
        WIDTH,
        &final_frame.pixels,
        &reference.pixels,
    );
}
