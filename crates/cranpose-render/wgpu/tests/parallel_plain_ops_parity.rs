//! Pixel parity between the multi-threaded work-stealing `plain_ops` pass and
//! single-threaded encoding across > 16,384 ops with cross-border overlaps,
//! clipped texts, unseen post-prefix glyphs, and glyph atlas growth.

use std::sync::Arc;

use cranpose_core::{NodeId, debug_toggles::set_debug_toggle};
use cranpose_render_common::graph::{
    LayerNode, PrimitiveEntry, PrimitiveNode, PrimitivePhase, RenderNode, TextPrimitiveNode,
    TextPrimitiveSpec,
};
use cranpose_ui::text::{AnnotatedString, SharedTextStyle, SpanStyle, TextLayoutOptions, TextUnit};
use cranpose_ui_graphics::Rect;

use crate::support::{
    self,
    ablated::{ABLATE, NO_INTERIORS_FIRST},
    page::*,
};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;

#[derive(Clone, Copy, PartialEq, Eq)]
enum AtlasPressure {
    FitsInitial,
    MustGrow,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DepthMode {
    Enabled,
    Disabled,
}

struct Templates {
    base: TextPrimitiveNode,
    border: TextPrimitiveNode,
    unseen: TextPrimitiveNode,
    clipped: TextPrimitiveNode,
    trailing: TextPrimitiveNode,
}

impl Templates {
    fn new() -> Self {
        Self {
            base: text_template("A0", 11.0, Color::WHITE, 20.0, 14.0),
            border: text_template("A0A0", 12.0, Color(1.0, 0.96, 0.2, 1.0), 48.0, 16.0),
            unseen: text_template("Q!@#%", 13.0, Color(0.2, 1.0, 0.9, 1.0), 64.0, 18.0),
            clipped: text_template("A0A0A0", 14.0, Color(1.0, 0.4, 0.85, 1.0), 80.0, 18.0),
            trailing: text_template("Z9", 14.0, Color(0.95, 0.25, 0.25, 1.0), 40.0, 18.0),
        }
    }
}

fn text_template(
    text: &str,
    size: f32,
    color: Color,
    width: f32,
    height: f32,
) -> TextPrimitiveNode {
    let style = SpanStyle {
        color: Some(color),
        font_size: TextUnit::Sp(size),
        ..SpanStyle::default()
    };
    let rect = Rect {
        x: 0.0,
        y: 0.0,
        width,
        height,
    };
    support::with_layout(TextPrimitiveNode::new(TextPrimitiveSpec {
        node_id: NodeId(1),
        rect,
        render_text: Arc::clone(AnnotatedString::from(text).render_string()),
        text_style: SharedTextStyle::new(TextStyle::from_span_style(style)),
        font_size: size,
        overflow: TextLayoutOptions::default().overflow,
        clip: None,
        paint: Default::default(),
        layout: Default::default(),
    }))
}

fn placed_text(
    template: &TextPrimitiveNode,
    id: usize,
    rect: Rect,
    clip: Option<Rect>,
) -> RenderNode {
    let mut node = template.clone();
    node.set_node_id(NodeId(id));
    let layout = node.layout().clone();
    node.set_layout_rect_and_clip(layout, rect, clip);
    RenderNode::Primitive(PrimitiveEntry {
        phase: PrimitivePhase::BeforeChildren,
        node: PrimitiveNode::Text(Box::new(node)),
    })
}

fn push_tile_pair(
    children: &mut Vec<RenderNode>,
    base_text: &TextPrimitiveNode,
    next_id: &mut usize,
    slot: usize,
) {
    let col = (slot % 16) as f32;
    let row = ((slot / 16) % 12) as f32;
    let x = 4.0 + col * 19.0;
    let y = 4.0 + row * 19.0;
    let color = Color(
        0.14 + (slot % 5) as f32 * 0.06,
        0.18 + ((slot / 5) % 4) as f32 * 0.05,
        0.26 + ((slot / 20) % 4) as f32 * 0.05,
        1.0,
    );
    children.push(support::solid_rect(
        Rect {
            x,
            y,
            width: 17.0,
            height: 17.0,
        },
        color,
    ));
    *next_id += 1;
    children.push(placed_text(
        base_text,
        *next_id,
        Rect {
            x: x + 1.0,
            y: y + 2.0,
            width: 15.0,
            height: 13.0,
        },
        None,
    ));
}

fn push_prefix_and_piece0(
    children: &mut Vec<RenderNode>,
    templates: &Templates,
    next_id: &mut usize,
) {
    // Ops 0..256 (serial prefix): warm the initial 512x512 atlas with "A0"
    // and the border text style so post-growth pieces hit the pre-growth snapshot.
    for slot in 0..127 {
        push_tile_pair(children, &templates.base, next_id, slot);
    }
    children.push(support::solid_rect(
        Rect {
            x: 4.0,
            y: 4.0,
            width: 52.0,
            height: 18.0,
        },
        Color(0.14, 0.18, 0.26, 1.0),
    ));
    *next_id += 1;
    children.push(placed_text(
        &templates.border,
        *next_id,
        Rect {
            x: 6.0,
            y: 5.0,
            width: 48.0,
            height: 16.0,
        },
        None,
    ));

    // Ops 256..4352 (Piece 0): regular tiles ending with a visible text right
    // before the 4,096-op piece boundary (op 4351).
    for slot in 128..2175 {
        push_tile_pair(children, &templates.base, next_id, slot);
    }
    children.push(support::solid_rect(
        Rect {
            x: 24.0,
            y: 96.0,
            width: 72.0,
            height: 24.0,
        },
        Color(0.1, 0.2, 0.55, 1.0),
    ));
    *next_id += 1;
    children.push(placed_text(
        &templates.border,
        *next_id,
        Rect {
            x: 30.0,
            y: 100.0,
            width: 48.0,
            height: 16.0,
        },
        None,
    ));
    assert_eq!(
        children.len(),
        256 + 4096,
        "Piece 0 must end right at the 4096-op piece boundary"
    );
}

fn push_piece1_overlaps_and_fallbacks(
    children: &mut Vec<RenderNode>,
    templates: &Templates,
    next_id: &mut usize,
) {
    // Op 4352 (start of Piece 1): semi-transparent fill overlapping Piece 0's
    // border text across the piece border, then another text above it.
    children.push(support::solid_rect(
        Rect {
            x: 28.0,
            y: 98.0,
            width: 44.0,
            height: 20.0,
        },
        Color(0.88, 0.16, 0.16, 0.65),
    ));
    *next_id += 1;
    children.push(placed_text(
        &templates.border,
        *next_id,
        Rect {
            x: 34.0,
            y: 102.0,
            width: 48.0,
            height: 16.0,
        },
        None,
    ));

    // Intra-piece overlapping fill over the previous text, clipped text, and
    // glyphs ("Q!@#%") never seen during the 256-op serial prefix.
    children.push(support::solid_rect(
        Rect {
            x: 42.0,
            y: 100.0,
            width: 26.0,
            height: 18.0,
        },
        Color(0.15, 0.75, 0.25, 0.6),
    ));
    *next_id += 1;
    children.push(placed_text(
        &templates.clipped,
        *next_id,
        Rect {
            x: 120.0,
            y: 96.0,
            width: 80.0,
            height: 18.0,
        },
        Some(Rect {
            x: 126.0,
            y: 98.0,
            width: 24.0,
            height: 11.0,
        }),
    ));
    *next_id += 1;
    children.push(placed_text(
        &templates.unseen,
        *next_id,
        Rect {
            x: 120.0,
            y: 124.0,
            width: 64.0,
            height: 18.0,
        },
        None,
    ));
    while children.len() < 256 + 4096 * 2 {
        let slot = children.len();
        push_tile_pair(children, &templates.base, next_id, slot);
    }
}

fn push_atlas_growth_and_tail(
    children: &mut Vec<RenderNode>,
    templates: &Templates,
    pressure: AtlasPressure,
    next_id: &mut usize,
) {
    if pressure == AtlasPressure::MustGrow {
        // Place distinct large font sizes (each ~10 glyphs) in Piece 2 so the
        // initial 512x512 glyph atlas overflows and grows during merge,
        // invalidating earlier snapshot coordinates.
        for step in 0..96usize {
            let size = 34.0 + step as f32 * 0.5;
            let large = text_template(
                "WXYZ012345",
                size,
                Color(0.95, 0.85, 0.55, 1.0),
                280.0,
                size + 12.0,
            );
            *next_id += 1;
            children.push(placed_text(
                &large,
                *next_id,
                Rect {
                    x: 8.0,
                    y: 148.0,
                    width: 280.0,
                    height: size + 12.0,
                },
                None,
            ));
        }
    }

    // Pieces 3..4: > 18,400 total ops, ending with visible pre-warmed texts
    // over a clean dark panel so any stale pre-growth atlas coordinate corrupts
    // visible pixels immediately.
    while children.len() < 18_420 {
        let slot = children.len();
        push_tile_pair(children, &templates.base, next_id, slot);
    }
    children.push(support::solid_rect(
        Rect {
            x: 180.0,
            y: 150.0,
            width: 132.0,
            height: 82.0,
        },
        Color(0.05, 0.06, 0.09, 1.0),
    ));
    for row in 0..4usize {
        *next_id += 1;
        children.push(placed_text(
            &templates.border,
            *next_id,
            Rect {
                x: 188.0,
                y: 156.0 + row as f32 * 18.0,
                width: 48.0,
                height: 16.0,
            },
            None,
        ));
    }
}

fn push_trailing_segments(
    children: &mut Vec<RenderNode>,
    trailing_text: &TextPrimitiveNode,
    next_id: &mut usize,
) {
    // Trailing in-place scaled child layer drawn AFTER the large
    // `plain_ops_parallel` segment in the same render pass (leaving the root
    // segment's `composites` empty so `plain_ops_parallel` runs), followed by
    // another serial upright text, ensuring post-parallel serial plain quads
    // never shift parallel chunks.
    *next_id += 1;
    let trailing_layer = LayerNode {
        layer_bounds: Some(Rect {
            x: 0.0,
            y: 0.0,
            width: 48.0,
            height: 24.0,
        }),
        graphics_layer: cranpose_ui_graphics::GraphicsLayer {
            translation_x: 240.0,
            translation_y: 18.0,
            scale_x: 1.25,
            scale_y: 1.25,
            ..Default::default()
        }
        .into(),
        children: vec![placed_text(
            trailing_text,
            *next_id,
            Rect {
                x: 2.0,
                y: 2.0,
                width: 40.0,
                height: 18.0,
            },
            None,
        )],
        ..Default::default()
    };
    children.push(RenderNode::Layer(Box::new(trailing_layer)));
    *next_id += 1;
    children.push(placed_text(
        trailing_text,
        *next_id,
        Rect {
            x: 242.0,
            y: 44.0,
            width: 40.0,
            height: 18.0,
        },
        None,
    ));
}

fn build_large_plain_ops_graph(pressure: AtlasPressure) -> LayerNode {
    let templates = Templates::new();
    let mut children = Vec::with_capacity(18_600);
    let mut next_id = 10usize;
    push_prefix_and_piece0(&mut children, &templates, &mut next_id);
    push_piece1_overlaps_and_fallbacks(&mut children, &templates, &mut next_id);
    push_atlas_growth_and_tail(&mut children, &templates, pressure, &mut next_id);
    assert!(
        children.len() > 18_000,
        "test graph must exceed 16,384 + 256 ops to engage multiple worker threads"
    );
    push_trailing_segments(&mut children, &templates.trailing, &mut next_id);
    support::page_graph(WIDTH, HEIGHT, children)
}

struct ToggleGuard;

impl Drop for ToggleGuard {
    fn drop(&mut self) {
        set_debug_toggle(ABLATE, None);
        set_debug_toggle(NO_INTERIORS_FIRST, None);
    }
}

struct ColdFrame {
    pixels: Vec<u8>,
    draw_calls: u32,
}

impl ColdFrame {
    fn of(renderer: &mut support::LockedRenderer, graph: &LayerNode) -> Self {
        let frame = support::capture_graph(renderer, graph, WIDTH, HEIGHT);
        let stats = renderer.last_frame_stats().expect("frame statistics");
        Self {
            pixels: frame.pixels,
            draw_calls: stats.draw_calls,
        }
    }

