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

#[cfg(not(target_arch = "wasm32"))]
const MAX_BOUNDED_TARGET: u32 = 8_388_607;

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
struct CachedClipReach {
    clip: [u32; 4],
    scale: u32,
    offset: [u32; 2],
    // Precomputed `[first_x, first_y, last_x, last_y]` after scale, offset,
    // and clip slack.
    bounds: [f32; 4],
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
struct CachedSnap {
    origin: [u32; 2],
    scale: u32,
    delta: cranpose_ui_graphics::Point,
}

// Per-pass cache of clip reach bounds and snap-anchor deltas so consecutive
// runs inside the same clipped or scrolled container skip repeated clip
// `ulp`/slack math and `f64` snap-delta rounding. A second slot is probed only
// inside the out-of-line miss paths so alternating clips/snaps avoid recomputing
// without adding instructions to the primary hit path.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(super) struct ReachCache {
    clip: Option<CachedClipReach>,
    prev_clip: Option<CachedClipReach>,
    last_snap: Option<CachedSnap>,
    prev_snap: Option<CachedSnap>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ReachCache {
    #[inline]
    fn snap_delta(
        &mut self,
        placement: &crate::scene::Placement,
        scale: f32,
    ) -> cranpose_ui_graphics::Point {
        if !placement.has_snap_anchor() {
            return cranpose_ui_graphics::Point::ZERO;
        }
        let origin = placement.snap_origin();
        let key = [origin.x.to_bits(), origin.y.to_bits()];
        let scale_bits = scale.to_bits();
        if let Some(cached) = self.last_snap
            && cached.origin == key
            && cached.scale == scale_bits
        {
            return cached.delta;
        }
        self.miss_snap(origin, key, scale, scale_bits)
    }

    #[cold]
    #[inline(never)]
    fn miss_snap(
        &mut self,
        origin: cranpose_ui_graphics::Point,
        key: [u32; 2],
        scale: f32,
        scale_bits: u32,
    ) -> cranpose_ui_graphics::Point {
        if let Some(cached) = self.prev_snap
            && cached.origin == key
            && cached.scale == scale_bits
        {
            std::mem::swap(&mut self.last_snap, &mut self.prev_snap);
            return cached.delta;
        }
        let delta = snap_delta_for_anchor(crate::scene::SnapAnchor::rigid(origin), scale);
        self.prev_snap = self.last_snap;
        self.last_snap = Some(CachedSnap {
            origin: key,
            scale: scale_bits,
            delta,
        });
        delta
    }

    #[inline]
    fn clip_bounds(
        &mut self,
        placement: &crate::scene::Placement,
        scale: f32,
        offset: [f32; 2],
    ) -> Option<[f32; 4]> {
        let clip = placement.clip()?;
        let clip_bits = placement.clip_bits();
        let scale_bits = scale.to_bits();
        let offset_bits = [offset[0].to_bits(), offset[1].to_bits()];
        if let Some(cached) = self.clip
            && cached.clip == clip_bits
            && cached.scale == scale_bits
            && cached.offset == offset_bits
        {
            return Some(cached.bounds);
        }
        Some(self.miss_clip(clip, clip_bits, scale, scale_bits, offset, offset_bits))
    }

    #[cold]
    #[inline(never)]
    fn miss_clip(
        &mut self,
        clip: Rect,
        clip_bits: [u32; 4],
        scale: f32,
        scale_bits: u32,
        [across, down]: [f32; 2],
        offset_bits: [u32; 2],
    ) -> [f32; 4] {
        if let Some(cached) = self.prev_clip
            && cached.clip == clip_bits
            && cached.scale == scale_bits
            && cached.offset == offset_bits
        {
            std::mem::swap(&mut self.clip, &mut self.prev_clip);
            return cached.bounds;
        }
        let axis = |start: f32, length: f32, offset: f32| {
            let (low, high) = (start * scale, (start + length) * scale);
            let largest = at_least(low.abs(), high.abs()) + offset.abs();
            let slack = CLIP_SLACK + ROUNDING_ULPS * ulp(largest);
            (low - offset - slack, high - offset + slack)
        };
        let (fx, lx) = axis(clip.x, clip.width, across);
        let (fy, ly) = axis(clip.y, clip.height, down);
        let bounds = [fx, fy, lx, ly];
        self.prev_clip = self.clip;
        self.clip = Some(CachedClipReach {
            clip: clip_bits,
            scale: scale_bits,
            offset: offset_bits,
            bounds,
        });
        bounds
    }
}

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

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(super) fn cached(&mut self, cache: &mut ReachCache) -> Option<TargetRect> {
        match self.reach {
            Some(reach) => reach,
            None => self.work_out_cached(cache),
        }
    }

    // Out of line: inlined, it grows the large passes that ask it.
    #[inline(never)]
    fn work_out(&mut self) -> Option<TargetRect> {
        #[cfg(target_arch = "wasm32")]
        {
            let reach = shape_reach(self.draw, self.bounds, self.run, Clipping::Clipped);
            self.reach = Some(reach);
            reach
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut cache = ReachCache::default();
            self.work_out_cached(&mut cache)
        }
    }

