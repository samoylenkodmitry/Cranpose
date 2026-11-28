use bytemuck::{Pod, Zeroable};
use cranpose_ui_graphics::Rect;

use super::{PassDepth, RendererPipelines, RunTier, TargetRect};
use crate::{
    draw_pass::TrackedPass,
    frame_graph::{
        FrameCommandRecorder, FrameCommandStats, FrameUploadAllocators, UniformUpload,
        UploadAllocatorId, UploadAllocatorSpec,
    },
    geometry::SegmentTransform,
    run_store::PlacementData,
};

// The viewport uniform every overlay and shape batch binds, as the shaders
// declare it.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(super) struct Uniforms {
    pub(super) viewport: [f32; 2],
    pub(super) viewport_offset: [f32; 2],
    pub(super) transform: [f32; 4],
    pub(super) translation: [f32; 2],
    pub(super) reserved: [f32; 2],
    pub(super) inverse: [f32; 4],
    pub(super) origin: [f32; 2],
    pub(super) clip_offset: [f32; 2],
    pub(super) placement: PlacementData,
}

impl Uniforms {
    pub(super) fn of(
        params: ViewportUniformParams,
        placement: PlacementData,
        tier: RunTier,
    ) -> Self {
        let (transform, translation, inverse) = params.transform.uniform_parts();
        let (vp_x, vp_y, vp_w, vp_h) = params.clip_viewport();
        Self {
            viewport: [vp_w as f32, vp_h as f32],
            viewport_offset: params.offset,
            transform,
            translation,
            reserved: [params.depth_base, f32::from(tier as u8)],
            inverse,
            origin: params.origin,
            clip_offset: [
                params.offset[0] + vp_x as f32,
                params.offset[1] + vp_y as f32,
            ],
            placement,
        }
    }
}

struct ViewportSlot {
    upload: UniformUpload,
    viewport: TargetRect,
}

#[derive(Default)]
pub(crate) struct ViewportUniforms {
    pub(super) uploads: FrameUploadAllocators,
    slots: Vec<ViewportSlot>,
}

impl ViewportUniforms {
    pub(super) fn begin_frame(&mut self) {
        self.slots.clear();
        self.uploads.reset();
    }

    pub(super) fn claim(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniforms: &Uniforms,
        viewport: TargetRect,
    ) -> usize {
        let slot = self.slots.len();
        let upload = self.uploads.upload_uniform(
            UploadAllocatorId::Viewport,
            UploadAllocatorSpec::uniform(
                "Viewport Uniform Buffer",
                "Viewport Uniform Bind Group",
                size_of::<Uniforms>() as u64,
            ),
            device,
            layout,
            bytemuck::bytes_of(uniforms),
        );
        self.slots.push(ViewportSlot { upload, viewport });
        slot
    }

    // Claims the frame's next slot for a viewport of `params`.
    pub(crate) fn claim_viewport(
        &mut self,
        pipelines: &RendererPipelines,
        params: ViewportUniformParams,
    ) -> usize {
        let uniforms = Uniforms::of(params, PlacementData::zeroed(), RunTier::Arena);
        self.claim(
            &pipelines.device,
            &pipelines.uniform_bind_group_layout,
            &uniforms,
            params.clip_viewport(),
        )
    }

    pub(crate) fn bind(&self, pass: &mut TrackedPass<'_, '_>, slot: usize) -> Result<(), String> {
        let slot = self
            .slots
            .get(slot)
            .ok_or_else(|| "viewport uniform slot was never claimed this frame".to_string())?;
        pass.set_viewport(slot.viewport);
        pass.set_bind_group(0, &slot.upload.bind_group, &[slot.upload.offset]);
        Ok(())
    }

    pub(super) fn stage_pending(
        &mut self,
        device: &wgpu::Device,
        recorder: &mut impl FrameCommandRecorder,
    ) -> FrameCommandStats {
        self.uploads.stage_pending(|buffer, offset, bytes| {
            recorder.stage_frame_buffer_copy(device, buffer, offset, bytes)
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ViewportUniformParams {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) offset: [f32; 2],
    pub(crate) transform: SegmentTransform,
    // Where the drawn vertices' origin sits in the segment's device space,
    // added before the transform: zero, except for a retained glyph run
    // drawn under a transform, whose vertices sit at its raster origin. The
    // sum is the one the shared path writes, so both draw the same pixels.
    pub(crate) origin: [f32; 2],
    // The pass-order index of the batch's first shape record, from which
    // each record's depth counts.
    pub(crate) depth_base: f32,
    // The render-pass viewport `(x, y, width, height)` when it differs from
    // the full target `(0, 0, width, height)`, such as a power-of-two atlas
    // viewport or a per-member atlas viewport.
    pub(crate) viewport: Option<TargetRect>,
}

impl ViewportUniformParams {
    pub(crate) fn clip_viewport(self) -> TargetRect {
        self.viewport.unwrap_or((0, 0, self.width, self.height))
    }

    // The fallback meshes' target in this viewport, counting depth from its
    // base in a pass with the depth buffer.
    pub(super) fn mesh_target(self, depth: PassDepth) -> crate::mesh_fallback::MeshTarget {
        let (vp_x, vp_y, vp_w, vp_h) = self.clip_viewport();
        crate::mesh_fallback::MeshTarget {
            offset: [self.offset[0] + vp_x as f32, self.offset[1] + vp_y as f32],
            size: [vp_w as f32, vp_h as f32],
            depth_base: depth.is_on().then_some(self.depth_base),
        }
    }

    // The logical rect of the drawn scene that the target shows.
    pub(crate) fn scene_rect(self, root_scale: f32) -> Rect {
        segment_scene_rect(
            self.transform,
            Rect {
                x: self.offset[0],
                y: self.offset[1],
                width: self.width as f32,
                height: self.height as f32,
            },
            root_scale,
        )
    }
}

// The logical rect of a scene drawn under `transform` that the device rect
// `device` of the target's scene space shows: the rect itself when the
// scene is not transformed, else the bounds it maps back to.
pub(crate) fn segment_scene_rect(
    transform: SegmentTransform,
    device: Rect,
    root_scale: f32,
) -> Rect {
    let device = if transform.is_identity() {
        device
    } else {
        transform.segment_bounds(device)
    };
    Rect {
        x: device.x / root_scale,
        y: device.y / root_scale,
        width: device.width / root_scale,
        height: device.height / root_scale,
    }
}
