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
// renderer, with the bytes of the offscreen textures acquired by its first
// frame. That frame acquires the input that every cell reads, with the first
// cell it fills. How the later frames spread the other fills depends on the
// GPU's timing: on Metal a frame sometimes fills the same count again.
fn settled_cells(shader: &RuntimeShader, strategy: CompositingStrategy) -> (Vec<u8>, u64) {
    let page = page(shader, strategy, 0.0);
    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    let mut frame = support::capture_graph(&mut renderer, &page, SIZE, SIZE);
    let first_frame_bytes = renderer
        .last_frame_stats()
        .expect("frame statistics")
        .offscreen_total_bytes;
    let mut frames = 1;
    while renderer.needs_frame_warmup() {
        assert!(frames < 64, "the page never settled");
        frame = support::capture_graph(&mut renderer, &page, SIZE, SIZE);
        frames += 1;
    }
    drop(renderer);
    (frame.pixels, first_frame_bytes)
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
            sized_bytes,
            blind_bytes + input - 4,
            "the blind shader's input is one texel, {strategy:?}"
        );
    }
}

// More layer sizes than the renderer keeps transparent inputs for.
const SIZES: u32 = 20;

// A row of `SIZES` layers that `shader` alone draws, each one texel wider
// than the one before it.
fn row_of_sizes(shader: &RuntimeShader) -> (LayerNode, (u32, u32)) {
    let mut x = 0_u32;
    let cells = (0..SIZES).map(|index| {
        let width = 6 + index;
        let mut cell = shader.clone();
        cell.set_float4(0, index as f32 / SIZES as f32, 0.0, 0.0, 0.0);
        let layer = GraphicsLayer {
            render_effect: Some(RenderEffect::runtime_shader(cell)),
            ..GraphicsLayer::default()
        };
        let node = shared_test_support::layer_node(
            Rect::from_size(cranpose_ui_graphics::Size::new(width as f32, 12.0)),
            ProjectiveTransform::translation(x as f32, 0.0),
            layer,
            Vec::new(),
        );
        x += width;
        RenderNode::Layer(Box::new(node))
    });
    let cells: Vec<RenderNode> = cells.collect();
    let size = (x, 12);
    (support::page_graph(size.0, size.1, cells), size)
}

