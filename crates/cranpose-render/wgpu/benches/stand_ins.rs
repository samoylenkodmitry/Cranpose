//! The frames of a first start whose shape pipelines still compile: each shape
//! draws as the triangles that stand in for it. A page of cards amplifies what
//! such a frame lays out: every card holds a path of many slices with a
//! gradient, one of a single colour, and a stroked outline, and the page's
//! edges cut the outer cards. Background pipeline builds are held for the whole
//! run. `--case=tiles` draws 9,216 small rounded fills, as a wall of tiles does.
//! `--case=meshes` draws 400 turning meshes. `--case=mesh-grid` draws
//! 2,304. Each mesh has its own buffers. `--steady-ledger` prints the counts
//! for `scripts/perf/steady_ledger.sh`. A plain run prints the frame time.

#![allow(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "a benchmark prints its measurements and steady-ledger counts"
)]

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use cranpose_render_common::{
    Renderer,
    graph::{CachePolicy, DrawRunNode, LayerNode, PrimitivePhase, RenderNode},
};
use cranpose_render_wgpu::{
    CompileHoldGuard, GpuTarget, PresentOutcome, WgpuRenderer, texture_2d_descriptor,
};
use cranpose_ui_graphics::{
    Brush, Color, CommandRecording, CornerRadii, DrawScope, DrawScopeDefault, DrawStyle,
    GraphicsLayer, Path, Point, Rect, Size, Stroke,
    space::{
        Camera, LayerSpace, Mat4, Material, Mesh, MeshSurface, MeshSurfaces, Multisample, Scene3d,
        Vec3,
    },
};

#[path = "support/headless.rs"]
mod headless;
#[path = "../../../cranpose-app-shell/benches/support/ledger_alloc.rs"]
mod ledger_alloc;
use ledger_alloc::{LEDGER, LedgerRegion};

const WIDTH: u32 = 1080;
const HEIGHT: u32 = 2400;
const COLUMNS: u32 = 3;
const ROWS: u32 = 12;
/// The straight parts of a path's upper edge: each draws as a slice.
const STEPS: u16 = 160;
/// The pages the frames draw in turn, each with its waves further on.
const PHASES: usize = 4;

/// The area below a wave over `card`, whose crests lie `depth` of the card's
/// height below its top.
fn wave(card: Rect, depth: f32, phase: f32) -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(card.x, card.y + card.height));
    for step in 0..=STEPS {
        let along = f32::from(step) / f32::from(STEPS);
        let rise = (along * 25.0 + phase).sin() * 0.5 + 0.5;
        path.line_to(Point::new(
            card.x + card.width * along,
            card.y + card.height * (depth + 0.4 * rise),
        ));
    }
    path.line_to(Point::new(card.x + card.width, card.y + card.height));
    path.close();
    path
}

fn page(phase: usize) -> LayerNode {
    let size = Size::new(WIDTH as f32, HEIGHT as f32);
    let mut recording = CommandRecording::default();
    let mut scope = DrawScopeDefault::new(size, &mut recording);
    // Half a card more than the page holds, so its edges cut the outer ones.
    let cell = Size::new(
        size.width / (COLUMNS as f32 - 0.5),
        size.height / (ROWS as f32 - 0.5),
    );
    for index in 0..COLUMNS * ROWS {
        let (column, row) = (index % COLUMNS, index / COLUMNS);
        let card = Rect {
            x: (column as f32 - 0.25) * cell.width + 6.0,
            y: (row as f32 - 0.25) * cell.height + 6.0,
            width: cell.width - 12.0,
            height: cell.height - 12.0,
        };
        let radii = CornerRadii::uniform(18.0);
        let turn = phase as f32 * 0.4 + index as f32;
        scope.draw_round_rect_at(card, Brush::solid(Color(0.12, 0.14, 0.2, 1.0)), radii);
        let paths: &mut dyn DrawScope = &mut scope;
        paths.draw_path(
            &wave(card, 0.1, turn),
            Brush::linear_gradient(vec![Color(0.2, 0.7, 0.9, 1.0), Color(0.1, 0.2, 0.5, 1.0)]),
            DrawStyle::Fill,
        );
        paths.draw_path(
            &wave(card, 0.5, turn * 1.3),
            Brush::solid(Color(0.95, 0.6, 0.2, 1.0)),
            DrawStyle::Fill,
        );
        scope.draw_round_rect_at_stroked(
            card,
            Brush::solid(Color(0.8, 0.85, 0.9, 1.0)),
            radii,
            Stroke::new(3.0),
        );
    }
    drawn(size, scope)
}

