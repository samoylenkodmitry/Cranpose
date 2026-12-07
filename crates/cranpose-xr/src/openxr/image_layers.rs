//! Static native-resolution image panels: one OpenXR `STATIC_IMAGE` swapchain per `SpatialImage`,
//! uploaded once when the bitmap changes, with a lazy wgpu texture fallback if the frame exceeds
//! the runtime's compositor layer budget.

use cranpose::GpuContext;
use openxr as xr;

use super::{
    cylinder_layers::CylinderLayer,
    frame_layers::Layer,
    graphics::{Api, SwapchainFormat},
    session::{LayerSource, QuadLayer, XrSession},
    static_image::static_image,
};
use crate::{
    METERS_PER_DP,
    eye_camera::FirstRow,
    image_pixels::{ChannelOrder, PixelLayout, prepare_image},
    projected_pass::{Picture, ProjectedLayer},
    space::{PanelKind, PanelSlot, Shape, Space},
};

struct StaticImageEntry {
    id: u64,
    bitmap_id: u64,
    size: (u32, u32),
    swapchain: xr::Swapchain<Api>,
    // Created lazily only when the layer budget sends this image to the projection layer.
    fallback: Option<wgpu::Texture>,
}

pub(crate) struct ImageLayers {
    format: SwapchainFormat,
    entries: Vec<StaticImageEntry>,
}

impl ImageLayers {
    pub(crate) fn new(format: SwapchainFormat) -> Self {
        Self {
            format,
            entries: Vec::new(),
        }
    }

    // Uploads any newly added or changed `SpatialImage` bitmap once into a static swapchain and
    // drops swapchains for images that left the composition.
    pub(crate) fn sync(
        &mut self,
        xr_session: &XrSession,
        gpu: &GpuContext,
        space: &Space,
        panels: &[PanelSlot],
    ) {
        self.entries.retain(|entry| {
            panels
                .iter()
                .any(|slot| slot.id == entry.id && matches!(slot.kind, PanelKind::Image(..)))
        });
        let layout = PixelLayout {
            order: channel_order(self.format.wgpu),
            first_row: if xr_session.top_row_first() {
                FirstRow::Top
            } else {
                FirstRow::Bottom
            },
            max_size: xr_session.max_swapchain_size(),
        };
        for slot in panels {
            let PanelKind::Image(picture) = slot.kind else {
                continue;
            };
            let existing = self.entries.iter().position(|entry| entry.id == slot.id);
            if let Some(index) = existing
                && self.entries[index].bitmap_id == picture.bitmap_id
            {
                continue;
            }
            let Some(bitmap) = space.image(slot.id) else {
                continue;
            };
            let Some(prepared) = prepare_image(&bitmap, layout) else {
                if let Some(index) = existing {
                    self.entries.swap_remove(index);
                }
                continue;
            };
            match static_image(
                xr_session,
                gpu,
                self.format,
                prepared.size,
                &prepared.pixels,
            ) {
                Ok(swapchain) => {
                    log::info!(
                        "cranpose xr: static image swapchain for panel {} at {}x{} (source {}x{})",
                        slot.id,
                        prepared.size.0,
                        prepared.size.1,
                        picture.size[0],
                        picture.size[1],
                    );
                    let entry = StaticImageEntry {
                        id: slot.id,
                        bitmap_id: picture.bitmap_id,
                        size: prepared.size,
                        swapchain,
                        fallback: None,
                    };
                    match existing {
                        Some(index) => self.entries[index] = entry,
                        None => self.entries.push(entry),
                    }
                }
                Err(error) => {
                    log::error!(
                        "cranpose xr: static image upload for panel {} failed: {error}",
                        slot.id
                    );
                }
            }
        }
    }

    // The compositor layer for a static image panel, flat or curved.
    pub(crate) fn layer(&self, slot: &PanelSlot) -> Option<Layer<'_>> {
        let PanelKind::Image(picture) = slot.kind else {
            return None;
        };
        let entry = self.entries.iter().find(|entry| entry.id == slot.id)?;
        let size = slot.size().map(|dp| dp * METERS_PER_DP);
        let source = LayerSource::Image {
            size: entry.size,
            opaque: picture.opaque,
            sampling: picture.sampling,
            sharpening: picture.sharpening,
        };
        Some(match slot.shape {
            Shape::Flat => Layer::Quad(QuadLayer {
                swapchain: &entry.swapchain,
                source,
                pose: slot.pose,
                size,
                space: None,
            }),
            Shape::Curved { radius } => Layer::Cylinder(CylinderLayer {
                swapchain: &entry.swapchain,
                source,
                pose: slot.pose,
                radius,
                size,
                space: None,
            }),
        })
    }

    // Prepares this image panel for the projection layer when the frame exceeds the runtime's
    // layer budget, lazily creating a wgpu texture on the first projected frame.
    pub(crate) fn projected(
        &mut self,
        slot: &PanelSlot,
        space: &Space,
        gpu: &GpuContext,
        xr_session: &XrSession,
    ) -> Option<ProjectedLayer> {
        if !matches!(slot.kind, PanelKind::Image(..)) {
            return None;
        }
        let entry = self.entries.iter_mut().find(|entry| entry.id == slot.id)?;
        if entry.fallback.is_none() {
            let bitmap = space.image(slot.id)?;
            let layout = PixelLayout {
                order: channel_order(self.format.wgpu),
                first_row: FirstRow::Top,
                max_size: xr_session.max_swapchain_size(),
            };
            let prepared = prepare_image(&bitmap, layout)?;
            entry.fallback = Some(upload_texture(
                gpu,
                self.format.wgpu,
                prepared.size,
                &prepared.pixels,
            ));
        }
        let radius = match slot.shape {
            Shape::Flat => None,
            Shape::Curved { radius } => Some(radius),
        };
        Some(ProjectedLayer {
            picture: Picture::Image(entry.bitmap_id),
            pose: slot.pose,
            size: slot.size().map(|dp| dp * METERS_PER_DP),
            radius,
        })
    }

    // The cached fallback texture for `bitmap_id`, if any projected layer requested it.
    pub(crate) fn fallback_texture(&self, bitmap_id: u64) -> Option<&wgpu::Texture> {
        self.entries
            .iter()
            .find(|entry| entry.bitmap_id == bitmap_id)
            .and_then(|entry| entry.fallback.as_ref())
    }
}

fn channel_order(format: wgpu::TextureFormat) -> ChannelOrder {
    match format {
        wgpu::TextureFormat::Bgra8UnormSrgb | wgpu::TextureFormat::Bgra8Unorm => ChannelOrder::Bgra,
        _ => ChannelOrder::Rgba,
    }
}

fn upload_texture(
    gpu: &GpuContext,
    format: wgpu::TextureFormat,
    size: (u32, u32),
    pixels: &[u8],
) -> wgpu::Texture {
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("cranpose xr projected image"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        texture_binding_view_dimension: None,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    gpu.queue.write_texture(
        texture.as_image_copy(),
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size.0 * 4),
            rows_per_image: Some(size.1),
        },
        texture.size(),
    );
    texture
}