// Layers drawn by a shader blind to its input size read one transparent
// texel whatever their sizes, so a page with more sizes than the renderer
// keeps inputs for draws its steady frames with no new texture.
#[test]
fn layers_of_many_sizes_share_one_transparent_texel() {
    let _lock = support::gpu_test_lock();
    let (page, (width, height)) = row_of_sizes(&checker("many sizes", "input_size()"));
    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    for _ in 0..64 {
        support::capture_graph(&mut renderer, &page, width, height);
        if !renderer.needs_frame_warmup() {
            break;
        }
    }
    let steady: Vec<_> = (0..3)
        .map(|_| {
            support::capture_graph(&mut renderer, &page, width, height);
            renderer.last_frame_stats().expect("frame statistics")
        })
        .collect();
    drop(renderer);
    for (frame, stats) in steady.into_iter().enumerate() {
        assert_eq!(
            (stats.offscreen_acquires, stats.offscreen_news),
            (0, 0),
            "steady frame {frame} acquired textures for transparent inputs"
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

// Builds a `240 x 96` page of `rows` x `columns` offscreen shader-only cells,
// each keeping the same canonical `24 x 24` shader bounds and downscaled via
// `scale_x`/`scale_y` to fit `240` wide by `rows * cell_h` tall. Columns past
// 10 reuse donor shader uniforms `col % 10`.
fn scaled_columns_page(shader: &RuntimeShader, columns: u32, rows: u32, cell_h: f32) -> LayerNode {
    const PAGE_W: u32 = 240;
    const PAGE_H: u32 = 96;
    const BASE: f32 = 24.0;
    let target_w = PAGE_W as f32 / columns as f32;
    let scale_x = target_w / BASE;
    let scale_y = cell_h / BASE;
    let mut children = Vec::with_capacity((columns * rows) as usize);
    for row in 0..rows {
        for col in 0..columns {
            let donor = col % 10;
            let mut cell = shader.clone();
            let shade = (donor as f32 + 0.5) / 10.0;
            cell.set_float4(0, shade, 0.0, 0.0, 0.0);
            let layer = GraphicsLayer {
                scale_x,
                scale_y,
                render_effect: Some(RenderEffect::runtime_shader(cell)),
                compositing_strategy: CompositingStrategy::Offscreen,
                ..GraphicsLayer::default()
            };
            let tx = col as f32 * target_w;
            let ty = row as f32 * cell_h;
            let transform = ProjectiveTransform::from_homogeneous([
                [scale_x, 0.0, tx],
                [0.0, scale_y, ty],
                [0.0, 0.0, 1.0],
            ]);
            let mut node = shared_test_support::layer_node(
                Rect::from_size(cranpose_ui_graphics::Size::new(BASE, BASE)),
                transform,
                layer,
                Vec::new(),
            );
            node.isolation.explicit_offscreen = true;
            node.cache_policy = CachePolicy::Offscreen;
            children.push(RenderNode::Layer(Box::new(node)));
        }
    }
    support::page_graph(PAGE_W, PAGE_H, children)
}

fn settle_page(
    renderer: &mut support::LockedRenderer,
    page: &LayerNode,
    w: u32,
    h: u32,
) -> cranpose_render_wgpu::CapturedFrame {
    for _ in 0..32 {
        let frame = support::capture_graph(renderer, page, w, h);
        if !renderer.needs_frame_warmup() {
            return frame;
        }
    }
    panic!("page never settled");
}

fn assert_twelve_col_shades(frame: &cranpose_render_wgpu::CapturedFrame, width: u32) {
    for col in 0..12_u32 {
        let idx = ((12 * width + col * 20 + 10) * 4) as usize;
        let px = &frame.pixels[idx..idx + 4];
        #[expect(
            clippy::cast_possible_truncation,
            reason = "expected channel value is in 0..=255"
        )]
        let expected_g = (((col % 10) as f32 + 0.5) / 10.0 * 255.0).round() as i32;
        assert_eq!(px[0], 0, "col {col} red channel");
        assert!(
            (i32::from(px[1]) - expected_g).abs() <= 3,
            "col {col} green channel expected ~{expected_g}, got {}",
            px[1]
        );
        assert_eq!(px[2], 255, "col {col} blue channel");
        assert_eq!(px[3], 255, "col {col} alpha channel");
    }
}

// Switching a row of offscreen shader-only layers from 10 unscaled columns to
// 12 narrower columns (and 12x4 shorter rows) composites the exact same kept
// textures through their downscale transforms: 0 shader refills, 0 new retained
// textures, and returning to 10 columns is bit-for-bit identical.
#[test]
fn downscaled_offscreen_shader_layers_reuse_kept_outputs_without_refills() {
    let _lock = support::gpu_test_lock();
    const W: u32 = 240;
    const H: u32 = 96;
    let shader = shader();
    let ten_col = scaled_columns_page(&shader, 10, 1, 24.0);
    let twelve_col = scaled_columns_page(&shader, 12, 1, 24.0);
    let twelve_by_four = scaled_columns_page(&shader, 12, 4, 18.0);

    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    let ten_ref = settle_page(&mut renderer, &ten_col, W, H);
    support::capture_graph(&mut renderer, &ten_col, W, H);
    let base = renderer.last_frame_stats().expect("10-col stats");
    assert_eq!((base.layer_cache_hits, base.layer_cache_misses), (10, 0));

    let twelve_frame = support::capture_graph(&mut renderer, &twelve_col, W, H);
    let twelve = renderer.last_frame_stats().expect("12-col stats");
    assert_eq!(twelve.layer_cache_misses, 0, "10->12 refills: {twelve:?}");
    assert_eq!(twelve.layer_cache_hits, 12);
    assert_eq!(
        (
            twelve.isolated_layer_renders,
            twelve.effect_applies,
            twelve.offscreen_news
        ),
        (0, 0, 0)
    );
    assert_eq!(twelve.layer_cache_size, base.layer_cache_size);
    assert_eq!(twelve.retained_texture_bytes, base.retained_texture_bytes);
    assert_twelve_col_shades(&twelve_frame, W);

    let grid_frame = support::capture_graph(&mut renderer, &twelve_by_four, W, H);
    let grid = renderer.last_frame_stats().expect("12x4 stats");
    assert_eq!((grid.layer_cache_misses, grid.layer_cache_hits), (0, 48));
    assert_eq!(grid.layer_cache_size, base.layer_cache_size);
    assert_eq!(grid.retained_texture_bytes, base.retained_texture_bytes);
    let bottom_idx = ((63 * W + 110) * 4) as usize;
    assert_eq!(
        &grid_frame.pixels[bottom_idx + 2..bottom_idx + 4],
        &[255, 255]
    );

    let ten_back = support::capture_graph(&mut renderer, &ten_col, W, H);
    let back = renderer.last_frame_stats().expect("return 10-col stats");
    assert_eq!((back.layer_cache_misses, back.layer_cache_hits), (0, 10));
    support::assert_same_bytes("10-col return", W, &ten_ref.pixels, &ten_back.pixels);
    drop(renderer);

    let mut sym = support::LockedRenderer::beside_locked().expect("GPU required");
    settle_page(&mut sym, &twelve_col, W, H);
    let sym_base = sym.last_frame_stats().expect("sym 12-col stats");
    let sym_ten = support::capture_graph(&mut sym, &ten_col, W, H);
    let sym_stats = sym.last_frame_stats().expect("sym 10-col stats");
    drop(sym);
    assert_eq!(
        (sym_stats.layer_cache_misses, sym_stats.layer_cache_hits),
        (0, 10)
    );
    assert_eq!(
        sym_stats.retained_texture_bytes,
        sym_base.retained_texture_bytes
    );
    support::assert_same_bytes("12->10 switch", W, &ten_ref.pixels, &sym_ten.pixels);
}

// Inside an outer Offscreen container (mirroring a board's static-bodies layer)
// at 3x Retina scale, switching 10 -> 11 -> 12 -> 10 columns causes 0 shader
// refills and keeps retained texture bytes unchanged.
#[test]
fn downscaled_offscreen_shader_layers_inside_offscreen_container_keep_3x_memory_flat() {
    let _lock = support::gpu_test_lock();
    const W: u32 = 240;
    const H: u32 = 96;
    let shader = shader();
    let wrap_offscreen = |columns: u32| -> LayerNode {
        let inner = scaled_columns_page(&shader, columns, 1, 24.0);
        let mut container = shared_test_support::layer_node(
            Rect::from_size(cranpose_ui_graphics::Size::new(W as f32, H as f32)),
            ProjectiveTransform::identity(),
            GraphicsLayer {
                compositing_strategy: CompositingStrategy::Offscreen,
                ..GraphicsLayer::default()
            },
            inner.children,
        );
        container.node_id = Some(cranpose_core::NodeId(99));
        container.isolation.explicit_offscreen = true;
        container.cache_policy = CachePolicy::Offscreen;
        support::page_graph(W, H, vec![RenderNode::Layer(Box::new(container))])
    };
    let mut hi_dpi = support::LockedRenderer::beside_locked().expect("GPU required");
    let settle_3x = |r: &mut support::LockedRenderer, page: &LayerNode| {
        for _ in 0..32 {
            let frame = support::capture_graph_with_scale(r, page, W * 3, H * 3, 3.0);
            if !r.needs_frame_warmup() {
                return frame;
            }
        }
        panic!("3x page never settled");
    };
    let (c10, c11, c12) = (wrap_offscreen(10), wrap_offscreen(11), wrap_offscreen(12));
    let c10_ref = settle_3x(&mut hi_dpi, &c10);
    support::capture_graph_with_scale(&mut hi_dpi, &c10, W * 3, H * 3, 3.0);
    let stats_10 = hi_dpi.last_frame_stats().expect("3x 10-col stats");
    let container_bytes = u64::from(W * 3) * u64::from(H * 3) * 4;
    for (idx, (label, page, cols)) in [("11-col", &c11, 11_u32), ("12-col", &c12, 12_u32)]
        .into_iter()
        .enumerate()
    {
        support::capture_graph_with_scale(&mut hi_dpi, page, W * 3, H * 3, 3.0);
        let sw = hi_dpi.last_frame_stats().expect("3x switch stats");
        assert_eq!(
            sw.layer_cache_misses_by_kind[4], 0,
            "3x {label} refills: {sw:?}"
        );
        assert_eq!(sw.layer_cache_hits_by_kind[4], cols);
        assert_eq!(sw.effect_applies, 0);
        support::capture_graph_with_scale(&mut hi_dpi, page, W * 3, H * 3, 3.0);
        support::capture_graph_with_scale(&mut hi_dpi, page, W * 3, H * 3, 3.0);
        let settled = hi_dpi.last_frame_stats().expect("3x settled stats");
        assert_eq!(settled.layer_cache_misses_by_kind[4], 0);
        assert_eq!(settled.effect_applies, 0);
        let delta = settled
            .layer_cache_bytes
            .saturating_sub(stats_10.layer_cache_bytes);
        assert_eq!(
            delta % container_bytes,
            0,
            "3x {label} cached non-container textures: delta={delta}, container={container_bytes}"
        );
        assert!(
            delta <= container_bytes * (idx as u64 + 1),
            "3x {label} exceeded outer container budget: delta={delta}"
        );
    }
    support::capture_graph_with_scale(&mut hi_dpi, &c10, W * 3, H * 3, 3.0);
    let c10_back = support::capture_graph_with_scale(&mut hi_dpi, &c10, W * 3, H * 3, 3.0);
    drop(hi_dpi);
    support::assert_same_bytes("3x 10-col return", W * 3, &c10_ref.pixels, &c10_back.pixels);
}

// An animated downscale (such as a press scaling a shader layer to 0.95 over 8
// frames) renders the shader once, composites the kept texture on every frame
// with 0 refills and flat retained memory, and stays pixel-identical at 1.0.
#[test]
fn animated_downscale_press_composites_kept_shader_without_refills() {
    let _lock = support::gpu_test_lock();
    const W: u32 = 160;
    const H: u32 = 120;
    let mut cell = shader();
    cell.set_float4(0, 0.55, 0.0, 0.0, 0.0);
    let frame_at = |s: f32| -> LayerNode {
        let layer = GraphicsLayer {
            scale_x: s,
            scale_y: s,
            render_effect: Some(RenderEffect::runtime_shader(cell.clone())),
            compositing_strategy: CompositingStrategy::Offscreen,
            ..GraphicsLayer::default()
        };
        let tx = 40.0 + 40.0 * (1.0 - s);
        let ty = 30.0 + 30.0 * (1.0 - s);
        let transform =
            ProjectiveTransform::from_homogeneous([[s, 0.0, tx], [0.0, s, ty], [0.0, 0.0, 1.0]]);
        let mut child = shared_test_support::layer_node(
            Rect::from_size(cranpose_ui_graphics::Size::new(80.0, 60.0)),
            transform,
            layer,
            Vec::new(),
        );
        child.isolation.explicit_offscreen = true;
        child.cache_policy = CachePolicy::Offscreen;
        support::page_graph(W, H, vec![RenderNode::Layer(Box::new(child))])
    };

    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    let rest_page = frame_at(1.0);
    let rest_ref = settle_page(&mut renderer, &rest_page, W, H);
    let rest_steady = support::capture_graph(&mut renderer, &rest_page, W, H);
    let base_stats = renderer.last_frame_stats().expect("steady 1.0 stats");
    assert_eq!(base_stats.layer_cache_misses, 0);
    assert_eq!(base_stats.layer_cache_hits_by_kind[4], 1);
    support::assert_same_bytes("steady 1.0", W, &rest_ref.pixels, &rest_steady.pixels);

    let mut saw_scaled_diff = false;
    for s in [0.99_f32, 0.97, 0.95, 0.95, 0.96, 0.97, 0.98, 0.99] {
        let page = frame_at(s);
        let frame = support::capture_graph(&mut renderer, &page, W, H);
        let stats = renderer.last_frame_stats().expect("animated scale stats");
        assert_eq!(stats.layer_cache_misses, 0, "scale {s} refilled: {stats:?}");
        assert_eq!(stats.layer_cache_hits_by_kind[4], 1);
        assert_eq!(stats.effect_applies, 0);
        assert_eq!(
            stats.retained_texture_bytes,
            base_stats.retained_texture_bytes
        );
        if (s - 0.95).abs() < 1e-4 && frame.pixels != rest_ref.pixels {
            saw_scaled_diff = true;
        }
    }
    assert!(saw_scaled_diff, "0.95 press frame must visibly scale");

    let back = support::capture_graph(&mut renderer, &frame_at(1.0), W, H);
    let back_stats = renderer.last_frame_stats().expect("scale 1.0 return stats");
    drop(renderer);
    assert_eq!(back_stats.layer_cache_misses, 0);
    assert_eq!(back_stats.effect_applies, 0);
    support::assert_same_bytes("scale 1.0 parity", W, &rest_ref.pixels, &back.pixels);
}

pub(crate) fn offscreen_shader_cell_node(
    mut shader: RuntimeShader,
    (width, height): (u32, u32),
    (x, y): (f32, f32),
) -> RenderNode {
    shader.set_position_independent(true);
    let mut node = shared_test_support::layer_node(
        Rect::from_size(cranpose_ui_graphics::Size::new(width as f32, height as f32)),
        ProjectiveTransform::translation(x, y),
        GraphicsLayer {
            render_effect: Some(RenderEffect::runtime_shader(shader)),
            compositing_strategy: CompositingStrategy::Offscreen,
            ..GraphicsLayer::default()
        },
        Vec::new(),
    );
    node.isolation.explicit_offscreen = true;
    node.cache_policy = CachePolicy::Offscreen;
    RenderNode::Layer(Box::new(node))
}

// `count` adjacent `cell x cell` offscreen shader-only layers, each using a
// distinct position-independent runtime shader so each compiles its own pipeline.
pub(crate) fn distinct_offscreen_shader_cells(count: u32, cell: u32) -> Vec<RenderNode> {
    let denom = f32::from(u16::try_from(count + 1).expect("shader cell count fits u16"));
    (0..count)
        .map(|i| {
            let shader = RuntimeShader::new(&format!(
                "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
                 @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
                     let c = f32({i}u + 1u) / {denom:.1};\n\
                     return vec4<f32>(c, 0.4, 1.0 - c, 1.0);\n\
                 }}"
            ));
            offscreen_shader_cell_node(shader, (cell, cell), ((i * cell) as f32, 0.0))
        })
        .collect()
}

