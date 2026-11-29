// A layer drawn by its runtime shader alone, which the app draws
// offscreen, keeps its output from its first frame. A frame fills only
// some of those outputs; the rest show their placeholder, and the frames
// after fill them until every layer shows its own pixels.

use std::{
    num::NonZeroU32,
    time::{Duration, Instant},
};

use cranpose_render_common::{
    Renderer,
    graph::{CachePolicy, LayerNode, ProjectiveTransform, RenderNode},
};
use cranpose_render_wgpu::FreshFillLimit;
use cranpose_ui_graphics::{
    Color, CompositingStrategy, GraphicsLayer, RUNTIME_SHADER_PRELUDE_WGSL, Rect, RenderEffect,
    RuntimeShader, ShaderPlaceholder,
};

use crate::{shared_test_support, support};

const SIZE: u32 = 96;
const CELL: u32 = 24;

// A shader painting its layer in a shade of blue its uniform picks, red
// while it compiles.
pub(crate) fn shader() -> RuntimeShader {
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         // offscreen shader layers {}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             return vec4<f32>(0.0, u[0].x, 1.0, 1.0);
         }}",
        std::process::id()
    ));
    shader.set_placeholder(Some(ShaderPlaceholder {
        color: Color(1.0, 0.0, 0.0, 1.0),
        shape: None,
    }));
    shader.set_position_independent(true);
    shader
}

// A page of sixteen cells, each a layer drawn by `shader` alone with a
// shade of its own, drawn with `strategy`. The first cell's shade is
// `first`.
pub(crate) fn page(shader: &RuntimeShader, strategy: CompositingStrategy, first: f32) -> LayerNode {
    grid(
        shader,
        strategy,
        first,
        Grid {
            cell: CELL,
            columns: 4,
            rows: 4,
        },
    )
}

// A page of `columns` by `rows` square cells of `cell` pixels.
#[derive(Clone, Copy)]
pub(crate) struct Grid {
    pub(crate) cell: u32,
    pub(crate) columns: u32,
    pub(crate) rows: u32,
}

impl Grid {
    pub(crate) fn size(self) -> (u32, u32) {
        (self.cell * self.columns, self.cell * self.rows)
    }
}

// A page of the cells of `grid`.
pub(crate) fn grid(
    shader: &RuntimeShader,
    strategy: CompositingStrategy,
    first: f32,
    grid: Grid,
) -> LayerNode {
    let (width, height) = grid.size();
    support::page_graph(width, height, cells(shader, strategy, first, grid))
}

// The cells of `grid`, each a layer drawn by `shader` alone with a shade of
// its own, drawn with `strategy`. The first cell's shade is `first`.
pub(crate) fn cells(
    shader: &RuntimeShader,
    strategy: CompositingStrategy,
    first: f32,
    grid: Grid,
) -> Vec<RenderNode> {
    let count = grid.columns * grid.rows;
    let side = grid.cell as f32;
    let cells = (0..count).map(|index| {
        let mut cell = shader.clone();
        let shade = if index == 0 {
            first
        } else {
            index as f32 / count as f32
        };
        cell.set_float4(0, shade, 0.0, 0.0, 0.0);
        let layer = GraphicsLayer {
            render_effect: Some(RenderEffect::runtime_shader(cell)),
            compositing_strategy: strategy,
            ..GraphicsLayer::default()
        };
        let (column, row) = ((index % grid.columns) as f32, (index / grid.columns) as f32);
        let mut node = shared_test_support::layer_node(
            Rect::from_size(cranpose_ui_graphics::Size::new(side, side)),
            ProjectiveTransform::translation(column * side, row * side),
            layer,
            Vec::new(),
        );
        // as the scene builder marks a layer the app draws offscreen
        node.isolation.explicit_offscreen = strategy == CompositingStrategy::Offscreen;
        node.cache_policy = if node.isolation.explicit_offscreen {
            CachePolicy::Offscreen
        } else {
            CachePolicy::Auto
        };
        RenderNode::Layer(Box::new(node))
    });
    cells.collect()
}

#[test]
fn offscreen_shader_layers_past_a_frames_fills_reach_their_own_pixels() {
    let shader = shader();
    let mut renderer = support::headless_renderer().expect("GPU required");
    let reference = {
        let mut reference = support::LockedRenderer::beside_locked().expect("reference renderer");
        support::capture_graph_settled(
            &mut reference,
            &page(&shader, CompositingStrategy::Auto, 0.0),
            SIZE,
            SIZE,
        )
    };
    let kept = page(&shader, CompositingStrategy::Offscreen, 0.0);
    support::capture_graph_settled(
        &mut renderer,
        &page(&shader, CompositingStrategy::Auto, 0.0),
        SIZE,
        SIZE,
    );
    support::capture_graph(&mut renderer, &kept, SIZE, SIZE);
    let first = renderer.last_frame_stats().expect("frame statistics");
    assert!(
        first.placeholder_draws > 0,
        "a frame fills only some of sixteen new outputs: {first:?}"
    );
    assert!(
        renderer.needs_frame_warmup(),
        "a frame that left outputs to fill asks for the next"
    );
    let mut last = None;
    for _ in 0..32 {
        let frame = support::capture_graph(&mut renderer, &kept, SIZE, SIZE);
        last = Some(frame);
        if !renderer.needs_frame_warmup() {
            break;
        }
    }
    assert!(
        !renderer.needs_frame_warmup(),
        "the frames stop once every output is filled"
    );
    support::assert_same_bytes(
        "every cell once filled",
        SIZE,
        &last.expect("a frame").pixels,
        &reference.pixels,
    );
    support::capture_graph(&mut renderer, &kept, SIZE, SIZE);
    let still = renderer.last_frame_stats().expect("frame statistics");
    drop(renderer);
    assert_eq!(
        still.layer_cache_hits, 16,
        "each cell draws from its kept output: {still:?}"
    );
    assert_eq!(still.placeholder_draws, 0);
}

