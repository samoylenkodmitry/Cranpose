// Steady-state static shader-pass frames must add zero Cranpose host
// allocations per frame and must not scale allocations with shader-layer
// count. Its own process: it counts every Rust heap allocation of the process.

#![allow(clippy::print_stderr, reason = "the test prints what it measured")]

#[macro_use]
#[path = "support/own_process.rs"]
mod own_process;
own_process_modules!();
#[macro_use]
#[path = "../../../coroflow/tests/support/main_thread_test.rs"]
mod main_thread_test;

use std::alloc::System;

use cranpose_render_common::{
    Renderer,
    graph::{LayerNode, ProjectiveTransform, RenderNode},
};
use cranpose_render_wgpu::PresentOutcome;
use cranpose_ui_graphics::{
    Color, GraphicsLayer, LayerShape, RUNTIME_SHADER_PRELUDE_WGSL, Rect, RenderEffect,
    RoundedCornerShape, RuntimeShader,
};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const WIDTH: u32 = 256;
const HEIGHT: u32 = 256;
const WARM_UP: usize = 12;
const COUNTED: usize = 32;
// Tolerate up to 0.25 allocations/frame of one-off `wgpu` internal jitter while
// failing any real >= 1 allocation/frame Cranpose regression (+COUNTED).
const JITTER: usize = COUNTED / 4;

#[derive(Clone, Copy)]
struct AllocationTotals {
    allocations: usize,
    reallocations: usize,
    bytes: usize,
}

fn custom_tint_shader() -> RuntimeShader {
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             let c = textureSample(input_texture, input_sampler, input.uv);
             return vec4<f32>(c.r * 0.9, c.g * 0.8 + 0.1, c.b, c.a);
         }}"
    ));
    shader.set_position_independent(true);
    shader.set_batched_source(true);
    shader
}

fn shader_only_shader() -> RuntimeShader {
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             return vec4<f32>(input.uv.x, input.uv.y, 0.5, 1.0);
         }}"
    ));
    shader.set_position_independent(true);
    shader.set_batched_source(true);
    shader
}

fn full_background() -> Rect {
    Rect {
        x: 0.0,
        y: 0.0,
        width: WIDTH as f32,
        height: HEIGHT as f32,
    }
}

fn plain_scene() -> LayerNode {
    let card = Rect {
        x: 24.0,
        y: 24.0,
        width: 96.0,
        height: 64.0,
    };
    support::page_graph(
        WIDTH,
        HEIGHT,
        vec![
            support::solid_rect(full_background(), Color(0.1, 0.12, 0.16, 1.0)),
            support::solid_rect(card, Color(0.8, 0.3, 0.2, 1.0)),
        ],
    )
}

fn foreground_shader_scene(shader: RuntimeShader) -> LayerNode {
    let card = Rect {
        x: 24.0,
        y: 24.0,
        width: 96.0,
        height: 64.0,
    };
    let layer = shared_test_support::layer_node(
        card,
        ProjectiveTransform::identity(),
        GraphicsLayer {
            render_effect: Some(RenderEffect::runtime_shader(shader)),
            ..Default::default()
        },
        vec![support::solid_rect(card, Color(0.8, 0.3, 0.2, 1.0))],
    );
    support::page_graph(
        WIDTH,
        HEIGHT,
        vec![
            support::solid_rect(full_background(), Color(0.1, 0.12, 0.16, 1.0)),
            RenderNode::Layer(Box::new(layer)),
        ],
    )
}

fn card_row_scene(
    count: usize,
    y: f32,
    stride: f32,
    width: f32,
    height: f32,
    build: impl Fn(usize, Rect) -> (GraphicsLayer, Vec<RenderNode>),
) -> LayerNode {
    let mut nodes = vec![support::solid_rect(
        full_background(),
        Color(0.1, 0.12, 0.16, 1.0),
    )];
    for i in 0..count {
        let bounds = Rect {
            x: 16.0 + (i as f32) * stride,
            y,
            width,
            height,
        };
        let (graphics, children) = build(i, bounds);
        let layer = shared_test_support::layer_node(
            bounds,
            ProjectiveTransform::identity(),
            graphics,
            children,
        );
        nodes.push(RenderNode::Layer(Box::new(layer)));
    }
    support::page_graph(WIDTH, HEIGHT, nodes)
}

