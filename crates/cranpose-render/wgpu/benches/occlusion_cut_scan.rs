//! Amplifies the arena occlusion-cut scan on segments with many small shapes,
//! large strokes, and one late large opaque fill per run (< `STORE_RUN_MIN_RECORDS`
//! so every run enters the arena).

#![allow(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "a benchmark prints its measurements"
)]

use std::{hint::black_box, sync::Arc, time::Instant};

use cranpose_render_common::{
    Renderer,
    graph::{DrawRunNode, LayerNode, PrimitivePhase, RenderNode},
};
use cranpose_render_wgpu::{GpuTarget, WgpuRenderer, optional_device_features};
use cranpose_ui_graphics::{Brush, Color, CornerRadii, DrawPrimitive, Rect, Size, Stroke};

const WIDTH: u32 = 800;
const HEIGHT: u32 = 600;
const RUNS_PER_FRAME: usize = 160;
const SMALL_SHAPES_PER_RUN: usize = 58;
const DEFAULT_WARMUP: usize = 4;
const DEFAULT_FRAMES: usize = 60;

fn arg_or(name: &str, default: usize) -> usize {
    let prefix = format!("--{name}=");
    std::env::args()
        .find_map(|arg| arg.strip_prefix(&prefix).and_then(|v| v.parse().ok()))
        .unwrap_or(default)
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

#[derive(Clone, Copy)]
enum LayoutKind {
    LateTranslucentFill,
    LateOpaqueFill,
    LargeStrokeOnly,
}

impl LayoutKind {
    fn name(self) -> &'static str {
        match self {
            Self::LateTranslucentFill => "late_translucent_fill",
            Self::LateOpaqueFill => "late_opaque_fill",
            Self::LargeStrokeOnly => "large_stroke_only",
        }
    }
}

fn build_run(run_index: usize, frame: usize, kind: LayoutKind) -> RenderNode {
    let offset_x = ((run_index * 37 + frame) % 520) as f32;
    let offset_y = ((run_index * 23 + frame) % 360) as f32;
    let r = ((run_index * 47 + frame) % 200 + 30) as f32 / 255.0;
    let g = ((run_index * 83) % 200 + 30) as f32 / 255.0;
    let b = ((run_index * 131) % 200 + 30) as f32 / 255.0;
    let tint = Color(r, g, b, 1.0);
    let mut primitives = Vec::with_capacity(SMALL_SHAPES_PER_RUN + 2);
    for index in 0..SMALL_SHAPES_PER_RUN {
        let x = offset_x + (index % 10) as f32 * 6.0;
        let y = offset_y + (index / 10) as f32 * 6.0;
        primitives.push(DrawPrimitive::RoundRect {
            rect: rect(x, y, 5.0, 5.0),
            brush: Brush::solid(tint),
            radii: CornerRadii::uniform(1.0),
            stroke: None,
        });
    }
    primitives.push(DrawPrimitive::RoundRect {
        rect: rect(offset_x, offset_y, 160.0, 120.0),
        brush: Brush::solid(tint),
        radii: CornerRadii::uniform(4.0),
        stroke: Some(Stroke::new(2.0)),
    });
    let trailing = match kind {
        LayoutKind::LateTranslucentFill => DrawPrimitive::RoundRect {
            rect: rect(offset_x + 4.0, offset_y + 4.0, 152.0, 112.0),
            brush: Brush::solid(Color(r, g, b, 0.85)),
            radii: CornerRadii::uniform(4.0),
            stroke: None,
        },
        LayoutKind::LateOpaqueFill => DrawPrimitive::RoundRect {
            rect: rect(offset_x + 4.0, offset_y + 4.0, 152.0, 112.0),
            brush: Brush::solid(tint),
            radii: CornerRadii::uniform(4.0),
            stroke: None,
        },
        LayoutKind::LargeStrokeOnly => DrawPrimitive::RoundRect {
            rect: rect(offset_x + 8.0, offset_y + 8.0, 144.0, 104.0),
            brush: Brush::solid(tint),
            radii: CornerRadii::uniform(4.0),
            stroke: Some(Stroke::new(2.0)),
        },
    };
    primitives.push(trailing);
    RenderNode::DrawRun(DrawRunNode::new(PrimitivePhase::BeforeChildren, primitives))
}