/// Small rounded fills, each with a dot on it, which move by a pixel a phase.
fn tiles(phase: usize) -> LayerNode {
    let size = Size::new(WIDTH as f32, HEIGHT as f32);
    let mut recording = CommandRecording::default();
    let mut scope = DrawScopeDefault::new(size, &mut recording);
    let pitch = Size::new(size.width / 48.0, size.height / 96.0);
    // The pipeline of plain fills is one of the renderer's first ones. With an
    // outline in their draw, they need one that is still to come.
    scope.draw_round_rect_at_stroked(
        Rect::from_size(size),
        Brush::solid(Color::WHITE),
        CornerRadii::uniform(4.0),
        Stroke::new(1.0),
    );
    for index in 0..48_u16 * 96 {
        let shade = f32::from(index % 7) / 7.0;
        let tile = Rect {
            x: f32::from(index % 48) * pitch.width + phase as f32,
            y: f32::from(index / 48) * pitch.height,
            width: pitch.width - 4.0,
            height: pitch.height - 4.0,
        };
        let dot = Rect {
            x: tile.x + 3.0,
            y: tile.y + 12.0,
            width: 5.0,
            height: 5.0,
        };
        for (rect, color, radius) in [
            (tile, Color(shade, 0.3, 0.6, 1.0), 4.0),
            (dot, Color(0.9, shade, 0.2, 1.0), 2.5),
        ] {
            scope.draw_round_rect_at(rect, Brush::solid(color), CornerRadii::uniform(radius));
        }
    }
    drawn(size, scope)
}

fn drawn(size: Size, scope: DrawScopeDefault<'_>) -> LayerNode {
    LayerNode {
        cache_policy: CachePolicy::None,
        size,
        clip_to_bounds: true,
        children: vec![RenderNode::DrawRun(DrawRunNode::new(
            PrimitivePhase::BeforeChildren,
            scope.into_primitives(),
        ))],
        ..LayerNode::default()
    }
}

fn layer(space: LayerSpace, children: Vec<RenderNode>) -> LayerNode {
    LayerNode {
        cache_policy: CachePolicy::None,
        size: Size::new(WIDTH as f32, HEIGHT as f32),
        graphics_layer: GraphicsLayer {
            space: Some(Arc::new(space)),
            ..GraphicsLayer::default()
        }
        .into(),
        children,
        ..LayerNode::default()
    }
}

/// A scene of balls that `phase` turns. Each ball is a mesh of its own.
fn scene(meshes: &[Arc<Mesh>], columns: u16, phase: usize) -> LayerNode {
    let cell = WIDTH as f32 / f32::from(columns);
    let middle = Vec3::new(WIDTH as f32 * 0.5, WIDTH as f32 * 0.5, 0.0);
    let focal_length = 1500.0;
    let camera = Camera::look_at(
        middle - Vec3::new(0.0, 0.0, focal_length),
        middle,
        Vec3::new(0.0, 1.0, 0.0),
        focal_length,
    );
    let places = (0..columns).flat_map(|row| (0..columns).map(move |at| (at, row)));
    let mut surfaces: Vec<_> = places
        .enumerate()
        .map(|(index, (column, row))| MeshSurface {
            mesh: Arc::clone(&meshes[index]),
            transform: Mat4::scaling(Vec3::new(cell * 0.8, cell * 0.8, cell * 0.8))
                .then(&Mat4::rotation_y(phase as f32 * 0.4))
                .then(&Mat4::translation(Vec3::new(
                    (f32::from(column) + 0.5) * cell,
                    (f32::from(row) + 0.5) * cell,
                    0.0,
                ))),
            material: Material::Lit,
            casts_shadow: false,
            solid: true,
        })
        .collect();
    let owner = surfaces.remove(0);
    let mut recording = CommandRecording::default();
    let mut paint = DrawScopeDefault::new(Size::new(cell, cell), &mut recording);
    paint.draw_rect(Brush::solid(Color(0.9, 0.5, 0.2, 1.0)));
    let balls = LayerNode {
        size: Size::new(cell, cell),
        children: vec![RenderNode::DrawRun(DrawRunNode::new(
            PrimitivePhase::BeforeChildren,
            paint.into_primitives(),
        ))],
        ..layer(
            LayerSpace::Surface(MeshSurfaces::new(owner, surfaces)),
            Vec::new(),
        )
    };
    layer(
        LayerSpace::Scene(Scene3d {
            camera,
            light: None,
            eye: None,
            multisample: Multisample::Off,
        }),
        vec![RenderNode::Layer(Box::new(balls))],
    )
}

fn scenes(columns: u16) -> Vec<LayerNode> {
    let meshes: Vec<_> = (0..usize::from(columns).pow(2))
        .map(|_| Arc::new(Mesh::sphere(8, 6)))
        .collect();
    (0..PHASES)
        .map(|phase| scene(&meshes, columns, phase))
        .collect()
}

struct Page {
    renderer: WgpuRenderer,
    device: Arc<wgpu::Device>,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    phases: Vec<LayerNode>,
    drawn: usize,
}

