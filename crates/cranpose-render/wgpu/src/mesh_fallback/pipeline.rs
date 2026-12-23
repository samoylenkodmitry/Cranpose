// The pipeline of fallback triangles, used while a shape pipeline compiles.

use std::sync::Arc;

use super::MeshVertex;
use crate::{fixed_pipeline::FixedPipelineJob, render::PassDepth};

const MESH_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Unorm8x4];

/// The creation of the fallback pipeline for targets of `format`, in a
/// pass with the depth pre-pass's buffer when `depth`.
pub(crate) fn mesh_pipeline_job(
    device: &Arc<wgpu::Device>,
    cache: Option<wgpu::PipelineCache>,
    format: wgpu::TextureFormat,
    depth: PassDepth,
) -> FixedPipelineJob {
    let device = Arc::clone(device);
    Box::new(move || {
        let module = crate::shaders::MESH_FALLBACK.device_module(&device, "Mesh Fallback Shader");
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Mesh Fallback Layout"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let tag = match depth {
            PassDepth::On => "mesh/fallback/depth",
            PassDepth::Off => "mesh/fallback",
        };
        crate::render::create_render_pipeline_logged(
            &device,
            cache.as_ref(),
            tag,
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
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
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
