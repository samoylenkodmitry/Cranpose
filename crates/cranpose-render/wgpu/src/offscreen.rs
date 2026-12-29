use std::cell::OnceCell;

use crate::{
    gpu_memory_budget::GpuMemoryBudget, gpu_stats::FrameStats, idle_pool::IdlePool, retired::Owner,
};

/// Bytes one pixel of a composition target holds: every renderer composites
/// in an 8-bit format.
pub const COMPOSITION_BYTES_PER_PIXEL: u64 = 4;

/// The format a renderer composites in: the presentable image's own 8-bit
/// format, so a frame draws straight into the image it presents, or
/// `Rgba8Unorm` beside any other display format.
pub(crate) fn composition_format(display: wgpu::TextureFormat) -> wgpu::TextureFormat {
    match display.remove_srgb_suffix() {
        format @ (wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm) => format,
        _ => wgpu::TextureFormat::Rgba8Unorm,
    }
}

pub(crate) fn create_2d_texture(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    usage: wgpu::TextureUsages,
    label: Option<&str>,
) -> wgpu::Texture {
    device.create_texture(&crate::texture_2d_descriptor(
        label,
        (width, height),
        format,
        usage,
    ))
}

#[doc(hidden)]
pub fn offscreen_render_target_for_tests(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    label: &str,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = create_2d_texture(
        device,
        wgpu::TextureFormat::Rgba8Unorm,
        width,
        height,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        Some(label),
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

pub(crate) struct OffscreenTarget {
    pub view: wgpu::TextureView,
    pub width: u32,
    pub height: u32,
    bytes_per_pixel: u64,
    cached_bind_group: OnceCell<wgpu::BindGroup>,
    // the size of a transparent input the target stands in for as one texel
    stands_for: Option<(u32, u32)>,
    owner: Owner,
}

impl OffscreenTarget {
    pub(crate) fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        Self::new_labeled(device, format, width, height, "Offscreen Target")
    }

    pub(crate) fn new_labeled(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        label: &'static str,
    ) -> Self {
        let texture = create_2d_texture(
            device,
            format,
            width,
            height,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            Some(label),
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            view,
            width,
            height,
            bytes_per_pixel: crate::frame_graph::texture_format_bytes_per_pixel(format),
            cached_bind_group: OnceCell::new(),
            stands_for: None,
            owner: Owner::of_texture(&texture),
        }
    }

    pub(crate) fn texture(&self) -> &wgpu::Texture {
        self.view.texture()
    }

    // The size in pixels the target stands for as a shader's input: its
    // own, or that of the transparent input it stands in for.
    pub(crate) fn input_size(&self) -> (f32, f32) {
        let (width, height) = self.stands_for.unwrap_or((self.width, self.height));
        (width as f32, height as f32)
    }

    // A target that reads the pixels of `self` and stands in for a
    // transparent input of `texels`.
    pub(crate) fn standing_in_for(&self, texels: (u32, u32)) -> Self {
        Self {
            view: self.view.clone(),
            width: self.width,
            height: self.height,
            bytes_per_pixel: self.bytes_per_pixel,
            cached_bind_group: OnceCell::new(),
            stands_for: Some(texels),
            owner: self.owner.clone(),
        }
    }

    pub(crate) fn format(&self) -> wgpu::TextureFormat {
        self.texture().format()
    }

    pub(crate) fn matches_size(&self, width: u32, height: u32) -> bool {
        self.width == width && self.height == height
    }

    pub(crate) fn cached_bind_group(&self) -> Option<&wgpu::BindGroup> {
        self.cached_bind_group.get()
    }

    pub(crate) fn get_or_create_bind_group(
        &self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
    ) -> &wgpu::BindGroup {
        self.cached_bind_group.get_or_init(|| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Offscreen Texture Bind Group (cached)"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&self.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                ],
            })
        })
    }

    /// Wraps a swapchain image as the frame's root target so the scene
    /// renders into it directly, with no composition copy behind it.
    pub(crate) fn from_surface(texture: wgpu::Texture, view: wgpu::TextureView) -> Self {
        let width = texture.width();
        let height = texture.height();
        let format = texture.format().remove_srgb_suffix();
        Self {
            view,
            width,
            height,
            bytes_per_pixel: crate::frame_graph::texture_format_bytes_per_pixel(format),
            cached_bind_group: OnceCell::new(),
            stands_for: None,
            // The canvas owns its image.
            owner: Owner::none(),
        }
    }

    // Whether the target is the drawing buffer of a WebGL canvas, the one page
    // of the web that no shader samples. It has no depth and takes none.
    pub(crate) fn is_webgl_canvas(&self) -> bool {
        cfg!(target_arch = "wasm32")
            && !self
                .texture()
                .usage()
                .contains(wgpu::TextureUsages::TEXTURE_BINDING)
    }
}

