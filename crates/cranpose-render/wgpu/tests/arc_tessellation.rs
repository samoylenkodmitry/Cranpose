use cranpose_ui_graphics::{
    Brush, Color, CommandRecording, DrawScope, DrawScopeDefault, Point, Rect, Size, Stroke,
    StrokeCap, framework_shaders::SHAPE_WGSL, strip_index_pattern,
};
use wgpu::util::DeviceExt;

use crate::{record_columns, support};

const SIDE: u32 = 160;
const UNIFORM_FLOATS: usize = 60;

fn arcs() -> CommandRecording {
    let mut scope_recording = CommandRecording::default();
    let mut scope =
        DrawScopeDefault::new(Size::new(SIDE as f32, SIDE as f32), &mut scope_recording);
    scope.draw_rect_at(
        Rect {
            x: 30.25,
            y: 25.125,
            width: 13.0,
            height: 17.0,
        },
        Brush::solid(Color(0.7, 0.1, 0.4, 0.8)),
    );
    for cap in [StrokeCap::Butt, StrokeCap::Round, StrokeCap::Square] {
        for ring in 0..8 {
            for angle in 0..24 {
                scope.draw_arc(
                    Brush::solid(Color(0.23, 0.61, 0.89, 0.57)),
                    Point::new(65.37, 63.81),
                    24.0 + ring as f32 * 3.125,
                    angle as f32 * 0.27 + 0.017,
                    0.079 + ring as f32 * 0.003,
                    Stroke::new(1.37).with_cap(cap),
                );
            }
        }
    }
    scope.finish();
    let recording = scope_recording;
    assert!(
        recording
            .shapes()
            .iter()
            .skip(1)
            .all(|record| record.is_banded())
    );
    recording
}

fn pipeline(device: &wgpu::Device, source: &str, segments: u32, kind: i32) -> wgpu::RenderPipeline {
    let mut replacements = 0;
    let source = source
        .lines()
        .map(|line| {
            if line.trim().starts_with("let segments =") {
                replacements += 1;
                format!("let segments = {segments}u;\n")
            } else {
                format!("{line}\n")
            }
        })
        .collect::<String>();
    assert_eq!(replacements, 1);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let constants = [
        ("SHAPE_SOLID", 1.0),
        ("SHAPE_CLIPPED", 1.0),
        ("SHAPE_KIND_FIXED", f64::from(kind)),
    ];
    let options = || wgpu::PipelineCompilationOptions {
        constants: &constants,
        ..Default::default()
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_record_solid"),
            compilation_options: options(),
            buffers: &record_columns::record_vertex_layouts().map(Some),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_solid"),
            compilation_options: options(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

struct ArcRaster {
    device: wgpu::Device,
    queue: wgpu::Queue,
    bodies: wgpu::Buffer,
    curves: wgpu::Buffer,
    uniforms: wgpu::Buffer,
    empty_tables: wgpu::Buffer,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    count: u32,
}

impl ArcRaster {
    fn new(recording: &CommandRecording) -> Self {
        let adapter =
            support::device::headless_adapter(wgpu::Backends::all()).expect("headless adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
            .expect("headless device");
        let buffer = |bytes: &[u8], usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytes,
                usage,
            })
        };
        let bodies = buffer(
            bytemuck::cast_slice(recording.shapes().bodies()),
            wgpu::BufferUsages::VERTEX,
        );
        let curves = buffer(
            bytemuck::cast_slice(recording.shapes().curves()),
            wgpu::BufferUsages::VERTEX,
        );
        let uniforms = buffer(
            &[0; UNIFORM_FLOATS * 4],
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let empty_tables = buffer(&vec![0; 12_288], wgpu::BufferUsages::UNIFORM);
        let (texture, view) = support::render_target(
            &device,
            SIDE,
            SIDE,
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        Self {
            device,
            queue,
            bodies,
            curves,
            uniforms,
            empty_tables,
            texture,
            view,
            count: recording.shapes().len() as u32,
        }
    }

    fn capture(
        &self,
        pipeline: &wgpu::RenderPipeline,
        segments: u32,
        values: &[f32; UNIFORM_FLOATS],
    ) -> Vec<u8> {
        self.queue
            .write_buffer(&self.uniforms, 0, bytemuck::cast_slice(values));
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: self.uniforms.as_entire_binding(),
            }],
        });
        let tables = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(1),
            entries: &[1, 2, 3].map(|binding| wgpu::BindGroupEntry {
                binding,
                resource: self.empty_tables.as_entire_binding(),
            }),
        });
        let indices: Vec<u32> = strip_index_pattern(segments).collect();
        let index = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(&indices),
                usage: wgpu::BufferUsages::INDEX,
            });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.set_bind_group(1, &tables, &[]);
            pass.set_vertex_buffer(0, self.bodies.slice(..));
            pass.set_vertex_buffer(1, self.curves.slice(..));
            pass.set_index_buffer(index.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..indices.len() as u32, 0, 0..self.count);
        }
        self.queue.submit([encoder.finish()]);
        support::read_texture(&self.device, &self.queue, &self.texture)
    }

    fn assert_matches(
        &self,
        reference: &wgpu::RenderPipeline,
        current: &wgpu::RenderPipeline,
        segments: u32,
        values: &[f32; UNIFORM_FLOATS],
    ) {
        let expected = self.capture(reference, segments, values);
        let actual = self.capture(current, segments, values);
        assert!(
            support::distinct_colors(&expected) > 16,
            "empty reference scene"
        );
        let differing = expected.iter().zip(&actual).filter(|(a, b)| a != b).count();
        assert_eq!(
            differing, 0,
            "arc pixels changed under placement {values:?}"
        );
    }
}

