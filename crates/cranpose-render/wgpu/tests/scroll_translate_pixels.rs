use std::{cell::RefCell, rc::Rc, sync::Arc};

use cranpose_app_shell::AppShell;
use cranpose_core::{location_key, remember};
use cranpose_foundation::lazy::{LazyItems, LazyListScope, LazyListState, rememberLazyListState};
use cranpose_ui::{
    Color, CompositingStrategy, GraphicsLayer, ImageBitmap, LinearArrangement, Modifier,
    RenderEffect, RuntimeShader, ScrollState, TextStyle, composable,
    widgets::{Box, BoxSpec, Column, ColumnSpec, LazyColumn, LazyColumnSpec, Spacer, Text},
};
use cranpose_ui_graphics::RUNTIME_SHADER_PRELUDE_WGSL;

use crate::support;

const FRAME_WIDTH: u32 = 320;
const FRAME_HEIGHT: u32 = 480;
const ROW_HEIGHT: f32 = 72.0;
const ROW_GAP: f32 = 10.0;

#[composable]
fn ColoredRow(index: usize) {
    let fill = match index % 4 {
        0 => Color(0.85, 0.25, 0.25, 1.0),
        1 => Color(0.20, 0.55, 0.90, 1.0),
        2 => Color(0.25, 0.75, 0.40, 1.0),
        _ => Color(0.90, 0.75, 0.20, 1.0),
    };
    Box(
        Modifier::empty()
            .fill_max_width()
            .height(ROW_HEIGHT)
            .background(fill),
        BoxSpec::new(),
        move || {
            Text(
                format!("row {index}"),
                Modifier::empty(),
                TextStyle::default(),
            );
        },
    );
}

struct Harness {
    shell: AppShell<cranpose_render_wgpu::WgpuRenderer>,
    list_state: Rc<RefCell<Option<LazyListState>>>,
}

impl Harness {
    fn new(renderer: cranpose_render_wgpu::WgpuRenderer) -> Self {
        let root_key = location_key(file!(), line!(), column!());
        let list_state: Rc<RefCell<Option<LazyListState>>> = Rc::new(RefCell::new(None));
        let list_state_for_app = Rc::clone(&list_state);
        let mut shell = AppShell::new(renderer, root_key, move || {
            let state = rememberLazyListState();
            *list_state_for_app.borrow_mut() = Some(state);
            Box(
                Modifier::empty()
                    .size_points(FRAME_WIDTH as f32, FRAME_HEIGHT as f32)
                    .background(Color(0.05, 0.06, 0.08, 1.0)),
                BoxSpec::new(),
                move || {
                    LazyColumn(
                        Modifier::empty().fill_max_size(),
                        state,
                        LazyColumnSpec::new()
                            .vertical_arrangement(LinearArrangement::SpacedBy(ROW_GAP)),
                        |scope| {
                            scope.items(LazyItems::new(40).key(|i: usize| i as u64), ColoredRow);
                        },
                    );
                },
            );
        });
        shell.set_viewport(FRAME_WIDTH as f32, FRAME_HEIGHT as f32);
        shell.set_buffer_size(FRAME_WIDTH, FRAME_HEIGHT);
        shell.update();
        Self { shell, list_state }
    }

    fn capture(&mut self) -> cranpose_render_wgpu::CapturedFrame {
        self.shell
            .renderer()
            .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
            .expect("frame capture should succeed")
    }

    fn scroll(&mut self, delta: f32) -> f32 {
        let state = self
            .list_state
            .borrow()
            .as_ref()
            .copied()
            .expect("list state captured");
        let consumed = self
            .shell
            .debug_enter_app_context(|| state.dispatch_scroll_delta(delta));
        self.shell.update();
        consumed
    }
}

fn blue_row_top(frame: &cranpose_render_wgpu::CapturedFrame, x: u32) -> Option<u32> {
    (0..frame.height).find(|&y| {
        let offset = ((y * frame.width + x) * 4) as usize;
        let (r, g, b) = (
            frame.pixels[offset],
            frame.pixels[offset + 1],
            frame.pixels[offset + 2],
        );
        b > 180 && g > 100 && g < 180 && r < 100
    })
}

