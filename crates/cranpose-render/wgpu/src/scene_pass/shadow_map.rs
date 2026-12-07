// The shadow map of a scene: the depth of its shadow casters as its light sees them, and the bind
// group through which the surfaces read it, plus the optional half-resolution soft-shadow mask
// targets cached by size.

use super::{DEPTH_FORMAT, SCENE_DEPTH_FORMAT, SHADOW_MAP_SIZE, ScenePipelineParts};

const MAX_HALF_MASKS: usize = 8;
const HALF_MASK_IDLE_FRAMES: u8 = 4;

/// The two ways a surface reads the shadow map: compared with its own depth
/// and filtered, and as the depth of the nearest caster, which the search
/// for a soft shadow's casters reads. The map is bound once for each, as
/// GLSL samples a texture with one sampler.
pub(super) struct ShadowSamplers {
    pub(super) compare: wgpu::Sampler,
    pub(super) depth: wgpu::Sampler,
}

// Layouts owned exclusively by masked soft-shadow pipelines so plain and
// hard-shadow scenes create no extra bindings or mask resources.
pub(super) struct SoftShadowMaskParts {
    pub(super) shadow_layout: wgpu::BindGroupLayout,
    pub(super) surface_layout: wgpu::PipelineLayout,
    pub(super) shaded_layout: wgpu::PipelineLayout,
}

pub(crate) struct HalfShadowMask {
    pub(crate) size: (u32, u32),
    pub(crate) color_view: wgpu::TextureView,
    pub(crate) depth_view: wgpu::TextureView,
    pub(crate) scene_group: wgpu::BindGroup,
    idle: u8,
}

/// The depth of a scene's shadow casters as its light sees them.
pub(crate) struct ShadowMap {
    pub(crate) view: wgpu::TextureView,
    pub(crate) group: wgpu::BindGroup,
    half_masks: Vec<HalfShadowMask>,
}

impl ShadowMap {
    pub(crate) fn half_mask(&self, size: (u32, u32)) -> Option<&HalfShadowMask> {
        let size = (size.0.max(1), size.1.max(1));
        self.half_masks.iter().find(|mask| mask.size == size)
    }

    pub(super) fn tick_half_masks(&mut self) {
        for mask in &mut self.half_masks {
            mask.idle = mask.idle.saturating_add(1);
        }
        self.half_masks
            .retain(|mask| mask.idle <= HALF_MASK_IDLE_FRAMES);
    }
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ShadowLayoutKind {
    Base,
    WithHalfMask,
}

pub(super) fn shadow_bind_group_layout(
    device: &wgpu::Device,
    label: &'static str,
    kind: ShadowLayoutKind,
) -> wgpu::BindGroupLayout {
    let base = [
        shadow_map_entry(0, wgpu::TextureSampleType::Depth),
        wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
            count: None,
        },
        shadow_map_entry(2, wgpu::TextureSampleType::Float { filterable: false }),
        wgpu::BindGroupLayoutEntry {
            binding: 3,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
            count: None,
        },
    ];
    let with_extra = [
        base[0],
        base[1],
        base[2],
        base[3],
        shadow_map_entry(4, wgpu::TextureSampleType::Float { filterable: false }),
    ];
    let entries: &[wgpu::BindGroupLayoutEntry] = match kind {
        ShadowLayoutKind::Base => &base,
        ShadowLayoutKind::WithHalfMask => &with_extra,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries,
    })
}

pub(super) fn create_soft_shadow_mask_parts(
    device: &wgpu::Device,
    texture_layout: &wgpu::BindGroupLayout,
    uniform_layout: &wgpu::BindGroupLayout,
) -> SoftShadowMaskParts {
    let shadow_layout = shadow_bind_group_layout(
        device,
        "Scene Soft Shadow Mask Bind Group Layout",
        ShadowLayoutKind::WithHalfMask,
    );
    let surface_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Scene Soft Shadow Surface Pipeline Layout"),
        bind_group_layouts: &[
            Some(texture_layout),
            Some(uniform_layout),
            Some(&shadow_layout),
            Some(texture_layout),
        ],
        immediate_size: 0,
    });
    let shaded_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Scene Soft Shadow Shaded Pipeline Layout"),
        bind_group_layouts: &[
            Some(texture_layout),
            Some(uniform_layout),
            Some(&shadow_layout),
            Some(uniform_layout),
        ],
        immediate_size: 0,
    });
    SoftShadowMaskParts {
        shadow_layout,
        surface_layout,
        shaded_layout,
    }
}

pub(super) fn create_shadow_samplers(device: &wgpu::Device) -> ShadowSamplers {
    ShadowSamplers {
        compare: device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Scene Shadow Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..wgpu::SamplerDescriptor::default()
        }),
        depth: device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Scene Shadow Depth Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..wgpu::SamplerDescriptor::default()
        }),
    }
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
            texture_binding_view_dimension: None,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

pub(super) fn shadow_group(
    device: &wgpu::Device,
    (layout, samplers): (&wgpu::BindGroupLayout, &ShadowSamplers),
    view: &wgpu::TextureView,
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
        ],
    })
}

fn soft_mask_shadow_group(
    device: &wgpu::Device,
    (layout, samplers): (&wgpu::BindGroupLayout, &ShadowSamplers),
    (view, mask_view): (&wgpu::TextureView, &wgpu::TextureView),
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Scene Soft Shadow Mask Bind Group"),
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
                resource: wgpu::BindingResource::TextureView(mask_view),
            },
        ],
    })
}

pub(super) fn create_shadow_map(device: &wgpu::Device, parts: &ScenePipelineParts) -> ShadowMap {
    let view = depth_texture(device, "Scene Shadow Map", SHADOW_MAP_SIZE);
    let group = shadow_group(
        device,
        (&parts.shadow_layout, &parts.shadow_samplers),
        &view,
    );
    ShadowMap {
        view,
        group,
        half_masks: Vec::new(),
    }
}

pub(super) fn ensure_half_mask(
    device: &wgpu::Device,
    parts: &ScenePipelineParts,
    map: &mut ShadowMap,
    format: wgpu::TextureFormat,
    size: (u32, u32),
) {
    let size = (size.0.max(1), size.1.max(1));
    if let Some(existing) = map.half_masks.iter_mut().find(|mask| mask.size == size) {
        existing.idle = 0;
        return;
    }
    if map.half_masks.len() >= MAX_HALF_MASKS
        && let Some((evict, _)) = map
            .half_masks
            .iter()
            .enumerate()
            .max_by_key(|(_, mask)| mask.idle)
    {
        map.half_masks.swap_remove(evict);
    }
    let extent = wgpu::Extent3d {
        width: size.0,
        height: size.1,
        depth_or_array_layers: 1,
    };
    let color_view = device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("Scene Half Shadow Mask"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            texture_binding_view_dimension: None,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("Scene Half Shadow Depth"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            texture_binding_view_dimension: None,
            format: SCENE_DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default());
    let soft = parts.soft_mask(device);
    let scene_group = soft_mask_shadow_group(
        device,
        (&soft.shadow_layout, &parts.shadow_samplers),
        (&map.view, &color_view),
    );
    map.half_masks.push(HalfShadowMask {
        size,
        color_view,
        depth_view,
        scene_group,
        idle: 0,
    });
}