/// The viewport uniform: the viewport and its offset, the identity segment
/// transform (forward, translation, quad margin, inverse, vertex origin),
/// then the placement, its identity turn last.
fn placement(scale: f32, offset: [f32; 2], clipped: bool) -> [f32; UNIFORM_FLOATS] {
    let mut values = [0.0f32; UNIFORM_FLOATS];
    values[..4].copy_from_slice(&[SIDE as f32, SIDE as f32, 4.125, 7.75]);
    values[4..8].copy_from_slice(&[1.0, 0.0, 0.0, 1.0]);
    values[12..16].copy_from_slice(&[1.0, 0.0, 0.0, 1.0]);
    values[20..24].copy_from_slice(&[
        offset[0],
        offset[1],
        scale,
        f32::from_bits(if clipped { 2 } else { 0 }),
    ]);
    values[24..28].copy_from_slice(&[17.25, 12.375, 125.0, 121.0]);
    values[30] = 1.0;
    values[52..56].copy_from_slice(&[1.0, 0.0, 0.0, 1.0]);
    values
}

#[test]
fn arc_pixels_are_independent_of_strip_tessellation() {
    let _lock = support::gpu_test_lock();
    let raster = ArcRaster::new(&arcs());
    let values = placement(1.25, [0.37, -0.19], true);
    let mut reference = None;
    for segments in [1, 2, 4, 8] {
        let pipeline = pipeline(&raster.device, SHAPE_WGSL, segments, -1);
        let pixels = raster.capture(&pipeline, segments, &values);
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|rgba| rgba[3] != 0)
                .count()
                > 2_000
        );
        if let Some(expected) = &reference {
            assert!(
                pixels == *expected,
                "{segments} segments changed the same analytic arcs"
            );
        } else {
            reference = Some(pixels);
        }
    }
}