fn build_scene(frame: usize, kind: LayoutKind) -> LayerNode {
    let children = (0..RUNS_PER_FRAME)
        .map(|index| build_run(index, frame, kind))
        .collect();
    LayerNode {
        size: Size::new(WIDTH as f32, HEIGHT as f32),
        children,
        ..LayerNode::default()
    }
}

struct HeadlessSurface {
    renderer: WgpuRenderer,
    images: Vec<(wgpu::Texture, wgpu::TextureView)>,
    presented: usize,
}

impl HeadlessSurface {
    fn new() -> Option<Self> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::from_env().unwrap_or_else(wgpu::Backends::all);
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference:
                wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::LowPower),
            ..Default::default()
        }))
        .or_else(|_| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                force_fallback_adapter: true,
                ..Default::default()
            }))
        })
        .ok()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("occlusion_cut_scan"),
            required_features: optional_device_features(&adapter),
            required_limits: wgpu::Limits::default(),
            default_queue: wgpu::QueueDescriptor::default(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
        }))
        .ok()?;
        let device = Arc::new(device);
        let queue = Arc::new(queue);
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let tex_desc = wgpu::TextureDescriptor {
            label: Some("occlusion_cut_scan swapchain"),
            size: wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            texture_binding_view_dimension: None,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        };
        let images = (0..3)
            .map(|_| {
                let texture = device.create_texture(&tex_desc);
                let view = texture.create_view(&Default::default());
                (texture, view)
            })
            .collect();
        let mut renderer = WgpuRenderer::new(&[]);
        renderer.init_gpu_compiling_inline_for_tests(GpuTarget::on_adapter(
            &adapter, device, queue, format,
        ));
        Some(Self {
            renderer,
            images,
            presented: 0,
        })
    }

    fn render_scene(&mut self, scene: &LayerNode) {
        self.renderer.scene_mut().describe(scene);
        let count = self.images.len();
        let index = self.presented % count;
        let kept = self.presented >= count;
        self.presented += 1;
        let (texture, view) = &self.images[index];
        let image = u32::try_from(index).expect("swapchain image index fits in u32");
        let total = u32::try_from(count).expect("swapchain image count fits in u32");
        self.renderer
            .render_swapchain_image_for_tests(texture, view, image, total, kept)
            .expect("swapchain frame renders");
    }
}

#[inline(never)]
fn steady_frames(surface: &mut HeadlessSurface, scenes: &[LayerNode]) {
    for scene in scenes {
        surface.render_scene(black_box(scene));
    }
}

fn run_case(surface: &mut HeadlessSurface, kind: LayoutKind, warmup: usize, frames: usize) {
    let warm_scenes: Vec<_> = (0..warmup).map(|f| build_scene(f, kind)).collect();
    let steady_scenes: Vec<_> = (warmup..warmup + frames)
        .map(|f| build_scene(f, kind))
        .collect();
    for scene in &warm_scenes {
        surface.render_scene(scene);
    }
    let start = Instant::now();
    steady_frames(surface, &steady_scenes);
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    let per_frame_us = (elapsed_ms * 1000.0) / frames.max(1) as f64;
    println!(
        "occlusion_cut_scan case={} runs={} small={} frames={} total_ms={:.2} per_frame_us={:.1}",
        kind.name(),
        RUNS_PER_FRAME,
        SMALL_SHAPES_PER_RUN,
        frames,
        elapsed_ms,
        per_frame_us,
    );
}

fn main() {
    let warmup = arg_or("warmup", DEFAULT_WARMUP);
    let frames = arg_or("frames", DEFAULT_FRAMES);
    let case_filter =
        std::env::args().find_map(|arg| arg.strip_prefix("--case=").map(str::to_owned));
    let Some(mut surface) = HeadlessSurface::new() else {
        eprintln!("skipping occlusion_cut_scan: no wgpu adapter available");
        return;
    };
    for kind in [
        LayoutKind::LateTranslucentFill,
        LayoutKind::LateOpaqueFill,
        LayoutKind::LargeStrokeOnly,
    ] {
        if case_filter
            .as_deref()
            .is_some_and(|name| name != kind.name())
        {
            continue;
        }
        run_case(&mut surface, kind, warmup, frames);
    }
}
