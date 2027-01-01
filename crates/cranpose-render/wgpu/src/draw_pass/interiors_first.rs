use super::{FirstRun, PassSegment, ResolvedCompositeKind, pass_segment::PassSegments};
use crate::{
    scene::{DrawOp, DrawOpKind, RunDraw},
    scenes::SceneView,
};

/// Whether passes on `backend` may lay opaque interiors down first. On GL
/// and in a browser's WebGPU the depth buffer is memory of its own and the
/// pre-pass's draws each cross into JavaScript: in Chrome on a Mate 20 X the
/// gauntlet at tier 8 held 11 MB more and spent 1-2% more CPU a frame with
/// it, for 0.6% fewer GPU cycles.
pub(crate) fn lays_interiors_first(backend: wgpu::Backend) -> bool {
    !matches!(backend, wgpu::Backend::Gl | wgpu::Backend::BrowserWebGpu)
}

/// Whether a pass of `segments` lays its opaque interiors down in a depth
/// pre-pass: one with an opaque fill worth laying down, unless it composites
/// through a runtime shader, whose pipelines draw into passes without a
/// depth buffer alone. A blit takes its place in the pass's order as glyphs
/// and images do.
// Depth16Unorm distinguishes 65,535 non-clear levels (`1.0 - (i + 1) / 65535`).
// Skip the depth pre-pass if a single pass could exhaust those ordinals.
const MAX_DEPTH_ORDINALS: usize = 65_534;

pub(super) fn takes_depth(segments: PassSegments<'_>) -> bool {
    if cranpose_core::DIAGNOSTICS.no_interiors_first.equals("1") {
        return false;
    }
    let mut occluders = false;
    // The most depth steps the pass can take. A pass of a page cut to its
    // damage holds a segment of one scene for each part.
    let mut steps = 0usize;
    let (mut scene_ops, mut scene_steps): (&[DrawOp], usize) = (&[], 0);
    for segment in segments.iter() {
        if segment
            .composites
            .iter()
            .any(|composite| matches!(composite.kind, ResolvedCompositeKind::Shader { .. }))
        {
            return false;
        }
        occluders = occluders || segment_has_occluders(&segment);
        if !std::ptr::eq(scene_ops, segment.scene.draw_ops()) {
            scene_ops = segment.scene.draw_ops();
            scene_steps = steps_in_lists(segment.scene);
        }
        steps = steps
            .saturating_add(segment.composites.len())
            .saturating_add(segment.ops.len())
            .saturating_add(scene_steps);
    }
    occluders && (steps <= MAX_DEPTH_ORDINALS || pass_fits_depth(segments))
}

// The depth steps of all runs and kept chunks of `scene`: with one for each of
// its ops, no fewer than any of its segments takes. The lists are far shorter
// than the ops of a page.
fn steps_in_lists(scene: SceneView<'_>) -> usize {
    let runs = scene.runs().iter().map(RunDraw::record_count);
    let chunks = scene.retained_chunks().iter().map(|chunk| chunk.depth_span);
    runs.chain(chunks)
        .fold(0, |steps, more| steps.saturating_add(more as usize))
}

fn pass_fits_depth(segments: PassSegments<'_>) -> bool {
    let mut ordinals = 0usize;
    for segment in segments.iter() {
        ordinals = ordinals.saturating_add(segment.composites.len());
        if ordinals > MAX_DEPTH_ORDINALS {
            return false;
        }
        for (op_index, op) in segment.ops.iter().enumerate() {
            let step = match op.kind() {
                DrawOpKind::RetainedChunk(index) => {
                    segment.scene.retained_chunk(index).depth_span as usize
                }
                DrawOpKind::Run(index) => {
                    let window = FirstRun::drawn_range(
                        (op_index == 0)
                            .then(|| segment.first_run_window.clone())
                            .flatten(),
                    );
                    let run = segment.scene.run(index);
                    let mut first = 0u32;
                    let mut count = 0usize;
                    for records in run.segment_records() {
                        let start = first;
                        first = first.saturating_add(records.count);
                        let lo = start.max(window.start);
                        let hi = first.min(window.end);
                        count += hi.saturating_sub(lo) as usize;
                    }
                    count
                }
                DrawOpKind::SolidFill(_) => {
                    let window = FirstRun::drawn_range(
                        (op_index == 0)
                            .then(|| segment.first_run_window.clone())
                            .flatten(),
                    );
                    usize::from(window.start < 1 && window.end > 0)
                }
                _ => 1,
            };
            ordinals = ordinals.saturating_add(step);
            if ordinals > MAX_DEPTH_ORDINALS {
                return false;
            }
        }
    }
    true
}

/// Whether a run `segment` draws holds an opaque fill with an interior worth
/// laying down ahead of the paint.
fn segment_has_occluders(segment: &PassSegment<'_>) -> bool {
    if !segment.scene.retained_chunks().is_empty()
        && segment.ops.iter().any(|op| {
            matches!(
                op.kind(),
                DrawOpKind::RetainedChunk(index)
                    if segment.scene.retained_chunk(index).has_occluders
            )
        })
    {
        return true;
    }
    segment
        .ops
        .iter()
        .enumerate()
        .any(|(op_index, op)| match op.kind() {
            DrawOpKind::Run(index) => {
                let window = FirstRun::drawn_range(
                    (op_index == 0)
                        .then(|| segment.first_run_window.clone())
                        .flatten(),
                );
                let run = segment.scene.run(index);
                let shapes = &run.tables().shapes;
                let mut first = 0;
                run.segment_records().any(|records| {
                    let start = first;
                    first += records.count;
                    let mut drawn = start.max(window.start)..first.min(window.end);
                    if !records.occluders || drawn.is_empty() {
                        return false;
                    }
                    drawn == (start..first)
                        || drawn.any(|ordinal| {
                            shapes.occludes((records.start + ordinal - start) as usize)
                        })
                })
            }
            DrawOpKind::SolidFill(index) => {
                let window = FirstRun::drawn_range(
                    (op_index == 0)
                        .then(|| segment.first_run_window.clone())
                        .flatten(),
                );
                window.start < 1 && window.end > 0 && segment.scene.solid_fill(index).occludes()
            }
            _ => false,
        })
}