    fn assert_same_pixels(&self, serial: &Self) {
        let differing = support::differing_pixels(WIDTH, &self.pixels, &serial.pixels);
        assert!(
            differing.is_empty(),
            "parallel plain_ops diverged from single-threaded path: {}",
            support::describe_differing(&differing)
        );
    }
}

fn capture_cold_frame(
    graph: &LayerNode,
    ablate: Option<&str>,
    depth: DepthMode,
) -> Option<ColdFrame> {
    // Hold the renderer lock across process-wide debug toggle changes.
    // `_guard` drops before `renderer`, restoring toggles before unlock.
    let mut renderer = support::headless_renderer().ok()?;
    let _guard = ToggleGuard;
    set_debug_toggle(ABLATE, ablate);
    set_debug_toggle(
        NO_INTERIORS_FIRST,
        match depth {
            DepthMode::Enabled => None,
            DepthMode::Disabled => Some("1"),
        },
    );
    Some(ColdFrame::of(&mut renderer, graph))
}

fn assert_parallel_matches_serial(pressure: AtlasPressure) {
    let graph = build_large_plain_ops_graph(pressure);
    for depth in [DepthMode::Disabled, DepthMode::Enabled] {
        let Some(parallel) = capture_cold_frame(&graph, None, depth) else {
            return;
        };
        let Some(serial) = capture_cold_frame(&graph, Some("parallel_plain_ops"), depth) else {
            return;
        };
        parallel.assert_same_pixels(&serial);
    }
}

// Tiles that fill the frame several times over, each a fill under `text`,
// which a box `width` points wide cuts. A worker draws the fills: their colour
// has 8 bits a channel.
#[composable]
fn ClippedTextWall(text: &'static str, width: f32) {
    const TILES: usize = 9_000;
    const COLUMNS: usize = 38;
    const ROWS: usize = 28;
    const REDS: [u8; 7] = [26, 39, 52, 65, 78, 91, 104];
    let style = TextStyle::from_span_style(SpanStyle {
        color: Some(Color::WHITE),
        font_size: TextUnit::Sp(5.0),
        ..SpanStyle::default()
    });
    FramePage(WIDTH, HEIGHT, Color(0.05, 0.06, 0.09, 1.0), move || {
        for index in 0..TILES {
            let slot = index % (COLUMNS * ROWS);
            let (x, y) = ((slot % COLUMNS) as f32, (slot / COLUMNS) as f32);
            let fill = Color::from_rgb_u8(REDS[index % REDS.len()], 51, 77);
            let style = style.clone();
            Box(
                rect_modifier([x * 8.0, y * 8.0, 7.0, 7.0]).background(fill),
                BoxSpec::new(),
                move || {
                    Text(
                        text,
                        rect_modifier([0.0, 0.0, width, 6.0]).clip_to_bounds(),
                        style.clone(),
                    );
                },
            );
        }
    });
}

// Draws the first frame of `page` on several threads and on one: the same
// pixels, by about as many draws.
fn assert_threads_break_no_draws_apart(page: fn()) {
    let first_frame = |ablate: Option<&str>| {
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let (_lock, mut shell) = support::app_shell_for(page, WIDTH, HEIGHT, format, |_| {})?;
        let _guard = ToggleGuard;
        set_debug_toggle(ABLATE, ablate);
        let renderer = shell.renderer();
        let frame = renderer.capture_frame(WIDTH, HEIGHT).expect("a frame");
        let stats = renderer.last_frame_stats().expect("frame statistics");
        Some(ColdFrame {
            pixels: frame.pixels,
            draw_calls: stats.draw_calls,
        })
    };
    let Some(parallel) = first_frame(None) else {
        return;
    };
    let Some(serial) = first_frame(Some("parallel_plain_ops")) else {
        return;
    };
    parallel.assert_same_pixels(&serial);
    let (parallel, serial) = (parallel.draw_calls, serial.draw_calls);
    assert!(
        parallel <= serial + 16,
        "{parallel} draws on several threads against {serial} on one"
    );
}

#[test]
fn parallel_plain_ops_matches_serial_across_piece_borders_clips_and_unseen_glyphs() {
    assert_parallel_matches_serial(AtlasPressure::FitsInitial);
}

#[test]
fn parallel_plain_ops_matches_serial_when_fallback_grows_glyph_atlas() {
    assert_parallel_matches_serial(AtlasPressure::MustGrow);
}

#[test]
fn texts_that_fill_their_clip_share_the_draws_of_their_neighbours() {
    assert_threads_break_no_draws_apart(|| ClippedTextWall("i", 3.0));
}

#[test]
fn texts_that_their_clip_cuts_share_the_draws_of_their_neighbours() {
    assert_threads_break_no_draws_apart(|| ClippedTextWall("A0A0", 6.0));
}

// A text of 64 glyphs or more keeps a run of its own, which no worker writes.
#[test]
fn texts_that_no_worker_writes_share_the_draws_of_their_neighbours() {
    const LONG: &str = "iiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiii";
    assert_threads_break_no_draws_apart(|| ClippedTextWall(LONG, 6.0));
}
