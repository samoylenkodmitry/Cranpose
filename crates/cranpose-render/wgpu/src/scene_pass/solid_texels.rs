// Cached 1x1 solid-color texels for mesh surfaces: one white texel for shaded
// meshes whose node draws nothing, plus solid opaque mesh fills such as walls,
// floors and metallic fixtures, so none of them allocate a full texture or run
// a 2D render pass.

use std::{cell::RefCell, rc::Rc};

use crate::offscreen::OffscreenTarget;

const MAX_SOLID_TEXELS: usize = 32;

#[derive(Default)]
pub(crate) struct SolidTexels {
    entries: RefCell<Vec<([u8; 4], Rc<OffscreenTarget>)>>,
}

impl SolidTexels {
    pub(crate) fn texture(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rgba: [u8; 4],
    ) -> Rc<OffscreenTarget> {
        if let Some((_, existing)) = self
            .entries
            .borrow()
            .iter()
            .find(|(color, _)| *color == rgba)
        {
            return Rc::clone(existing);
        }
        let target = Rc::new(OffscreenTarget::new_labeled(
            device,
            wgpu::TextureFormat::Rgba8Unorm,
            1,
            1,
            "Solid Mesh Content",
        ));
        crate::frame_graph::upload_texture(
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
        let mut entries = self.entries.borrow_mut();
        if entries.len() == MAX_SOLID_TEXELS {
            entries.remove(0);
        }
        entries.push((rgba, Rc::clone(&target)));
        target
    }
}