// A checker of three-texel squares in each cell's shade, which finds its
// texel from `uv` and the input's size as `texels` gives it.
fn checker(kind: &str, texels: &str) -> RuntimeShader {
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         // offscreen shader layers checker {kind} {}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             let texel = vec2<u32>(input.uv * {texels});
             let odd = f32((texel.x / 3u + texel.y / 3u) % 2u);
             return vec4<f32>(odd, u[0].x, 1.0, 1.0);
         }}",
        std::process::id()
    ));
    shader.set_position_independent(true);
    shader
}

// The settled page of `shader`'s cells drawn with `strategy` in a fresh
// renderer, with the bytes of every offscreen texture its frames acquired.
fn settled_cells(shader: &RuntimeShader, strategy: CompositingStrategy) -> (Vec<u8>, u64) {
    let page = page(shader, strategy, 0.0);
    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    let mut acquired = 0;
    for _ in 0..64 {
        let frame = support::capture_graph(&mut renderer, &page, SIZE, SIZE);
        acquired += renderer
            .last_frame_stats()
            .expect("frame statistics")
            .offscreen_total_bytes;
        if !renderer.needs_frame_warmup() {
            return (frame.pixels, acquired);
        }
    }
    panic!("the page never settled");
}

// A layer that its shader alone draws takes a transparent input of one
// texel when the shader never asks `textureDimensions` of it: through
// `input_size()` it finds the same texels, so it draws the same pixels
// as the shader that asks the size of an input as large as the layer.
// Kept cells fill from it; other cells draw over the page from it.
#[test]
fn a_shader_blind_to_its_input_size_draws_over_one_transparent_texel() {
    let _lock = support::gpu_test_lock();
    let blind = checker("blind", "input_size()");
    let sizing = checker("sizing", "vec2<f32>(textureDimensions(input_texture))");
    // a cell spans a quarter of the page each way
    let input = u64::from(SIZE / 4).pow(2) * 4;
    for strategy in [CompositingStrategy::Offscreen, CompositingStrategy::Auto] {
        let (blind_pixels, blind_bytes) = settled_cells(&blind, strategy);
        let (sized_pixels, sized_bytes) = settled_cells(&sizing, strategy);
        let label = format!("checker cells, {strategy:?}");
        support::assert_same_bytes(&label, SIZE, &blind_pixels, &sized_pixels);
        assert_eq!(
            sized_bytes - blind_bytes,
            input - 4,
            "the blind shader's input is one texel, {strategy:?}"
        );
    }
}

// The settled page of `page` in a fresh renderer with `limit`, and the
// frames that filled cells: when each ended and how many it filled. A frame
// that a held fill waits for comes at the time the renderer names.
fn settled_with_limit(page: &LayerNode, limit: FreshFillLimit) -> (Vec<u8>, Vec<(Instant, u32)>) {
    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    renderer.set_fresh_fill_limit(Some(limit));
    let mut fills = Vec::new();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(10) {
        let frame = support::capture_graph(&mut renderer, page, SIZE, SIZE);
        let filled = (renderer.last_frame_stats())
            .expect("frame statistics")
            .layer_cache_misses;
        if filled > 0 {
            fills.push((Instant::now(), filled));
        }
        match renderer.frame_warmup_due_in() {
            Some(wait) => support::pause(wait),
            None if renderer.needs_frame_warmup() => {}
            None => return (frame.pixels, fills),
        }
    }
    panic!("the page never settled");
}

// A renderer with a fresh fill limit fills no more cells within its span
// than the limit allows. A held cell waits for the time the renderer names,
// so the sixteen cells under a limit of four take three spans or more. They
// end with the pixels of a renderer with no limit.
#[test]
fn a_fresh_fill_limit_spreads_the_fills_over_its_span() {
    let _lock = support::gpu_test_lock();
    let page = page(&shader(), CompositingStrategy::Offscreen, 0.0);
    let (unlimited, _) = settled_cells(&shader(), CompositingStrategy::Offscreen);
    let limit = FreshFillLimit {
        fills: NonZeroU32::new(4).expect("four fills"),
        span: Duration::from_millis(50),
        idle_bytes: 0,
    };
    let (limited, fills) = settled_with_limit(&page, limit);
    support::assert_same_bytes("cells under a fill limit", SIZE, &unlimited, &limited);
    let filled: u32 = fills.iter().map(|(_, cells)| cells).sum();
    assert_eq!(filled, 16, "every cell fills once: {fills:?}");
    assert!(
        fills.iter().all(|(_, cells)| *cells <= 4),
        "a frame fills four cells at most: {fills:?}"
    );
    let (first, last) = (fills[0].0, fills[fills.len() - 1].0);
    assert!(
        last.duration_since(first) >= Duration::from_millis(140),
        "the fills take three spans: {fills:?}"
    );
}
