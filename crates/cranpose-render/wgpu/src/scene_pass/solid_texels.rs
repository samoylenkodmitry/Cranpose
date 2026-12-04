// Cached 1x1 solid-color texels for mesh surfaces: one white texel for shaded
// meshes whose node draws nothing, plus solid opaque mesh fills such as walls,
// floors and metallic fixtures, so none of them allocate a full texture or run
// a 2D render pass. Entries used in the current frame are never evicted;
// colours past the bound fall back to the surface cache instead of thrashing.

use std::{
    cell::{OnceCell, RefCell},
    rc::Rc,
};

use crate::{
    frame_graph::{FrameCommandStats, upload_texture},
    idle_pool::IDLE_FRAMES,
    offscreen::OffscreenTarget,
};

const MAX_SOLID_TEXELS: usize = 32;

struct SolidTexelEntry {
    rgba: [u8; 4],
    target: Rc<OffscreenTarget>,
    last_used_frame: u64,
}

#[derive(Default)]
pub(crate) struct SolidTexels {
    white: OnceCell<Rc<OffscreenTarget>>,
    entries: RefCell<Vec<SolidTexelEntry>>,
    frame: u64,
}

impl SolidTexels {
    pub(crate) fn white(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> (Rc<OffscreenTarget>, FrameCommandStats) {
        if let Some(existing) = self.white.get() {
            return (Rc::clone(existing), FrameCommandStats::default());
        }
        let (target, stats) = create_solid_texel(device, queue, [u8::MAX; 4]);
        let _ = self.white.set(Rc::clone(&target));
        (target, stats)
    }

    pub(crate) fn solid(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rgba: [u8; 4],
    ) -> Option<(Rc<OffscreenTarget>, FrameCommandStats)> {
        if rgba == [u8::MAX; 4] {
            return Some(self.white(device, queue));
        }
        let mut entries = self.entries.borrow_mut();
        if let Some(entry) = entries.iter_mut().find(|entry| entry.rgba == rgba) {
            entry.last_used_frame = self.frame;
            return Some((Rc::clone(&entry.target), FrameCommandStats::default()));
        }
        if entries.len() == MAX_SOLID_TEXELS {
            let victim = entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| entry.last_used_frame < self.frame)
                .min_by_key(|(_, entry)| entry.last_used_frame)
                .map(|(index, _)| index)?;
            entries.swap_remove(victim);
        }
        let (target, stats) = create_solid_texel(device, queue, rgba);
        entries.push(SolidTexelEntry {
            rgba,
            target: Rc::clone(&target),
            last_used_frame: self.frame,
        });
        Some((target, stats))
    }

    pub(crate) fn end_frame(&mut self) {
        self.frame = self.frame.saturating_add(1);
        let oldest_kept = self.frame.saturating_sub(IDLE_FRAMES);
        self.entries
            .get_mut()
            .retain(|entry| entry.last_used_frame >= oldest_kept);
    }
}

fn create_solid_texel(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    rgba: [u8; 4],
) -> (Rc<OffscreenTarget>, FrameCommandStats) {
    let target = Rc::new(OffscreenTarget::new_labeled(
        device,
        wgpu::TextureFormat::Rgba8Unorm,
        1,
        1,
        "Solid Mesh Content",
    ));
    let stats = upload_texture(
        queue,
        target.texture().as_image_copy(),
        &rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    (target, stats)
}