fn reference_source() -> String {
    let start = SHAPE_WGSL
        .find("fn sdf_arc_band(")
        .expect("arc distance function");
    let body = SHAPE_WGSL[start..].find('{').expect("arc function body") + start;
    let mut depth = 0;
    let end = SHAPE_WGSL[body..]
        .char_indices()
        .find_map(|(index, ch)| {
            match ch {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            (depth == 0).then_some(body + index + 1)
        })
        .expect("closed arc function body");
    let mut source = SHAPE_WGSL.to_owned();
    source.replace_range(
        start..end,
        include_str!("fixtures/arc_distance_reference.wgsl"),
    );
    source
}

fn boundary_arcs() -> CommandRecording {
    let mut scope_recording = CommandRecording::default();
    let mut scope =
        DrawScopeDefault::new(Size::new(SIDE as f32, SIDE as f32), &mut scope_recording);
    for (row, cap) in [StrokeCap::Butt, StrokeCap::Round, StrokeCap::Square]
        .into_iter()
        .enumerate()
    {
        for (column, width) in [0.37, 1.0, 7.25, 24.0].into_iter().enumerate() {
            for (delta, alpha) in [(-0.0001, 0.31), (0.0, 0.53), (0.0001, 0.79)] {
                scope.draw_arc(
                    Brush::solid(Color(0.23, 0.61, 0.89, alpha)),
                    Point::new(
                        25.0 + column as f32 * 31.0,
                        25.5 + row as f32 * 40.0 + delta,
                    ),
                    13.0,
                    0.0,
                    std::f32::consts::PI,
                    Stroke::new(width).with_cap(cap),
                );
            }
        }
    }
    scope.finish();
    scope_recording
}

#[test]
fn arc_coverage_matches_the_frozen_distance_function() {
    let _lock = support::gpu_test_lock();
    let recording = boundary_arcs();
    let raster = ArcRaster::new(&recording);
    let frozen = reference_source();
    let segments = recording
        .shapes()
        .iter()
        .map(|record| record.band_segments())
        .max()
        .unwrap();
    for kind in [-1, 2] {
        let reference = pipeline(&raster.device, &frozen, segments, kind);
        let current = pipeline(&raster.device, SHAPE_WGSL, segments, kind);
        for scale in [0.75, 1.0, 1.25, 2.0] {
            for clipped in [false, true] {
                let values = placement(scale, [0.375, 25.75 / scale - 25.5], clipped);
                raster.assert_matches(&reference, &current, segments, &values);
            }
        }
    }
}

fn tiny_arcs() -> CommandRecording {
    const GRID: usize = 24;
    let canvas = SIDE as f32 * 20.0;
    let mut scope_recording = CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(canvas, canvas), &mut scope_recording);
    for index in 0..GRID * GRID {
        let (row, column) = (index / GRID, index % GRID);
        scope.draw_arc(
            Brush::solid(Color(
                0.2 + (index % 7) as f32 * 0.1,
                0.3 + (index % 5) as f32 * 0.12,
                0.9 - (index % 3) as f32 * 0.2,
                0.6 + (index % 4) as f32 * 0.1,
            )),
            Point::new(70.0 + column as f32 * 131.0, 70.0 + row as f32 * 131.0),
            12.0 + (index % 9) as f32,
            index as f32 * 0.37,
            0.6 + (index % 6) as f32 * 0.35,
            Stroke::new(2.0 + (index % 3) as f32)
                .with_cap([StrokeCap::Butt, StrokeCap::Round, StrokeCap::Square][index % 3]),
        );
    }
    scope.finish();
    let recording = scope_recording;
    assert!(
        recording
            .shapes()
            .iter()
            .filter(cranpose_ui_graphics::ShapeRecord::is_banded)
            .count()
            > GRID * GRID / 2
    );
    recording
}

#[test]
fn arc_band_bounds_preserve_the_original_coverage() {
    let _lock = support::gpu_test_lock();
    let raster = ArcRaster::new(&arcs());
    let mut replaced = 0;
    let reference: String = SHAPE_WGSL
        .lines()
        .map(|line| {
            if line.starts_with("const BAND_MARGIN:") {
                replaced += 1;
                "const BAND_MARGIN: f32 = 2.0;\n".to_owned()
            } else if line.trim().starts_with("let width = select(half_width,") {
                replaced += 1;
                "let width = half_width;\n".to_owned()
            } else {
                format!("{line}\n")
            }
        })
        .collect();
    assert_eq!(replaced, 2);
    for segments in [1, 2, 8] {
        let reference_pipeline = pipeline(&raster.device, &reference, segments, -1);
        let current = pipeline(&raster.device, SHAPE_WGSL, segments, -1);
        for scale in [0.25, 0.75, 1.0, 1.25, 2.75] {
            for clipped in [false, true] {
                let values = placement(scale, [0.37, -0.19], clipped);
                raster.assert_matches(&reference_pipeline, &current, segments, &values);
            }
        }
    }
}

#[test]
fn strips_at_a_fraction_of_the_recorded_scale_cover_their_arcs_as_quads_do() {
    let _lock = support::gpu_test_lock();
    let raster = ArcRaster::new(&tiny_arcs());
    let quads = SHAPE_WGSL
        .replace(
            "override SHAPE_BANDS: bool = true;",
            "override SHAPE_BANDS: bool = false;",
        )
        .replace(
            "override DRAWS_BANDS: bool = true;",
            "override DRAWS_BANDS: bool = false;",
        );
    assert_ne!(quads, SHAPE_WGSL);
    for segments in [2, 8] {
        let reference = pipeline(&raster.device, &quads, segments, -1);
        let current = pipeline(&raster.device, SHAPE_WGSL, segments, -1);
        for scale in [0.05, 0.1, 0.25] {
            let values = placement(scale, [0.37, -0.19], false);
            raster.assert_matches(&reference, &current, segments, &values);
        }
    }
}
