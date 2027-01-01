use cranpose_ui_graphics::{BlendMode, whole};

use super::{
    BlitDest, BlitKind, BlitVariant, CompositeBatchItem, EffectRenderer, composite::CompositeMask,
};
use crate::{
    frame_graph::{BufferUpload, FrameCommandRecorder, UploadAllocatorSpec},
    render::{PassDepth, TargetRect},
};

/// A layer that a pass draws at its nearest texels, an instance of the draw of
/// its texture. See `texel_blit.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct TexelLayer {
    dest_clip: [f32; 4],
    texels: [f32; 4],
    alpha: f32,
    depth: f32,
    clip_half: [f32; 2],
    places: [f32; 4],
    radii: [f32; 4],
}

impl TexelLayer {
    const ATTRIBS: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
        0 => Float32x4,
        1 => Float32x4,
        2 => Float32x4,
        3 => Float32x4,
        4 => Float32x4,
    ];

    pub(super) const LAYOUT: [Option<wgpu::VertexBufferLayout<'static>>; 1] =
        [Some(wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::ATTRIBS,
        })];

    // `item`, sampled at its nearest texels, cut to its scissor and its target,
    // or `None` where its edges lie between pixels or texels, where a part of a
    // texture is scaled, or where its clip has square corners.
    fn of(item: &CompositeBatchItem<'_>, pixels: TargetRect) -> Option<Self> {
        let dest = item.dest_viewport?;
        let (x, y, width, height) = dest.rect;
        let (left, top, columns, rows) = item.source_viewport.unwrap_or((
            0.0,
            0.0,
            item.source.width as f32,
            item.source.height as f32,
        ));
        let on_edges = [x, y, width, height, left, top]
            .iter()
            .all(|edge| edge - whole::floor(*edge) == 0.0);
        let scaled = (width, height) != (columns, rows);
        if !on_edges || (scaled && item.source_viewport.is_some()) {
            return None;
        }
        let (clip_middle, clip_half, radii) = match item.rounded_mask {
            Some(mask) if mask.radii.iter().all(|radius| *radius <= 0.0) => return None,
            Some(mask) => {
                let [x, y, width, height] = mask.rect;
                let half = [width * 0.5, height * 0.5];
                ([x + half[0], y + half[1]], half, mask.radii)
            }
            None => ([0.0; 2], [0.0; 2], [0.0; 4]),
        };
        let (px, py, across, down) = pixels;
        let rect = (px as f32, py as f32, across as f32, down as f32);
        let edges = [rect.0, rect.1, rect.0 + rect.2, rect.1 + rect.3];
        let mut texels = edges;
        for (edge, texel) in texels.iter_mut().enumerate() {
            let [from, to, scale] = [[x, left, columns / width], [y, top, rows / height]][edge % 2];
            *texel = to + (*texel - from) * scale;
        }
        Some(Self {
            dest_clip: BlitDest { rect, ..dest }.clip(),
            texels,
            alpha: item.alpha.clamp(0.0, 1.0),
            depth: item.depth.unwrap_or(0.0),
            clip_half,
            places: std::array::from_fn(|edge| edges[edge] - clip_middle[edge % 2]),
            radii,
        })
    }

    pub(crate) fn upload<C: FrameCommandRecorder>(
        layers: &[Self],
        recorder: &mut C,
        device: &wgpu::Device,
    ) -> BufferUpload {
        recorder.upload_buffer(
            UploadAllocatorSpec::vertex("Layer Instance Buffer", size_of::<Self>() as u64),
            device,
            bytemuck::cast_slice(layers),
        )
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "texel copies in their file")]
impl EffectRenderer {
    // The pipeline that draws `item`, and its instance where that copies
    // texels.
    pub(super) fn blit_of(
        &self,
        device: &wgpu::Device,
        item: &CompositeBatchItem<'_>,
        reach: Option<TargetRect>,
    ) -> (BlitVariant, Option<TexelLayer>) {
        let mask = CompositeMask::rounded(item.rounded_mask.is_some());
        let copy = BlitVariant {
            kind: BlitKind::of(self.adapter_backend, item.sample_mode, mask),
            depth: item.depth.map_or(PassDepth::Off, |_| PassDepth::On),
        };
        let placed = BlitVariant {
            kind: BlitKind::Placed,
            ..copy
        };
        let layer = reach
            .filter(|_| copy != placed)
            .and_then(|pixels| TexelLayer::of(item, pixels))
            .filter(|_| !self.stands_in(device, item.blend_mode, placed, copy));
        (if layer.is_some() { copy } else { placed }, layer)
    }

    // Whether `placed`, which draws the same as `copy`, is built while `copy`
    // still compiles.
    fn stands_in(
        &self,
        device: &wgpu::Device,
        blend_mode: BlendMode,
        placed: BlitVariant,
        copy: BlitVariant,
    ) -> bool {
        let (own, _, _) = self.blit_pipeline_target(blend_mode, copy);
        let ready = own.ready_or_queue(&self.compiler, self.adapter_backend, || {
            self.blit_pipeline_job(device, blend_mode, copy)
        });
        !ready
            && self
                .blit_pipeline_target(blend_mode, placed)
                .0
                .built_if_unheld(&self.compiler)
                .is_some()
    }
}
