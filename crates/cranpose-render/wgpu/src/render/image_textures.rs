use cranpose_core::collections::bounded_lru::BoundedLruCache;
use cranpose_ui_graphics::{ImageBitmap, ImageSampling};

use super::{
    FrameUploads, ImageBinding, MAX_TEXTURE_CACHE_ITEMS,
    image_draws::{CachedImageTexture, ImageBindGroups},
};

const MAX_IMAGE_TEXTURE_CACHE_BYTES: usize = 256 * 1024 * 1024;
const MAX_EXTERNAL_TEXTURE_BINDINGS: usize = 8;
// Long enough to keep looping animations (such as 32-frame GIFs) hot while
// promptly reclaiming one-shot dynamic text/image textures.
const IMAGE_TEXTURE_IDLE_FRAMES: u64 = 45;

// The renderer's uploaded image textures, each keyed by its image id and
// held to a byte budget, and the bindings of the external textures draws
// sample in place.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct SharedImageTextures {
    pub(super) bind_group_layout: wgpu::BindGroupLayout,
    pub(super) entries: Vec<(u64, CachedImageTexture)>,
}

pub(crate) struct ImageTextures {
    cache: BoundedLruCache<u64, CachedImageTexture>,
    bytes: usize,
    frame: u64,
    external: BoundedLruCache<u64, ImageBindGroups>,
}

impl ImageTextures {
    pub(super) fn new() -> Self {
        Self {
            cache: BoundedLruCache::with_capacity_at_least_one(MAX_TEXTURE_CACHE_ITEMS),
            bytes: 0,
            frame: 0,
            external: BoundedLruCache::with_capacity_at_least_one(MAX_EXTERNAL_TEXTURE_BINDINGS),
        }
    }

    // The binding of the kept image `id`.
    fn kept(&mut self, id: u64, sampling: ImageSampling) -> Option<ImageBinding> {
        let entry = self.cache.get_mut(&id)?;
        let last_used = std::mem::replace(&mut entry.last_used_frame, self.frame);
        Some(ImageBinding {
            repeats: last_used == self.frame,
            ..entry.bind_groups.binding(sampling)
        })
    }

    // Keeps `texture` for image `id`, then evicts the least recently drawn
    // textures while the cache holds more than its byte budget and more than
    // one texture.
    fn insert(&mut self, id: u64, mut texture: CachedImageTexture) {
        texture.last_used_frame = self.frame;
        let bytes = texture.bytes;
        if let Some(replaced) = self.cache.put(id, texture) {
            self.bytes = self.bytes.saturating_sub(replaced.bytes);
        }
        self.bytes += bytes;
        while self.bytes > MAX_IMAGE_TEXTURE_CACHE_BYTES && self.cache.len() > 1 {
            let Some((_, evicted)) = self.cache.pop_lru() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(evicted.bytes);
        }
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes as u64
    }

    pub(crate) fn end_frame(&mut self) {
        self.frame = self.frame.saturating_add(1);
        while let Some((_, oldest)) = self.cache.peek_lru() {
            if self.frame.saturating_sub(oldest.last_used_frame) <= IMAGE_TEXTURE_IDLE_FRAMES {
                break;
            }
            let Some((_, evicted)) = self.cache.pop_lru() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(evicted.bytes);
        }
    }

    pub(crate) fn trim_to_bytes(&mut self, max_bytes: u64) {
        let limit = usize::try_from(max_bytes).unwrap_or(usize::MAX);
        while self.bytes > limit && !self.cache.is_empty() {
            let Some((_, evicted)) = self.cache.pop_lru() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(evicted.bytes);
        }
    }

    fn external(&mut self, key: u64) -> Option<&ImageBindGroups> {
        self.external.get(&key)
    }

    fn insert_external(&mut self, key: u64, bind_groups: ImageBindGroups) {
        self.external.put(key, bind_groups);
    }

    pub(super) fn len(&self) -> usize {
        self.cache.len()
    }