fn foreground_atlas_scene(count: usize) -> LayerNode {
    let shader = custom_tint_shader();
    card_row_scene(count, 32.0, 56.0, 48.0, 48.0, |i, bounds| {
        (
            GraphicsLayer {
                render_effect: Some(RenderEffect::runtime_shader(shader.clone())),
                alpha: 0.9,
                shape: LayerShape::Rounded(RoundedCornerShape::uniform(8.0)),
                clip: true,
                ..Default::default()
            },
            vec![support::solid_rect(
                bounds,
                Color(0.2 * (i as f32 + 1.0), 0.5, 0.7, 1.0),
            )],
        )
    })
}

fn shader_only_scene(count: usize) -> LayerNode {
    let shader = shader_only_shader();
    card_row_scene(count, 32.0, 56.0, 48.0, 48.0, |_, _| {
        (
            GraphicsLayer {
                render_effect: Some(RenderEffect::runtime_shader(shader.clone())),
                ..Default::default()
            },
            Vec::new(),
        )
    })
}

fn backdrop_shader_scene(shader: &RuntimeShader, count: usize) -> LayerNode {
    card_row_scene(count, 40.0, 58.0, 52.0, 64.0, |_, bounds| {
        (
            GraphicsLayer {
                backdrop_effect: Some(RenderEffect::runtime_shader(shader.clone())),
                shape: LayerShape::Rounded(RoundedCornerShape::uniform(12.0)),
                clip: true,
                ..Default::default()
            },
            vec![support::solid_rect(bounds, Color(1.0, 1.0, 1.0, 0.15))],
        )
    })
}

fn with_background_tick(mut graph: LayerNode, tick: usize) -> LayerNode {
    let shade = if tick.is_multiple_of(2) { 0.14 } else { 0.18 };
    if let Some(first) = graph.children.first_mut() {
        *first = support::solid_rect(full_background(), Color(0.1, 0.12, shade, 1.0));
    }
    graph
}

fn measure_case(
    name: &str,
    make_graph: &dyn Fn(usize) -> LayerNode,
    redescribe: bool,
) -> Option<AllocationTotals> {
    let mut renderer = match support::headless_renderer() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping {name}: {err}");
            return None;
        }
    };
    let device = renderer.try_device().expect("device").clone();
    let target = support::render_target(
        &device,
        WIDTH,
        HEIGHT,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    if !redescribe {
        let graph = make_graph(0);
        renderer.scene_mut().describe(&graph);
    }
    for step in 0..WARM_UP {
        if redescribe {
            let graph = make_graph(step);
            renderer.scene_mut().describe(&graph);
        }
        let (outcome, _) = renderer
            .draw_unpaced(&target.0, &target.1)
            .expect("warm-up frame draws");
        assert_eq!(outcome, PresentOutcome::Presented, "warm-up presented");
        drop(device.poll(wgpu::PollType::wait_indefinitely()));
    }
    support::wait_for_background_compiler_idle();

    let mut totals = AllocationTotals {
        allocations: 0,
        reallocations: 0,
        bytes: 0,
    };
    for step in 0..COUNTED {
        if redescribe {
            let graph = make_graph(WARM_UP + step);
            renderer.scene_mut().describe(&graph);
        }
        let region = Region::new(GLOBAL);
        let (outcome, _) = renderer
            .draw_unpaced(&target.0, &target.1)
            .expect("counted frame draws");
        let change = region.change();
        totals.allocations += change.allocations;
        totals.reallocations += change.reallocations;
        totals.bytes += change.bytes_allocated;
        assert_eq!(
            outcome,
            PresentOutcome::Presented,
            "counted frame presented"
        );
        drop(device.poll(wgpu::PollType::wait_indefinitely()));
    }
    drop(renderer);
    eprintln!(
        "[{name}] {COUNTED} frames: allocs={} ({:.2}/frame), reallocs={} ({:.2}/frame), bytes={} ({:.1} B/frame)",
        totals.allocations,
        totals.allocations as f64 / COUNTED as f64,
        totals.reallocations,
        totals.reallocations as f64 / COUNTED as f64,
        totals.bytes,
        totals.bytes as f64 / COUNTED as f64,
    );
    Some(totals)
}