// Verifies a fresh fill limit paces the first frame's cold shader compiles to
// `limit.fills` and settles pixel-identically to an unpaced reference renderer.
fn assert_cold_compiles_paced(page: &LayerNode, width: u32, height: u32, label: &str) {
    let mut reference = support::LockedRenderer::beside_locked().expect("GPU required");
    let expected = settle_page(&mut reference, page, width, height);
    drop(reference);

    let mut renderer =
        support::LockedRenderer::beside_locked_compiling_in_background().expect("GPU required");
    renderer.set_fresh_fill_limit(Some(FreshFillLimit {
        fills: NonZeroU32::new(2).expect("two fills"),
        span: Duration::from_millis(80),
        idle_bytes: 0,
    }));
    support::wait_for_background_compiler_idle();
    let before = cranpose_render_wgpu::pipelines_created_off_frame();
    support::capture_graph(&mut renderer, page, width, height);
    support::wait_for_background_compiler_idle();
    let first_batch_compiles = cranpose_render_wgpu::pipelines_created_off_frame() - before;
    assert!(
        first_batch_compiles <= 3,
        "{label}: first frame must pace cold compiles to limit.fills (2), got {first_batch_compiles}"
    );

    let started = Instant::now();
    let settled = loop {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{label}: paced page never settled"
        );
        let frame = support::capture_graph(&mut renderer, page, width, height);
        match renderer.frame_warmup_due_in() {
            Some(wait) => support::pause(wait),
            None if renderer.needs_frame_warmup() => support::pause(Duration::from_millis(10)),
            None => break frame,
        }
    };
    drop(renderer);
    support::assert_same_bytes(label, width, &expected.pixels, &settled.pixels);
}

