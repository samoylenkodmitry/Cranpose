// The diagnostic draw passes a frame adds when asked, each a blank texel
// blitted over the page.

use super::{
    DeviceRect, FrameExecutor, Page, PassSegment, SegmentLayout, SegmentTransform, page_blit,
};
use crate::{frame_graph::FrameCommandRecorder, scenes::SceneView};

#[expect(clippy::multiple_inherent_impl, reason = "probe passes in their file")]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    pub(super) fn probe_draw_passes(
        &mut self,
        page: &Page,
        empty: SceneView<'_>,
        root_scale: f32,
    ) -> Result<(), String> {
        let count = cranpose_core::DIAGNOSTICS
            .probe_draw_passes
            .parse::<u32>()
            .unwrap_or(0);
        if count == 0 {
            return Ok(());
        }
        let blank = self.acquire_transient("Probe Blank", 1, 1);
        self.renderer.clear_target(
            self.recorder,
            &blank.view,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
        let texel = DeviceRect::from_tuple((0.0, 0.0, 1.0, 1.0));
        let blit = page_blit(&blank, [0.0, 0.0], texel, page.rect());
        let segment = PassSegment {
            scene: empty,
            ops: &[],
            composites: std::slice::from_ref(&blit),
            offset: page.offset,
            scissor: None,
            first_run_window: None,
            transform: SegmentTransform::IDENTITY,
            scale: root_scale,
        };
        for _ in 0..count {
            self.renderer.encode_pass(
                (self.recorder, &mut self.scratch.pass),
                page.pass_target(),
                (std::slice::from_ref(&segment), SegmentLayout::Stacked),
                wgpu::LoadOp::Load,
                "Probe Draw Pass",
            )?;
        }
        Ok(())
    }
}