fn steady_shader_pass_frames_do_not_allocate_extra_host_memory() {
    let Some(static_plain) = measure_case("static_plain", &|_| plain_scene(), false) else {
        return;
    };
    let static_glass = measure_case(
        "static_backdrop_glass",
        &|_| {
            backdrop_shader_scene(
                &RuntimeShader::new(cranpose_ui_graphics::LIQUID_GLASS_WGSL),
                4,
            )
        },
        false,
    )
    .expect("static backdrop glass");
    assert!(
        static_glass.allocations <= static_plain.allocations + JITTER,
        "static backdrop glass frames ({}) must not allocate more than a static plain scene ({})",
        static_glass.allocations,
        static_plain.allocations,
    );
    assert_eq!(
        static_glass.reallocations, 0,
        "static backdrop glass frames must not reallocate"
    );

    let fg_custom = measure_case(
        "redraw_foreground_tail",
        &|t| with_background_tick(foreground_shader_scene(custom_tint_shader()), t),
        true,
    )
    .expect("foreground custom shader");
    let fg_framework = measure_case(
        "redraw_framework_shader",
        &|t| {
            with_background_tick(
                foreground_shader_scene(RuntimeShader::new(
                    cranpose_ui_graphics::LIQUID_VIBRANCY_WGSL,
                )),
                t,
            )
        },
        true,
    )
    .expect("foreground framework shader");
    assert!(
        fg_framework.allocations <= fg_custom.allocations + JITTER,
        "precompiled framework shader facts lookup ({}) must not allocate more than a custom shader ({})",
        fg_framework.allocations,
        fg_custom.allocations,
    );

    let fg_atlas = measure_case(
        "redraw_foreground_atlas_4",
        &|t| with_background_tick(foreground_atlas_scene(4), t),
        true,
    )
    .expect("foreground atlas");
    assert!(
        fg_atlas.allocations <= fg_custom.allocations + JITTER,
        "4 batched foreground shader layers ({}) must not allocate more than 1 foreground shader layer ({})",
        fg_atlas.allocations,
        fg_custom.allocations,
    );

    let shader_only_1 = measure_case(
        "redraw_shader_only_1",
        &|t| with_background_tick(shader_only_scene(1), t),
        true,
    )
    .expect("1 shader-only layer");
    let shader_only_4 = measure_case(
        "redraw_shader_only_4",
        &|t| with_background_tick(shader_only_scene(4), t),
        true,
    )
    .expect("4 shader-only layers");
    assert!(
        shader_only_4.allocations <= shader_only_1.allocations + JITTER,
        "4 shader-only layers ({}) must allocate no more than 1 shader-only layer ({})",
        shader_only_4.allocations,
        shader_only_1.allocations,
    );

    let backdrop_2 = measure_case(
        "redraw_backdrop_shader_2",
        &|t| with_background_tick(backdrop_shader_scene(&custom_tint_shader(), 2), t),
        true,
    )
    .expect("2 backdrop shaders");
    let backdrop_4 = measure_case(
        "redraw_backdrop_shader_4",
        &|t| with_background_tick(backdrop_shader_scene(&custom_tint_shader(), 4), t),
        true,
    )
    .expect("4 backdrop shaders");
    assert!(
        backdrop_4.allocations <= backdrop_2.allocations + JITTER,
        "4 same-stage backdrop shader layers ({}) must allocate no more than 2 same-stage backdrop shader layers ({})",
        backdrop_4.allocations,
        backdrop_2.allocations,
    );
}

main_thread_test!(steady_shader_pass_frames_do_not_allocate_extra_host_memory);