#[test]
fn a_scrolled_frame_moves_its_pixels_by_the_consumed_delta() {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let mut harness = Harness::new(renderer);

    harness.scroll(-1.0);
    let before = harness.capture();
    let before_top = blue_row_top(&before, FRAME_WIDTH / 2)
        .expect("the second (blue) row must be visible before the scroll");

    let consumed = harness.scroll(-30.0);
    assert!(
        consumed.abs() > 20.0,
        "the scroll must consume most of the delta, consumed={consumed}"
    );
    let after = harness.capture();
    let after_top = blue_row_top(&after, FRAME_WIDTH / 2)
        .expect("the blue row must still be visible after the scroll");

    let moved = before_top as i64 - after_top as i64;
    let expected = consumed.abs().round() as i64;
    assert!(
        (moved - expected).abs() <= 1,
        "the presented pixels must move with the scroll: blue row top \
         {before_top} -> {after_top} (moved {moved}px, consumed {expected}px)"
    );
}

fn offscreen_shader_layer(source: &Arc<str>, uniform: Option<f32>) -> GraphicsLayer {
    let mut shader = RuntimeShader::from_shared_source(Arc::clone(source));
    if let Some(value) = uniform {
        shader.set_float4(0, value, 0.0, 0.0, 0.0);
    }
    GraphicsLayer {
        render_effect: Some(RenderEffect::runtime_shader(shader)),
        compositing_strategy: CompositingStrategy::Offscreen,
        ..GraphicsLayer::default()
    }
}

fn nested_offscreen_shader_shell(
    renderer: cranpose_render_wgpu::WgpuRenderer,
    initial_scroll: f32,
) -> (
    AppShell<cranpose_render_wgpu::WgpuRenderer>,
    Rc<RefCell<Option<ScrollState>>>,
) {
    let bake_source: Arc<str> = Arc::from(format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             let sample = textureSample(input_texture, input_sampler, input.uv);
             return vec4<f32>(sample.rgb * vec3<f32>(0.9, 0.95, 1.0), sample.a);
         }}"
    ));
    let light_source: Arc<str> = Arc::from(format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             let sample = textureSample(input_texture, input_sampler, input.uv);
             let lift = 0.8 + 0.2 * clamp(u[0].x, 0.0, 1.0);
             return vec4<f32>(sample.rgb * lift, sample.a);
         }}"
    ));
    let scroll_cell: Rc<RefCell<Option<ScrollState>>> = Rc::new(RefCell::new(None));
    let scroll_for_app = Rc::clone(&scroll_cell);
    let root_key = location_key(file!(), line!(), column!());
    let mut shell = AppShell::new(renderer, root_key, move || {
        let scroll = remember(|| ScrollState::new(initial_scroll)).with(|state| *state);
        *scroll_for_app.borrow_mut() = Some(scroll);
        let bake_source = Arc::clone(&bake_source);
        let light_source = Arc::clone(&light_source);
        Column(
            Modifier::empty()
                .size_points(FRAME_WIDTH as f32, FRAME_HEIGHT as f32)
                .vertical_scroll(scroll, false),
            ColumnSpec::default(),
            move || {
                let bake_source = Arc::clone(&bake_source);
                let light_source = Arc::clone(&light_source);
                Box(
                    Modifier::empty()
                        .size_points(FRAME_WIDTH as f32, FRAME_HEIGHT as f32)
                        .graphics_layer(move || {
                            offscreen_shader_layer(&light_source, Some(scroll.value() / 100.0))
                        }),
                    BoxSpec::default(),
                    move || {
                        let bake_source = Arc::clone(&bake_source);
                        Box(
                            Modifier::empty()
                                .size_points(FRAME_WIDTH as f32, FRAME_HEIGHT as f32)
                                .graphics_layer(move || offscreen_shader_layer(&bake_source, None))
                                .background(Color(0.15, 0.25, 0.65, 1.0)),
                            BoxSpec::default(),
                            || {
                                Text(
                                    "Painted page".to_string(),
                                    Modifier::empty(),
                                    TextStyle::default(),
                                );
                            },
                        );
                    },
                );
                Spacer(Modifier::empty().height(FRAME_HEIGHT as f32 * 2.0));
            },
        );
    });
    shell.set_viewport(FRAME_WIDTH as f32, FRAME_HEIGHT as f32);
    shell.set_buffer_size(FRAME_WIDTH, FRAME_HEIGHT);
    shell.update();
    (shell, scroll_cell)
}

