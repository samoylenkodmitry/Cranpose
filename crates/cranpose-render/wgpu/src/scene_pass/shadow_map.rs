// The shadow map of a scene: the depth of its shadow casters as its light sees them, the
// soft-shadow min/max depth mip chain, and the bind groups through which surfaces and mip
// reduction passes read them.

use super::{DEPTH_FORMAT, SHADOW_MAP_SIZE, ScenePipelineParts};
use crate::frame_graph::{FrameCommandRecorder, UniformUpload};

const SHADOW_BOUNDS_SIZE: u32 = 256;
pub(crate) const SHADOW_BOUNDS_MIPS: usize = 9;
pub(super) const SHADOW_BOUNDS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

// Pipelines that build the soft-shadow min/max depth mip chain.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShadowBoundsPipeline {
    First,
    Mip,
}

impl ShadowBoundsPipeline {
    pub(crate) const ALL: [Self; 2] = [Self::First, Self::Mip];

    pub(super) fn record_label(self) -> &'static str {
        match self {
            Self::First => "scene/shadow-bounds-first",
            Self::Mip => "scene/shadow-bounds-mip",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::First => "Scene Shadow Bounds First Pipeline",
            Self::Mip => "Scene Shadow Bounds Mip Pipeline",
        }
    }

    pub(super) fn fragment_entry(self) -> &'static str {
        match self {
            Self::First => "shadow_bounds_first_fs",
            Self::Mip => "shadow_bounds_mip_fs",
        }
    }
}

/// The two ways a surface reads the shadow map: compared with its own depth
/// and filtered, and as the depth of the nearest caster, which the search
/// for a soft shadow's casters reads. The map is bound once for each, as
/// GLSL samples a texture with one sampler.
pub(super) struct ShadowSamplers {
    pub(super) compare: wgpu::Sampler,
    pub(super) depth: wgpu::Sampler,
}

/// The depth of a scene's shadow casters as its light sees them.
pub(crate) struct ShadowMap {
    pub(crate) view: wgpu::TextureView,
    pub(crate) group: wgpu::BindGroup,
    pub(crate) bounds_mips: [wgpu::TextureView; SHADOW_BOUNDS_MIPS],
    pub(crate) bounds_first_group: wgpu::BindGroup,
    pub(crate) bounds_mip_groups: [wgpu::BindGroup; SHADOW_BOUNDS_MIPS - 1],
}

/// A shadow map binding of the scene's shadow bind group, which the shader
/// reads as `sample_type`.
pub(super) fn shadow_map_entry(
    binding: u32,
    sample_type: wgpu::TextureSampleType,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

pub(super) fn shadow_bounds_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Scene Shadow Bounds Source Layout"),
        entries: &[
            shadow_map_entry(0, wgpu::TextureSampleType::Float { filterable: false }),
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                count: None,
            },
        ],
    })
}

pub(super) fn depth_texture(
    device: &wgpu::Device,
    label: &'static str,
    side: u32,
) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

pub(super) fn no_shadow_bounds_view(device: &wgpu::Device) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("Scene No Shadow Bounds"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SHADOW_BOUNDS_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

fn shadow_bounds_group(
    device: &wgpu::Device,
    (layout, sampler): (&wgpu::BindGroupLayout, &wgpu::Sampler),
    label: &'static str,
    view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

pub(super) fn shadow_group(
    device: &wgpu::Device,
    (layout, samplers): (&wgpu::BindGroupLayout, &ShadowSamplers),
    (view, bounds_view): (&wgpu::TextureView, &wgpu::TextureView),
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Scene Shadow Map Bind Group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&samplers.compare),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(&samplers.depth),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(bounds_view),
            },
        ],
    })
}

pub(super) fn create_shadow_map(device: &wgpu::Device, parts: &ScenePipelineParts) -> ShadowMap {
    let view = depth_texture(device, "Scene Shadow Map", SHADOW_MAP_SIZE);
    let bounds_texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Scene Shadow Bounds Mips"),
        size: wgpu::Extent3d {
            width: SHADOW_BOUNDS_SIZE,
            height: SHADOW_BOUNDS_SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: SHADOW_BOUNDS_MIPS as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: SHADOW_BOUNDS_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let bounds_view = bounds_texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bounds_mips = std::array::from_fn(|level| {
        bounds_texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("Scene Shadow Bounds Mip View"),
            base_mip_level: level as u32,
            mip_level_count: Some(1),
            ..wgpu::TextureViewDescriptor::default()
        })
    });
    let bounds_first_group = shadow_bounds_group(
        device,
        (&parts.shadow_bounds_layout, &parts.shadow_samplers.depth),
        "Scene Shadow Bounds First Bind Group",
        &view,
    );
    let bounds_mip_groups = std::array::from_fn(|level| {
        shadow_bounds_group(
            device,
            (&parts.shadow_bounds_layout, &parts.shadow_samplers.depth),
            "Scene Shadow Bounds Mip Bind Group",
            &bounds_mips[level],
        )
    });
    let group = shadow_group(
        device,
        (&parts.shadow_layout, &parts.shadow_samplers),
        (&view, &bounds_view),
    );
    ShadowMap {
        view,
        group,
        bounds_mips,
        bounds_first_group,
        bounds_mip_groups,
    }
}

pub(crate) fn encode_shadow_bounds<C: FrameCommandRecorder>(
    recorder: &mut C,
    map: &ShadowMap,
    (first_pipeline, mip_pipeline): (&wgpu::RenderPipeline, &wgpu::RenderPipeline),
    uniform: &UniformUpload,
) {
    let mut encode_level = |label: &'static str,
                            target: &wgpu::TextureView,
                            pipeline: &wgpu::RenderPipeline,
                            source_group: &wgpu::BindGroup| {
        let color_ops = wgpu::Operations {
            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            store: wgpu::StoreOp::Store,
        };
        let mut pass = recorder.begin_timed_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: color_ops,
            })],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, source_group, &[]);
        pass.set_bind_group(1, &uniform.bind_group, &[uniform.offset]);
        pass.draw(0..4, 0..1);
    };
    encode_level(
        "Scene Shadow Bounds First",
        &map.bounds_mips[0],
        first_pipeline,
        &map.bounds_first_group,
    );
    for level in 1..SHADOW_BOUNDS_MIPS {
        encode_level(
            "Scene Shadow Bounds Mip",
            &map.bounds_mips[level],
            mip_pipeline,
            &map.bounds_mip_groups[level - 1],
        );
    }
}
