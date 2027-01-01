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
    scissor::quad_pixels,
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
    pub(super) bodies_start: f32,
    pub(super) reserved_word: f32,
    pub(super) placement: PlacementData,
}

impl Uniforms {
    pub(super) fn of(
        params: ViewportUniformParams,
        placement: PlacementData,
        tier: RunTier,
    ) -> Self {
        let (transform, translation, inverse) = params.transform.uniform_parts();
        let (vp_w, vp_h) = params.clip_viewport();
        Self {
            viewport: [vp_w as f32, vp_h as f32],
            viewport_offset: params.offset,
            transform,
            translation,
            reserved: [params.depth_base, f32::from(tier as u8)],
            inverse,
            origin: params.origin,
            bodies_start: 0.0,
            reserved_word: 0.0,
            placement,
        }
    }

    // The uniforms of a stored run whose bodies begin at `bodies_start` (see
    // [`crate::run_store::StoredTables::bodies_start`]).
    pub(super) fn with_bodies_start(self, bodies_start: f32) -> Self {
        Self {
            bodies_start,
            ..self
        }
    }
}

struct ViewportSlot {
    upload: UniformUpload,
    viewport: (u32, u32),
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
        viewport: (u32, u32),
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
    // The render-pass viewport `(width, height)` at `(0, 0)` when it differs
    // from the full target `(width, height)`, such as a fixed power-of-two
    // atlas viewport.
    pub(crate) viewport: Option<(u32, u32)>,
}

impl ViewportUniformParams {
    pub(crate) fn clip_viewport(self) -> (u32, u32) {
        self.viewport.unwrap_or((self.width, self.height))
    }

    // The target pixels that a quad between `edges` (left, top, right, bottom)
    // of the segment's device space can colour, `None` for none.
    pub(crate) fn quad_pixels(&self, [left, top, right, bottom]: [f32; 4]) -> Option<TargetRect> {
        let mut rect = Rect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        };
        if !self.transform.is_identity() {
            rect = self.transform.target_bounds(rect);
        }
        let rect = rect.translate(-self.offset[0], -self.offset[1]);
        let edges = [rect.x, rect.y, rect.x + rect.width, rect.y + rect.height];
        quad_pixels(edges, (self.width, self.height))
    }

    // The fallback meshes' target in this viewport, counting depth from its
    // base in a pass with the depth buffer.
    pub(super) fn mesh_target(self, depth: PassDepth) -> crate::mesh_fallback::MeshTarget {
        let (vp_w, vp_h) = self.clip_viewport();
        crate::mesh_fallback::MeshTarget {
            offset: self.offset,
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