#[test]
fn starting_a_scroll_keeps_cached_offscreen_shader_surfaces() {
    let (scroll, first_scroll_frame) = {
        let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
        let (mut shell, scroll_cell) = nested_offscreen_shader_shell(renderer, 0.0);

        // First frame renders and caches the outer offscreen surface (holding the baked child).
        shell
            .renderer()
            .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
            .expect("initial capture should succeed");
        // Second frame at rest reuses the cached surface.
        let settled_frame = shell
            .renderer()
            .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
            .expect("settled capture should succeed");
        let settled = shell
            .renderer()
            .last_frame_stats()
            .expect("settled frame stats");
        assert_eq!(
            settled.isolated_layer_renders, 0,
            "settled frame must reuse the cached offscreen source"
        );

        // Begin scrolling via pointer input so ScrollMotionContext flips active.
        shell.set_cursor(FRAME_WIDTH as f32 * 0.5, FRAME_HEIGHT as f32 * 0.75);
        shell.pointer_pressed();
        shell.set_cursor(FRAME_WIDTH as f32 * 0.5, FRAME_HEIGHT as f32 * 0.55);
        shell.update();
        let scroll = scroll_cell.borrow().expect("scroll state captured").value();
        assert!(
            scroll > 0.0,
            "drag should scroll the column, got scroll={scroll}"
        );

        let first_scroll_frame = shell
            .renderer()
            .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
            .expect("first scroll frame capture should succeed");
        assert_ne!(
            settled_frame.pixels, first_scroll_frame.pixels,
            "starting the scroll must move and update the presented pixels"
        );
        let first_scroll = shell
            .renderer()
            .last_frame_stats()
            .expect("first scroll frame stats");
        assert_eq!(
            first_scroll.isolated_layer_renders, 0,
            "starting a scroll must not re-render cached offscreen shader layers"
        );
        assert!(
            first_scroll.layer_cache_hits > 0,
            "starting a scroll must hit the cached offscreen surface"
        );
        (scroll, first_scroll_frame)
    };

    // Cold render at the exact same scroll offset must match pixel by pixel.
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let (mut cold_shell, _) = nested_offscreen_shader_shell(renderer, scroll);
    let cold_scroll_frame = cold_shell
        .renderer()
        .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("cold scroll capture should succeed");
    assert_eq!(
        first_scroll_frame.pixels, cold_scroll_frame.pixels,
        "cached first scroll frame must match a cold render at the same scroll offset pixel by pixel"
    );
}

fn checker_bitmap(side: u32) -> ImageBitmap {
    let pixel = |x, y| {
        let shade = if (x + y) % 2 == 0 { 245 } else { 25 };
        [shade, shade, shade, 255]
    };
    let pixels = (0..side)
        .flat_map(|y| (0..side).flat_map(move |x| pixel(x, y)))
        .collect();
    ImageBitmap::from_rgba8(side, side, pixels).expect("checker image")
}

