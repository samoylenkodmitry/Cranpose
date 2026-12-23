// The pipeline of fallback triangles, used while a shape pipeline compiles.

use std::sync::Arc;

use super::MeshVertex;
use crate::{fixed_pipeline::FixedPipelineJob, instant_triangles::InstantBlend, render::PassDepth};

pub(crate) const MESH_FALLBACK_PIPELINES: [&str; 6] = [
    "mesh/fallback",
    "mesh/fallback/depth",
    "mesh/fallback/src",
    "mesh/fallback/src/depth",
    "mesh/fallback/dst-out",
    "mesh/fallback/dst-out/depth",
];

/// The place in [`MESH_FALLBACK_PIPELINES`] of the pipeline for shapes that
/// blend with `blend`, in a pass with a depth buffer or not.
pub(crate) fn mesh_slot(depth: PassDepth, blend: InstantBlend) -> usize {
    blend.index() * 2 + depth.index()
}

const MESH_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Unorm8x4];

/// The creation of the fallback pipeline that writes `format` with `blend`, in
/// a pass with the depth pre-pass's buffer when `depth`.
pub(crate) fn mesh_pipeline_job(
    device: &Arc<wgpu::Device>,
    cache: Option<wgpu::PipelineCache>,
    format: wgpu::TextureFormat,
    (depth, blend): (PassDepth, InstantBlend),
) -> FixedPipelineJob {
    let device = Arc::clone(device);
    Box::new(move || {
        let module = crate::shaders::MESH_FALLBACK.device_module(&device, "Mesh Fallback Shader");
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Mesh Fallback Layout"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        crate::render::create_render_pipeline_logged(
            &device,
            cache.as_ref(),
            MESH_FALLBACK_PIPELINES[mesh_slot(depth, blend)],
            wgpu::RenderPipelineDescriptor {
                label: Some("Mesh Fallback Pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_mesh"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<MeshVertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &MESH_ATTRIBUTES,
                    })],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs_mesh"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend.blend_state()),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    strip_index_format: Some(wgpu::IndexFormat::Uint16),
                    ..wgpu::PrimitiveState::default()
                },
                depth_stencil: depth.overlay_state(),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            },
        )
    })
}