pub(crate) struct OffscreenPool {
    available: IdlePool<OffscreenTarget>,
    format: wgpu::TextureFormat,
    max_texture_dim: u32,
    max_bytes: u64,
}

const MAX_POOLED_TARGETS: usize = 64;

/// The targets the pool keeps once the frame after the one that handed them
/// back has passed. A frame's targets serve the next frame's requests of
/// their sizes however many there are; older ones serve a later return to
/// a size. In the gauntlet at tier 12 on a Mate 20 X, the first frame kept
/// 96 layer surfaces and the cache gave back 90 of them within ten frames:
/// the pool held 64 of them, 4 MiB, and the next 90 frames took none back.
/// Most later reuses took one of the 16 most recently pooled targets. The
/// GL memory Android reports for the process stays at its peak, so a target
/// no frame takes back costs memory for the rest of the run.
const MAX_IDLE_TARGETS: usize = 16;

fn target_bytes(width: u32, height: u32, bytes_per_pixel: u64) -> u64 {
    u64::from(width) * u64::from(height) * bytes_per_pixel
}

impl OffscreenPool {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        Self {
            available: IdlePool::default(),
            format,
            max_texture_dim: device.limits().max_texture_dimension_2d,
            max_bytes: GpuMemoryBudget::default().bytes(),
        }
    }

    #[cfg(test)]
    fn new_with_limit(format: wgpu::TextureFormat, max_texture_dim: u32) -> Self {
        Self {
            available: IdlePool::default(),
            format,
            max_texture_dim,
            max_bytes: GpuMemoryBudget::default().bytes(),
        }
    }

    pub(crate) fn set_budget_bytes(&mut self, max_bytes: u64) {
        self.max_bytes = max_bytes;
    }

    pub(crate) fn trim_to_bytes(&mut self, max_bytes: u64) {
        let bytes_per_pixel = self.bytes_per_pixel();
        self.available.trim_to_bytes(max_bytes, |t| {
            target_bytes(t.width, t.height, bytes_per_pixel)
        });
    }

    pub(crate) fn max_texture_dim(&self) -> u32 {
        self.max_texture_dim
    }

    pub(crate) fn pool_size(&self) -> usize {
        self.available.len()
    }

    pub(crate) fn estimated_bytes(&self) -> usize {
        self.available
            .iter()
            .map(|t| {
                (t.width as u64)
                    .saturating_mul(t.height as u64)
                    .saturating_mul(t.bytes_per_pixel) as usize
            })
            .sum()
    }

    pub(crate) fn acquire(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        stats: Option<&FrameStats>,
    ) -> OffscreenTarget {
        let width = width.min(self.max_texture_dim).max(1);
        let height = height.min(self.max_texture_dim).max(1);
        if let Some(target) = self.available.take(|t| t.matches_size(width, height)) {
            if let Some(s) = stats {
                s.record_offscreen_acquire(width, height, self.format, false);
            }
            target
        } else {
            if let Some(s) = stats {
                s.record_offscreen_acquire(width, height, self.format, true);
            }
            OffscreenTarget::new(device, self.format, width, height)
        }
    }

    pub(crate) fn release(&mut self, target: OffscreenTarget) {
        let bytes_per_pixel = self.bytes_per_pixel();
        self.available
            .put(target, MAX_POOLED_TARGETS, self.max_bytes, |t| {
                target_bytes(t.width, t.height, bytes_per_pixel)
            });
    }

    pub(crate) fn end_frame(&mut self) {
        self.available.end_frame_keeping(MAX_IDLE_TARGETS);
    }

    // forwards on purpose: encapsulates private `available` IdlePool for hide/memory-warning trim
    pub(crate) fn clear(&mut self) {
        self.available.clear();
    }

    fn bytes_per_pixel(&self) -> u64 {
        crate::frame_graph::texture_format_bytes_per_pixel(self.format)
    }

    pub(crate) fn texture_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Effect Texture Bind Group Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        })
    }

    pub(crate) fn uniform_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        // A runtime shader's vertex stage reads its quad placement.
        dynamic_uniform_layout(
            device,
            "Effect Uniform Bind Group Layout",
            wgpu::ShaderStages::VERTEX_FRAGMENT,
        )
    }
}

// A layout of one uniform buffer that the stages in `visibility` read at a
// dynamic offset.
pub(crate) fn dynamic_uniform_layout(
    device: &wgpu::Device,
    label: &'static str,
    visibility: wgpu::ShaderStages,
) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: None,
            },
            count: None,
        }],
    })
}

#[cfg(test)]
#[path = "tests/offscreen_tests.rs"]
mod tests;