fn fractional_offscreen_scroll_shell(
    renderer: cranpose_render_wgpu::WgpuRenderer,
) -> (
    AppShell<cranpose_render_wgpu::WgpuRenderer>,
    Rc<RefCell<Option<ScrollState>>>,
) {
    let image = checker_bitmap(24);
    let scroll_cell: Rc<RefCell<Option<ScrollState>>> = Rc::new(RefCell::new(None));
    let scroll_for_app = Rc::clone(&scroll_cell);
    let root_key = location_key(file!(), line!(), column!());
    let mut shell = AppShell::new(renderer, root_key, move || {
        let scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
        *scroll_for_app.borrow_mut() = Some(scroll);
        let image = image.clone();
        Column(
            Modifier::empty()
                .size_points(FRAME_WIDTH as f32, FRAME_HEIGHT as f32)
                .vertical_scroll(scroll, false),
            ColumnSpec::default(),
            move || {
                let image = image.clone();
                Box(
                    Modifier::empty()
                        .size_points(FRAME_WIDTH as f32, 240.0)
                        .graphics_layer_block(|layer| {
                            layer.compositing_strategy = CompositingStrategy::Offscreen;
                        })
                        .background(Color(0.92, 0.94, 0.98, 1.0)),
                    BoxSpec::default(),
                    move || {
                        let image = image.clone();
                        Text(
                            "Fractional sample".to_string(),
                            Modifier::empty()
                                .size_points(220.0, 48.0)
                                .graphics_layer_block(|layer| {
                                    layer.translation_x = 10.5;
                                    layer.translation_y = 80.5;
                                })
                                .draw_behind(move |scope| {
                                    scope.draw_image(image.clone());
                                }),
                            TextStyle::default(),
                        );
                    },
                );
                Spacer(Modifier::empty().height(FRAME_HEIGHT as f32 * 2.0));
            },
        );
    });
    shell.set_viewport(FRAME_WIDTH as f32, FRAME_HEIGHT as f32);
    shell.set_buffer_size(FRAME_WIDTH, FRAME_HEIGHT);
    shell.update();
    (shell, scroll_cell)
}

#[test]
fn fractional_offscreen_image_and_text_keep_pixels_when_scroll_starts() {
    let (_lock, renderer) = support::headless_renderer_parts().expect("headless renderer");
    let (mut shell, scroll_cell) = fractional_offscreen_scroll_shell(renderer);

    shell
        .renderer()
        .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("initial capture should succeed");
    let before = shell
        .renderer()
        .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("settled capture should succeed");

    // Drag by an exact integer distance past touch slop so the offscreen child shifts cleanly.
    shell.set_cursor(FRAME_WIDTH as f32 * 0.5, 300.0);
    shell.pointer_pressed();
    shell.set_cursor(FRAME_WIDTH as f32 * 0.5, 250.0);
    shell.update();
    let scroll = scroll_cell.borrow().expect("scroll state").value();
    assert!(
        scroll > 0.0 && (scroll - scroll.round()).abs() < 1e-3,
        "drag must scroll by a positive whole pixel amount, got {scroll}"
    );
    let shift = (0u16..=1024)
        .find(|&n| (f32::from(n) - scroll.round()).abs() < 0.5)
        .map_or_else(
            || panic!("expected whole pixel shift in 0..=1024, got {scroll}"),
            u32::from,
        );

    let during = shell
        .renderer()
        .capture_frame(FRAME_WIDTH, FRAME_HEIGHT)
        .expect("scroll capture should succeed");
    let stats = shell
        .renderer()
        .last_frame_stats()
        .expect("scroll frame stats");
    assert_eq!(
        stats.isolated_layer_renders, 0,
        "starting a scroll must reuse the cached offscreen child in wgpu"
    );
    assert!(
        stats.layer_cache_hits > 0,
        "starting a scroll must hit layer_cache for the offscreen child in wgpu"
    );

    let stride = (FRAME_WIDTH * 4) as usize;
    let before_strip = &before.pixels[60 * stride..170 * stride];
    let during_strip =
        &during.pixels[(60 - shift) as usize * stride..(170 - shift) as usize * stride];
    assert!(
        before_strip
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| *pixel != [235, 240, 250, 255]),
        "cropped strip must contain the fractional image and text"
    );
    assert_eq!(
        before_strip, during_strip,
        "wgpu keeps translated snapping inside offscreen children before and during a scroll"
    );
}
