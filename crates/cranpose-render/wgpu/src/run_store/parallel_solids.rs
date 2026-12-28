use std::ops::Range;

use cranpose_ui_graphics::{FRAGMENT_KIND_FILL, ShapeRecordBody, ShapeRecordCurve};

use super::{ArcTrig, DrawnSegment, PlacementData, RunDrawCall, RunStore, table_index};
use crate::{
    render::ShapePipelineKey,
    shape_pipelines::{DemandedPaint, PipelineDemand},
};

// Slice of pre-encoded plain solid fill bodies and curves inside a worker's
// pre-allocated arena buffers, streamed directly into an `ArenaGeneration`.
#[derive(Clone)]
pub(crate) struct SolidSlice {
    pub(crate) worker: usize,
    pub(crate) range: Range<usize>,
}

pub(crate) struct SolidBatchPaint {
    pub(crate) key: ShapePipelineKey,
    pub(crate) occluders: bool,
    pub(crate) record_hint: usize,
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "parallel solid slice arena upload lives in its own module"
)]
impl RunStore {
    #[inline]
    pub(crate) fn tracks_fill_stats(&self) -> bool {
        self.fill_stats
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn place_solid_slices(
        &mut self,
        device: &wgpu::Device,
        placement: PlacementData,
        buffers: &[(&[ShapeRecordBody], &[ShapeRecordCurve])],
        slices: &[SolidSlice],
        paint: &SolidBatchPaint,
        (out, pipelines): (&mut Vec<RunDrawCall>, &mut PipelineDemand),
    ) -> (usize, u32) {
        let total: usize = slices.iter().map(|slice| slice.range.len()).sum();
        debug_assert!(total > 0, "place_solid_slices requires non-empty slices");
        let records = table_index(total);
        let placed = self.arena.place_solid_slices(
            device,
            &self.layout,
            placement,
            buffers,
            slices,
            paint.record_hint,
        );
        self.arena.chunks.push(placed);
        let chunk = self.arena.chunks.len() - 1;
        let segment = DrawnSegment {
            key: paint.key,
            band_class: 0,
            records: 0..records,
            sides: 0..0,
            occluders: paint.occluders,
            kinds: 1 << FRAGMENT_KIND_FILL,
            arc_trig: ArcTrig::Written,
        };
        let draw = RunDrawCall::new(&segment, None);
        self.ensure_strip_indices(device, std::slice::from_ref(&draw));
        out.push(draw);
        pipelines.add(DemandedPaint {
            key: paint.key,
            occluders: paint.occluders,
        });
        (chunk, records)
    }
}