// Under a fresh fill limit, a cold start with many distinct offscreen shaders
// queues at most `limit.fills` offscreen shader compiles per span instead of
// blasting every shader at once (preventing memory spikes on iOS keyboards).
#[test]
fn a_fresh_fill_limit_paces_cold_offscreen_shader_compiles() {
    let _lock = support::gpu_test_lock();
    const COUNT: u32 = 8;
    const CELL: u32 = 12;
    const W: u32 = COUNT * CELL;
    const H: u32 = CELL;
    let page = support::page_graph(W, H, distinct_offscreen_shader_cells(COUNT, CELL));
    assert_cold_compiles_paced(&page, W, H, "paced cold compiles settle identically");
}

// Under a fresh fill limit, non-kept (CompositingStrategy::Auto) distinct
// shaders also respect the compile budget on cold starts so live overlays do
// not pile onto offscreen fills and spike extension memory.
#[test]
fn a_fresh_fill_limit_paces_cold_live_shader_compiles() {
    let _lock = support::gpu_test_lock();
    const COUNT: u32 = 6;
    const CELL: u32 = 12;
    const W: u32 = COUNT * CELL;
    const H: u32 = CELL;
    let denom = f32::from(u16::try_from(COUNT + 1).expect("shader cell count fits u16"));
    let cells: Vec<RenderNode> = (0..COUNT)
        .map(|i| {
            let mut s = RuntimeShader::new(&format!(
                "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
                 // live-paced-{i}\n\
                 @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
                     let c = f32({i}u + 1u) / {denom:.1};\n\
                     return vec4<f32>(0.2, c, 1.0 - c, 1.0);\n\
                 }}"
            ));
            s.set_position_independent(true);
            let node = shared_test_support::layer_node(
                Rect::from_size(cranpose_ui_graphics::Size::new(CELL as f32, CELL as f32)),
                ProjectiveTransform::translation((i * CELL) as f32, 0.0),
                GraphicsLayer {
                    render_effect: Some(RenderEffect::runtime_shader(s)),
                    compositing_strategy: CompositingStrategy::Auto,
                    ..GraphicsLayer::default()
                },
                Vec::new(),
            );
            RenderNode::Layer(Box::new(node))
        })
        .collect();
    let page = support::page_graph(W, H, cells);
    assert_cold_compiles_paced(&page, W, H, "paced live compiles settle identically");
}

