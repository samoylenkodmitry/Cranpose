use cranpose_ui_graphics::{
    Rect,
    float::{all_finite, at_least, at_most},
    whole,
};

use super::{SegmentRun, item::ShapeItem};
use crate::{
    geometry::{canonicalize_device_coordinate, snap_delta_for_anchor},
    render::{TargetRect, scissor_rect_for_rect},
};

// The coverage under which the shape stage discards a fragment
// (`alpha < 0.001` in `shape.wgsl`): a pixel given less keeps its colour.
const LEAST_COVERAGE: f32 = 0.001;

// How many units in the last place of the largest magnitude on the way to a
// coordinate the shape stage's arithmetic, in any order of its adds, may put
// it from the one worked out here.
const ROUNDING_ULPS: f32 = 4.0;

// How far past a clip's edge, in device pixels, its scissor or the shape
// stage's test of it may let a record draw: the scissor rounds the clip to
// the 1/16 pixel grid, which an unsnapped placement's shape stage does not.
const CLIP_SLACK: f32 = 1.0 / 16.0;

// The reach of one run, worked out at the first of the pass's tests that
// asks for it: whether the run ends the held draws, and the scissor of its
// chunk in a slot.
pub(super) struct RunReach<'a, 's, 'r> {
    pub(super) draw: ShapeItem<'s>,
    pub(super) run: &'a SegmentRun<'s, 'r>,
    bounds: Rect,
    reach: Option<Option<TargetRect>>,
}

impl<'a, 's, 'r> RunReach<'a, 's, 'r> {
    pub(super) fn new(draw: ShapeItem<'s>, bounds: Rect, run: &'a SegmentRun<'s, 'r>) -> Self {
        Self {
            draw,
            run,
            bounds,
            reach: None,
        }
    }

    #[inline]
    pub(super) fn get(&mut self) -> Option<TargetRect> {
        match self.reach {
            Some(reach) => reach,
            None => self.work_out(),
        }
    }

    // Out of line: inlined, it grows the large passes that ask it.
    #[inline(never)]
    fn work_out(&mut self) -> Option<TargetRect> {
        let reach = shape_reach(self.draw, self.bounds, self.run, Clipping::Clipped);
        self.reach = Some(reach);
        reach
    }
}

// The target pixels the records of `draw` can colour before their clip cuts
// them, drawn as `run` places them; `bounds` is the run's snapped logical
// rect before its clip.
#[inline(never)]
pub(super) fn unclipped_reach(
    draw: ShapeItem<'_>,
    bounds: Rect,
    run: &SegmentRun<'_, '_>,
) -> Option<TargetRect> {
    shape_reach(draw, bounds, run, Clipping::Unclipped)
}

// The target pixels the records of `draw` can colour, drawn as `run` places
// them; `bounds` is the run's snapped logical rect within its clip.
//
// The shape stage gives a rect or a rounded rect, filled or stroked,
// coverage only at a pixel whose centre lies less than half a pixel past
// the record's device rect, and discards a fragment whose coverage is under
// `LEAST_COVERAGE`. Its device rect is the one worked out here, snapped to
// the 1/16 pixel grid under a snapped placement (to the outer neighbour
// near a tie), within rounding: a pixel beside an edge is reached when that
// rounding could give it the least coverage. A line's, a path slice's and
// an arc's slanted edges reach further along an axis (a butt end's corner
// 0.71 pixel), so a run that holds one, like a turned segment's run, takes
// a pixel more on each side. An edge that does not stay finite reaches the
// target's own. `clipping` says whether the run's clip cuts the reach: native
// builds inline each call site into its own copy; wasm32 shares one out-of-line
// body to keep the web module under its size limit.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Clipping {
    Clipped,
    Unclipped,
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
#[cfg_attr(not(target_arch = "wasm32"), inline)]
fn shape_reach(
    draw: ShapeItem<'_>,
    bounds: Rect,
    run: &SegmentRun<'_, '_>,
    clipping: Clipping,
) -> Option<TargetRect> {
    let scale = run.segment.scale;
    let viewport = &run.viewport;
    if !viewport.transform.is_identity() || !draw.holds_only_rects() {
        return wide_reach(bounds, scale, run);
    }
    let placement = draw.placement();
    let snapped = placement.has_snap_anchor();
    let delta = placement
        .snap_anchor()
        .map_or_default(|anchor| snap_delta_for_anchor(anchor, scale));
    let shapes = draw.bounds();
    let clip = placement.clip().filter(|_| clipping == Clipping::Clipped);
    let [across, down] = viewport.offset;
    let (x, width) = AxisReach {
        edges: [shapes.x + delta.x, shapes.x + shapes.width + delta.x],
        moved: placement.offset.x.abs() + delta.x.abs(),
        clip: clip.map(|clip| [clip.x, clip.x + clip.width]),
        snapped,
        scale,
        offset: across,
    }
    .pixels(viewport.width)?;
    let (y, height) = AxisReach {
        edges: [shapes.y + delta.y, shapes.y + shapes.height + delta.y],
        moved: placement.offset.y.abs() + delta.y.abs(),
        clip: clip.map(|clip| [clip.y, clip.y + clip.height]),
        snapped,
        scale,
        offset: down,
    }
    .pixels(viewport.height)?;
    Some((x, y, width, height))
}