impl Page {
    fn new(phases: Vec<LayerNode>) -> Self {
        let (adapter, device, queue) = headless::create_device(
            "stand_ins",
            headless::DeviceLimits::Default,
            wgpu::PowerPreference::LowPower,
        )
        .expect("a headless wgpu adapter is required");
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let texture = device.create_texture(&texture_2d_descriptor(
            Some("stand_ins target"),
            (WIDTH, HEIGHT),
            format,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        ));
        let mut renderer = WgpuRenderer::new(&[]);
        renderer.init_gpu(GpuTarget::on_adapter(
            &adapter,
            Arc::clone(&device),
            queue,
            format,
        ));
        Self {
            renderer,
            device,
            view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            texture,
            phases,
            drawn: 0,
        }
    }

    /// Draws the next frame and returns the time it took to record and submit.
    fn frame(&mut self) -> Duration {
        let from = Instant::now();
        let phase = &self.phases[self.drawn % PHASES];
        self.drawn += 1;
        self.renderer.scene_mut().describe(phase);
        let outcome = self
            .renderer
            .render(&self.texture, &self.view, WIDTH, HEIGHT)
            .expect("the frame renders");
        let spent = from.elapsed();
        assert_eq!(outcome, PresentOutcome::Presented, "the frame is drawn");
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU finishes the frame");
        spent
    }
}

/// Draws `frames` frames. Returns the most `malloc` calls of one of them and
/// the time they took.
#[inline(never)]
fn steady_frames(page: &mut Page, frames: usize) -> (usize, Duration) {
    let mut peak = 0;
    let mut spent = Duration::ZERO;
    for _ in 0..frames {
        let region = LedgerRegion::new();
        spent += page.frame();
        peak = peak.max(region.change().stats.allocations);
    }
    (peak, spent)
}

fn count(name: &str, value: &str) -> usize {
    value
        .parse()
        .unwrap_or_else(|_| panic!("--{name} takes a number"))
}

#[derive(Clone, Copy)]
enum Case {
    Cards,
    Tiles,
    /// So many turning meshes in a row and in a column.
    Meshes(u16),
}

fn main() {
    let mut warmup = None;
    let mut frames = None;
    let mut ledger = false;
    let mut case = Case::Cards;
    for arg in std::env::args().skip(1) {
        match arg.split_once('=') {
            Some(("--warmup", value)) if warmup.is_none() => {
                warmup = Some(count("warmup", value));
            }
            Some(("--frames", value)) if frames.is_none() => {
                frames = Some(count("frames", value));
            }
            Some(("--case", "tiles")) => case = Case::Tiles,
            Some(("--case", "meshes")) => case = Case::Meshes(20),
            Some(("--case", "mesh-grid")) => case = Case::Meshes(48),
            None if arg == "--steady-ledger" => ledger = true,
            _ => {}
        }
    }
    let warmup = warmup.unwrap_or(10);
    let frames = frames.unwrap_or(60);
    let started = LedgerRegion::new();
    let mut page = Page::new(match case {
        Case::Cards => (0..PHASES).map(page).collect(),
        Case::Tiles => (0..PHASES).map(tiles).collect(),
        Case::Meshes(columns) => scenes(columns),
    });
    // The pipeline of the stand-ins builds with the renderer's first ones.
    assert!(
        page.renderer
            .wait_for_background_pipelines(Duration::from_secs(60)),
        "the renderer's first pipelines are built"
    );
    let builds = (!matches!(case, Case::Meshes(_))).then(CompileHoldGuard::install);
    let start = started.change();
    for _ in 0..warmup {
        page.frame();
    }
    let region = LedgerRegion::new();
    let (peak, spent) = steady_frames(&mut page, frames);
    let steady = region.change();
    let stats = page.renderer.last_frame_stats().expect("frame statistics");
    if let Case::Meshes(columns) = case {
        assert!(
            stats.upload_bytes >= u64::from(columns).pow(2) * 64,
            "every frame places each mesh: {stats:?}"
        );
    } else {
        assert!(
            stats.shape_pipeline_fallback_draws > 0,
            "every frame draws stand-ins: {stats:?}"
        );
    }
    if !ledger {
        println!(
            "stand_ins: {} draws, {} of stand-ins, {} bytes uploaded, {:.3} ms a frame",
            stats.draw_calls,
            stats.shape_pipeline_fallback_draws,
            stats.upload_bytes,
            spent.as_secs_f64() * 1e3 / frames.max(1) as f64
        );
        return;
    }
    // Callgrind counts through process exit. Dropping the guard here would
    // wake the compiler while it still counts the page's frames.
    std::mem::forget(builds);
    std::mem::forget(page);
    let held = LEDGER.stats();
    println!(
        "steady_frames warmup={warmup} frames={frames} start_malloc={} start_realloc={} \
         start_free={} start_realloc_kept={} nodes=0 malloc={} realloc={} free={} \
         realloc_kept={} peak_malloc={peak} live_bytes={}",
        start.stats.allocations,
        start.stats.reallocations,
        start.stats.deallocations,
        start.realloc_kept,
        steady.stats.allocations,
        steady.stats.reallocations,
        steady.stats.deallocations,
        steady.realloc_kept,
        held.bytes_allocated as i128 - held.bytes_deallocated as i128,
    );
}