// Regression test: an interim cached parent waiting on both a deferred fill and
// a compiling child shader must still drop and re-render when the child shader
// finishes on a later frame with no fresh deferral.
#[test]
fn cached_parent_with_deferred_fill_and_compiling_shader_settles() {
    let _lock = support::gpu_test_lock();
    const COUNT: u32 = 3;
    const TILE: u32 = 16;
    const W: u32 = COUNT * TILE;
    const H: u32 = TILE;
    let mut parent = shared_test_support::layer_node(
        Rect::from_size(cranpose_ui_graphics::Size::new(W as f32, H as f32)),
        ProjectiveTransform::identity(),
        GraphicsLayer {
            alpha: 0.9,
            compositing_strategy: CompositingStrategy::Offscreen,
            ..GraphicsLayer::default()
        },
        distinct_offscreen_shader_cells(COUNT, TILE),
    );
    parent.node_id = Some(cranpose_core::NodeId(901));
    parent.cache_policy = CachePolicy::Offscreen;
    let page = support::page_graph(W, H, vec![RenderNode::Layer(Box::new(parent))]);

    let mut reference = support::LockedRenderer::beside_locked().expect("GPU required");
    let expected = settle_page(&mut reference, &page, W, H);
    drop(reference);

    let mut renderer =
        support::LockedRenderer::beside_locked_compiling_in_background().expect("GPU required");
    renderer.set_fresh_fill_limit(Some(FreshFillLimit {
        fills: NonZeroU32::new(1).expect("one fill"),
        span: Duration::from_millis(40),
        idle_bytes: 0,
    }));
    support::wait_for_background_compiler_idle();

    let started = Instant::now();
    // Draw a follow-up frame immediately after each demand so `take_deferred`
    // advances the deferral turn before background shader compilation lands.
    let settled = loop {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "cached parent stuck on interim stand-in: {:?}",
            renderer.last_frame_stats()
        );
        let frame = support::capture_graph(&mut renderer, &page, W, H);
        if renderer
            .last_frame_stats()
            .is_some_and(|stats| stats.pipelines_settled())
        {
            break frame;
        }
        let follow_up = support::capture_graph(&mut renderer, &page, W, H);
        if renderer
            .last_frame_stats()
            .is_some_and(|stats| stats.pipelines_settled())
        {
            break follow_up;
        }
        support::wait_for_background_compiler_idle();
        if let Some(wait) = renderer.frame_warmup_due_in() {
            support::pause(wait);
        }
    };
    drop(renderer);
    support::assert_same_bytes(
        "cached parent waiting on deferred fill and compiling shader",
        W,
        &expected.pixels,
        &settled.pixels,
    );
}