#[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
#[inline]
pub(super) fn plain_solid_reach(
    shapes: Rect,
    moved: cranpose_ui_graphics::Point,
    scale: f32,
    viewport: &crate::render::ViewportUniformParams,
) -> Option<TargetRect> {
    let [across, down] = viewport.offset;
    let (x, width) = AxisReach {
        edges: [shapes.x, shapes.x + shapes.width],
        moved: moved.x.abs(),
        clip: None,
        snapped: false,
        scale,
        offset: across,
    }
    .pixels(viewport.width)?;
    let (y, height) = AxisReach {
        edges: [shapes.y, shapes.y + shapes.height],
        moved: moved.y.abs(),
        clip: None,
        snapped: false,
        scale,
        offset: down,
    }
    .pixels(viewport.height)?;
    Some((x, y, width, height))
}

// Out of line: few runs hold a line or an arc or lie in a turned segment.
#[inline(never)]
fn wide_reach(bounds: Rect, scale: f32, run: &SegmentRun<'_, '_>) -> Option<TargetRect> {
    let pixel = 1.0 / scale;
    let wide = Rect {
        x: bounds.x - pixel,
        y: bounds.y - pixel,
        width: bounds.width + 2.0 * pixel,
        height: bounds.height + 2.0 * pixel,
    };
    // One shape that is not finite leaves edges that say nothing of the others.
    if !all_finite([wide.x, wide.y, wide.x + wide.width, wide.y + wide.height]) {
        return Some((0, 0, run.viewport.width, run.viewport.height));
    }
    scissor_rect_for_rect(wide, scale, run.viewport)
}

// What the reach of a run's rects works out along one axis.
struct AxisReach {
    // The low and the high edge of the shapes, in logical units.
    edges: [f32; 2],
    // How far the shape stage moves a coordinate of a record to its place.
    moved: f32,
    // The low and the high edge of the clip that cuts the reach.
    clip: Option<[f32; 2]>,
    snapped: bool,
    scale: f32,
    // Where the target's origin sits in the scene's device space.
    offset: f32,
}

impl AxisReach {
    // The first of the target's `size` pixels that the run reaches and how
    // many; `None` for none.
    #[inline]
    fn pixels(self, size: u32) -> Option<(u32, u32)> {
        let Self {
            edges: [low, high],
            moved,
            clip,
            snapped,
            scale,
            offset,
        } = self;
        // The shape stage works a rect's centre and half size out of both its
        // edges, so the larger one bounds the rounding of each.
        let largest = at_least(low.abs(), high.abs()) + moved;
        let error = ROUNDING_ULPS * ulp(largest * scale + 2.0 * offset.abs());
        // Near a tie of the snap, `error` further out rounds to the neighbour
        // outward.
        let (low, high) = (low * scale, high * scale);
        let (low, high) = if snapped {
            (
                canonicalize_device_coordinate(low - error),
                canonicalize_device_coordinate(high + error),
            )
        } else {
            (low, high)
        };
        let mut first = low - offset + LEAST_COVERAGE - error;
        let mut last = high - offset - LEAST_COVERAGE + error;
        if let Some([low, high]) = clip {
            let (low, high) = (low * scale, high * scale);
            let largest = at_least(low.abs(), high.abs()) + offset.abs();
            let slack = CLIP_SLACK + ROUNDING_ULPS * ulp(largest);
            // In this order a clip edge that is lost cuts nothing.
            first = at_least(low - offset - slack, first);
            last = at_most(high - offset + slack, last);
        }
        // The pixels that hold `first` and `last`. A coordinate that is lost
        // counts as the target's own edge.
        let first = whole::to_i32(first).max(0).unsigned_abs();
        let end = whole::to_i32(at_most(last + 1.0, whole::WHOLE_FROM));
        let end = end.max(0).unsigned_abs().min(size);
        (first < end).then(|| (first, end - first))
    }
}

// The distance from `value` to the next larger `f32` in magnitude. Its bits
// work it out without the NaN and infinity tests of `f32::next_up`: a value
// that is not finite gives NaN, so an edge reaches the whole target and a
// clip edge cuts nothing.
fn ulp(value: f32) -> f32 {
    let magnitude = value.abs();
    f32::from_bits(magnitude.to_bits() + 1) - magnitude
}