    // Single-frame fused native reach: keeps `ReachCache`, 4-wide edge math,
    // 1/16 snapping, clip clamping, and bounded pixel conversion in one frame
    // without extra call/return overhead.
    #[cfg(not(target_arch = "wasm32"))]
    #[inline(never)]
    fn work_out_cached(&mut self, cache: &mut ReachCache) -> Option<TargetRect> {
        let scale = self.run.segment.scale;
        let viewport = &self.run.viewport;
        if !viewport.transform.is_identity() || !self.draw.holds_only_rects() {
            let reach = wide_reach(self.bounds, scale, self.run);
            self.reach = Some(reach);
            return reach;
        }
        let placement = self.draw.placement();
        let [across, down] = viewport.offset;
        let delta = cache.snap_delta(placement, scale);
        let clip_bounds = cache.clip_bounds(placement, scale, [across, down]);
        let shapes = self.draw.bounds();
        let edges = [
            shapes.x + delta.x,
            shapes.y + delta.y,
            shapes.x + shapes.width + delta.x,
            shapes.y + shapes.height + delta.y,
        ];
        let moved_x = placement.offset.x.abs() + delta.x.abs();
        let moved_y = placement.offset.y.abs() + delta.y.abs();
        let err_x = ROUNDING_ULPS
            * ulp((at_least(edges[0].abs(), edges[2].abs()) + moved_x) * scale + 2.0 * across.abs());
        let err_y = ROUNDING_ULPS
            * ulp((at_least(edges[1].abs(), edges[3].abs()) + moved_y) * scale + 2.0 * down.abs());
        let mut dev = [
            edges[0] * scale,
            edges[1] * scale,
            edges[2] * scale,
            edges[3] * scale,
        ];
        if placement.has_snap_anchor() {
            dev = canonicalize_four([
                dev[0] - err_x,
                dev[1] - err_y,
                dev[2] + err_x,
                dev[3] + err_y,
            ]);
        }
        let mut first_x = dev[0] - across + LEAST_COVERAGE - err_x;
        let mut first_y = dev[1] - down + LEAST_COVERAGE - err_y;
        let mut last_x = dev[2] - across - LEAST_COVERAGE + err_x;
        let mut last_y = dev[3] - down - LEAST_COVERAGE + err_y;
        if let Some([cfx, cfy, clx, cly]) = clip_bounds {
            first_x = at_least(cfx, first_x);
            first_y = at_least(cfy, first_y);
            last_x = at_most(clx, last_x);
            last_y = at_most(cly, last_y);
        }
        let reach = pixel_rect(
            [first_x, first_y, last_x, last_y],
            viewport.width,
            viewport.height,
        );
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
    #[cfg(target_arch = "wasm32")]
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
    #[cfg(target_arch = "wasm32")]
    let clip = placement.clip().filter(|_| clipping == Clipping::Clipped);
    #[cfg(not(target_arch = "wasm32"))]
    let clip: Option<Rect> = {
        let Clipping::Unclipped = clipping;
        None
    };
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

#[cfg(not(target_arch = "wasm32"))]
#[inline]
fn canonicalize_four(values: [f32; 4]) -> [f32; 4] {
    const STEPS: f32 = 16.0;
    const INV_STEPS: f32 = 1.0 / 16.0;
    let scaled = [
        values[0] * STEPS,
        values[1] * STEPS,
        values[2] * STEPS,
        values[3] * STEPS,
    ];
    if (scaled[0].abs() < whole::WHOLE_FROM)
        & (scaled[1].abs() < whole::WHOLE_FROM)
        & (scaled[2].abs() < whole::WHOLE_FROM)
        & (scaled[3].abs() < whole::WHOLE_FROM)
    {
        [
            whole::round_bounded(scaled[0]) * INV_STEPS,
            whole::round_bounded(scaled[1]) * INV_STEPS,
            whole::round_bounded(scaled[2]) * INV_STEPS,
            whole::round_bounded(scaled[3]) * INV_STEPS,
        ]
    } else {
        canonicalize_four_slow(values)
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[cold]
#[inline(never)]
fn canonicalize_four_slow(values: [f32; 4]) -> [f32; 4] {
    values.map(canonicalize_device_coordinate)
}

#[cfg(not(target_arch = "wasm32"))]
#[inline]
fn pixel_rect(edges: [f32; 4], width: u32, height: u32) -> Option<TargetRect> {
    if (width | height) <= MAX_BOUNDED_TARGET {
        let (wf, hf) = ((width as i32) as f32, (height as i32) as f32);
        let clamped = [
            at_least(edges[0], 0.0),
            at_least(edges[1], 0.0),
            at_most(edges[2] + 1.0, wf),
            at_most(edges[3] + 1.0, hf),
        ];
        if (clamped[0] < wf)
            & (clamped[1] < hf)
            & (clamped[0] < clamped[2])
            & (clamped[1] < clamped[3])
        {
            let px = clamped.map(|v| whole::floor_u32_bounded(v) as i32);
            let (w, h) = (px[2] - px[0], px[3] - px[1]);
            return ((w > 0) & (h > 0)).then(|| {
                (
                    px[0].unsigned_abs(),
                    px[1].unsigned_abs(),
                    w.unsigned_abs(),
                    h.unsigned_abs(),
                )
            });
        }
        return None;
    }
    pixel_rect_fallback(edges, width, height)
}

#[cfg(not(target_arch = "wasm32"))]
#[cold]
#[inline(never)]
fn pixel_rect_fallback(
    [first_x, first_y, last_x, last_y]: [f32; 4],
    width: u32,
    height: u32,
) -> Option<TargetRect> {
    let span = |first: f32, last: f32, size: u32| -> Option<(u32, u32)> {
        let first = whole::to_i32(first).max(0).unsigned_abs();
        let end = whole::to_i32(at_most(last + 1.0, whole::WHOLE_FROM))
            .max(0)
            .unsigned_abs()
            .min(size);
        (first < end).then(|| (first, end - first))
    };
    let (x, w) = span(first_x, last_x, width)?;
    let (y, h) = span(first_y, last_y, height)?;
    Some((x, y, w, h))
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
#[cfg_attr(not(target_arch = "wasm32"), inline)]
fn ulp(value: f32) -> f32 {
    let magnitude = value.abs();
    f32::from_bits(magnitude.to_bits() + 1) - magnitude
}