    pub(super) fn capacity(&self) -> usize {
        self.cache.cap().get()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn snapshot(
        &self,
        bind_group_layout: &wgpu::BindGroupLayout,
    ) -> Option<SharedImageTextures> {
        if self.cache.is_empty() {
            return None;
        }
        let entries = self
            .cache
            .iter()
            .map(|(&id, cached)| (id, cached.clone()))
            .collect();
        Some(SharedImageTextures {
            bind_group_layout: bind_group_layout.clone(),
            entries,
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn from_shared(entries: Vec<(u64, CachedImageTexture)>) -> Self {
        let mut textures = Self::new();
        for (id, cached) in entries.into_iter().rev() {
            textures.insert(id, cached);
        }
        textures
    }

    /// The binding a draw of `image` sampled by `sampling` takes, uploading
    /// the image the first time a draw needs it.
    pub(crate) fn binding(
        &mut self,
        image: &ImageBitmap,
        sampling: ImageSampling,
        upload: &mut FrameUploads<'_>,
    ) -> Result<ImageBinding, String> {
        if image.format() == cranpose_ui_graphics::ImagePixelFormat::External {
            return self.external_binding(image, sampling, upload);
        }
        if let Some(kept) = self.kept(image.id(), sampling) {
            return Ok(kept);
        }

        let size = wgpu::Extent3d {
            width: image.width(),
            height: image.height(),
            depth_or_array_layers: 1,
        };

        let alpha_mask = matches!(
            image.format(),
            cranpose_ui_graphics::ImagePixelFormat::Alpha8 { .. }
        );
        let (format, bytes_per_pixel) = if alpha_mask {
            (wgpu::TextureFormat::R8Unorm, 1)
        } else {
            (wgpu::TextureFormat::Rgba8Unorm, 4)
        };

        let texture = upload
            .pipelines
            .device
            .create_texture(&crate::texture_2d_descriptor(
                Some("Image Texture"),
                (size.width, size.height),
                format,
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            ));

        let upload_stats = crate::frame_graph::upload_texture(
            upload.queue,
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            image.pixels(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_pixel * image.width()),
                rows_per_image: Some(image.height()),
            },
            size,
        );
        upload.stats.record_command_stats(upload_stats);

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bytes = image.pixels().len();
        let cached = CachedImageTexture {
            bind_groups: upload.pipelines.image_bind_groups(&view, image.format()),
            _owner: crate::retired::Owner::of_texture(&texture),
            _texture: texture,
            _view: view,
            bytes,
            last_used_frame: self.frame,
        };
        let binding = cached.bind_groups.binding(sampling);
        self.insert(image.id(), cached);
        Ok(binding)
    }

    fn external_binding(
        &mut self,
        image: &ImageBitmap,
        sampling: ImageSampling,
        upload: &mut FrameUploads<'_>,
    ) -> Result<ImageBinding, String> {
        let key = image.storage_id();
        if let Some(bind_groups) = self.external(key) {
            return Ok(bind_groups.binding(sampling));
        }
        let view = image
            .external_handle::<wgpu::TextureView>()
            .ok_or("an external texture's handle is not a wgpu::TextureView")?;
        let bind_groups = upload.pipelines.image_bind_groups(view, image.format());
        let binding = bind_groups.binding(sampling);
        self.insert_external(key, bind_groups);
        Ok(binding)
    }
}

pub(super) fn create_image_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Image Texture Bind Group Layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    multisampled: false,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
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

pub(super) fn init_image_resources(
    init: &mut crate::gpu_target::GpuRendererInit,
) -> (wgpu::BindGroupLayout, ImageTextures) {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(shared) = init.shared_images.take() {
        return (
            shared.bind_group_layout,
            ImageTextures::from_shared(shared.entries),
        );
    }
    (
        create_image_bind_group_layout(&init.target.device),
        ImageTextures::new(),
    )
}
