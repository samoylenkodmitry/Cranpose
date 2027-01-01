use std::sync::Arc;

use cranpose_ui_graphics::{
    Brush, Color, CornerRadii, DrawPrimitive, Point, Rect, ShapeRecorder, Stroke,
};

#[cfg(not(target_arch = "wasm32"))]
use super::shape_reach::ReachCache;
use super::{
    op_bounds::{placed_snapped_bounds, run_draw_bounds},
    op_items::merge_items,
    shape_reach::{RunReach, unclipped_reach},
    *,
};
use crate::{
    geometry::snap_delta_for_anchor,
    render::{ShapeTurns, ViewportUniformParams},
    scene::{Placement, RunDraw, ShadowDraw, SnapAnchor},
    scenes::test_layers::WrittenLayer,
    scissor::target_rects_overlap,
};

#[test]
fn shadow_run_items_preserve_geometry_culling_and_first_run_window() {
    let run = |x| {
        let mut recorder = ShapeRecorder::default();
        for y in [0.0, 8.0] {
            recorder.push_primitive(DrawPrimitive::Rect {
                rect: Rect {
                    x,
                    y,
                    width: 8.0,
                    height: 8.0,
                },
                brush: Brush::solid(Color::WHITE),
                stroke: None,
            });
        }
        RunDraw::whole(
            Arc::new(recorder),
            Placement::at(Point::default(), None, None),
        )
        .unwrap()
    };
    let written = WrittenLayer::of(|scene| {
        scene.push_run(run(0.0));
        for x in [16.0, 128.0] {
            scene.push_shadow_draw(ShadowDraw {
                owner: None,
                shapes: Some(run(x)),
                post_blur_cutouts: None,
                texts: Vec::new(),
                blur_radius: 0.0,
                opacity: 1.0,
                clip: None,
                rounded_clip: None,
                z_index: 0,
            });
        }
    });
    let scene = written.view();
    let segment = PassSegment {
        first_run_window: Some(FirstRun::Window(1..2)),
        ..PassSegment::plain(scene, [0.0, 0.0], 1.0)
    };
    let items = merge_items(
        &segment,
        Rect {
            x: 0.0,
            y: 0.0,
            width: 64.0,
            height: 64.0,
        },
        (64, 64),
        Texts::Drawn,
    )
    .collect::<Vec<_>>();
    assert_eq!(items.len(), 2);
    let Item::Run(ShapeItem::Run(ordinary), window, _) = &items[0] else {
        panic!("expected the ordinary run")
    };
    assert!(std::ptr::eq(*ordinary, &scene.runs()[0]));
    assert_eq!(*window, Some(FirstRun::Window(1..2)));
    let Item::Run(ShapeItem::Run(shadow), window, _) = &items[1] else {
        panic!("expected the visible shadow run")
    };
    assert!(std::ptr::eq(
        *shadow,
        scene.shadow_draws()[0].shapes.as_ref().unwrap()
    ));
    assert_eq!(*window, None);
    assert_eq!(shadow.record_count(), 2);
    for (x, expected) in [(16.0, Some(0)), (128.0, Some(1)), (256.0, None)] {
        let mut visible = merge_items(
            &segment,
            Rect {
                x,
                y: 0.0,
                width: 8.0,
                height: 16.0,
            },
            (64, 64),
            Texts::Drawn,
        );
        match (visible.next(), expected) {
            (Some(Item::Run(ShapeItem::Run(run), None, _)), Some(index)) => assert!(std::ptr::eq(
                run,
                scene.shadow_draws()[index].shapes.as_ref().unwrap()
            )),
            (None, None) => {}
            _ => panic!("incorrect first visible shadow at x={x}"),
        }
        assert!(visible.next().is_none());
    }
}

/// A small deterministic generator for the property tests of held draws.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, below: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % u64::from(below)) as u32
    }

    // One in eight is as wide as a line of text across the target.
    fn rect(&mut self, extent: u32) -> TargetRect {
        let widest = if self.one_in(8) { extent } else { 300 };
        (
            self.next(extent),
            self.next(extent),
            self.next(widest),
            self.next(300),
        )
    }

    fn one_in(&mut self, count: u32) -> bool {
        self.next(count) == 0
    }

    fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        let many = u32::try_from(of.len()).expect("a short list");
        of[self.next(many) as usize]
    }

    // From zero up to `below`.
    fn length(&mut self, below: f32) -> f32 {
        let part = u16::try_from(self.next(1 << 16)).expect("a part of 16 bits");
        f32::from(part) / 65_536.0 * below
    }

    // Up to `reach` on either side of zero.
    fn place(&mut self, reach: f32) -> f32 {
        self.length(2.0 * reach) - reach
    }

    // How far out a number of a scene of some hundred units lies: a few of them
    // lie so far that the rounding of their sums takes pixels.
    fn spread(&mut self) -> f32 {
        if self.one_in(24) {
            self.pick(&[4_000.0, 4.0e4, 4.0e5, 4.0e6, 3.0e7])
        } else {
            400.0
        }
    }

    fn scene_rect(&mut self) -> Rect {
        let [x, y, width, height] = [(); 4].map(|()| self.spread());
        let endless = self.one_in(64);
        Rect {
            x: self.place(x),
            y: self.place(y),
            width: if endless {
                f32::INFINITY
            } else {
                self.length(width)
            },
            height: self.length(height),
        }
    }

    // One to three shapes, filled or stroked, and in a few runs a slanted line,
    // whose reach past its box is the widest; `beside` stands among them.
    fn run(&mut self, beside: Option<DrawPrimitive>) -> Option<RunDraw> {
        let mut recorder = ShapeRecorder::default();
        if let Some(shape) = beside {
            recorder.push_primitive(shape);
        }
        let [across, down] = [(); 2].map(|()| self.spread());
        let offset = Point::new(self.place(across), self.place(down));
        for _ in 0..=self.next(3) {
            let rect = self.scene_rect().translate(-offset.x, -offset.y);
            let brush = Brush::solid(Color::WHITE);
            let stroke = self.one_in(3).then(|| Stroke {
                width: self.length(12.0),
                ..Stroke::default()
            });
            recorder.push_primitive(match self.next(8) {
                0 => slanted(rect, stroke.unwrap_or_default()),
                1..=3 => DrawPrimitive::RoundRect {
                    rect,
                    brush,
                    radii: CornerRadii::uniform(self.length(20.0)),
                    stroke,
                },
                _ => DrawPrimitive::Rect {
                    rect,
                    brush,
                    stroke,
                },
            });
        }
        let anchor = Point::new(self.place(60.0), self.place(60.0));
        let anchor = (!self.one_in(3)).then(|| SnapAnchor::rigid(anchor));
        let clip = self.one_in(2).then(|| self.scene_rect());
        RunDraw::whole(Arc::new(recorder), Placement::at(offset, anchor, clip))
    }
}

// The line from the top left corner of `rect` to the bottom right one.
fn slanted(rect: Rect, stroke: Stroke) -> DrawPrimitive {
    DrawPrimitive::Line {
        rect,
        brush: Brush::solid(Color::WHITE),
        start: Point::new(rect.x, rect.y),
        end: Point::new(rect.x + rect.width, rect.y + rect.height),
        stroke,
    }
}

// The lane of a run that reaches `reach`, each held draw looked at.
fn lane_among(reach: Option<TargetRect>, held: &[Vec<TargetRect>; 4]) -> ShapeLane {
    let Some(reach) = reach else {
        return ShapeLane::Chunk;
    };
    let hits = |lane: &Vec<TargetRect>| lane.iter().any(|held| target_rects_overlap(*held, reach));
    let many = held.iter().map(Vec::len).sum::<usize>() >= 256;
    match (held.iter().any(hits), many || hits(&held[3])) {
        (false, _) => ShapeLane::Chunk,
        (true, true) => ShapeLane::Flush,
        (true, false) => ShapeLane::Behind(reach),
    }
}

// The draws of `held` by their lanes: glyphs, images, shapes behind them, glyphs
// behind those.
fn hold_all(held: &[Vec<TargetRect>; 4], viewport: ViewportUniformParams) -> HeldDraws {
    let mut lanes = HeldDraws::default();
    let [glyphs, images, shapes, behind] = held;
    lanes.hold(0..1, glyphs.iter().copied());
    for image in images {
        lanes.hold_image(0..1, viewport, *image);
    }
    for shape in shapes {
        lanes.hold_shapes(*shape);
    }
    lanes.hold_behind(behind.iter().copied());
    lanes
}

#[test]
fn held_glyphs_answer_as_checking_every_one_of_them() {
    let mut random = Lcg(7);
    for extent in [300, 2_200, 6_000] {
        for _ in 0..200 {
            let mut pending = HeldDraws::default();
            let held: Vec<TargetRect> = (0..random.next(40)).map(|_| random.rect(extent)).collect();
            pending.hold(0..1, held.iter().copied());
            for _ in 0..20 {
                let query = random.rect(extent);
                let expected = held.iter().any(|rect| target_rects_overlap(*rect, query));
                assert_eq!(
                    pending.overlaps(query),
                    expected,
                    "{held:?} against {query:?}"
                );
            }
            assert!(pending.take().glyphs.is_some());
            assert!(
                !pending.overlaps((0, 0, extent, extent)),
                "taking forgets every one of them"
            );
        }
    }
}

// The order of the draws hangs on this: a run that is told to overlap nothing
// draws ahead of all that is held.
#[test]
fn a_run_goes_to_the_lane_that_a_look_at_every_held_draw_gives() {
    let mut random = Lcg(11);
    let viewport = viewport_at([0.0; 2], SegmentTransform::Identity);
    let (mut chunk, mut behind, mut flush) = (0, 0, 0);
    for _ in 0..4_000 {
        let most = if random.one_in(16) { 90 } else { 6 };
        let held = [(); 4].map(|()| {
            let count = random.next(most);
            (0..count).map(|_| random.rect(2_200)).collect::<Vec<_>>()
        });
        let lanes = hold_all(&held, viewport);
        for _ in 0..8 {
            let reach = (!random.one_in(16)).then(|| random.rect(2_200));
            let lane = lanes.place_shapes(reach);
            match &lane {
                ShapeLane::Chunk => chunk += 1,
                ShapeLane::Behind(_) => behind += 1,
                ShapeLane::Flush => flush += 1,
            }
            assert_eq!(lane, lane_among(reach, &held), "{reach:?} among {held:?}");
        }
    }
    assert!(
        chunk > 1_000 && behind > 1_000 && flush > 1_000,
        "each lane was given: {chunk} chunk, {behind} behind, {flush} flush"
    );
}

fn viewport_at(offset: [f32; 2], transform: SegmentTransform) -> ViewportUniformParams {
    ViewportUniformParams {
        width: 1_080,
        height: 2_200,
        offset,
        transform,
        origin: [0.0; 2],
        depth_base: 0.0,
        viewport: None,
    }
}

// Where a run of the reach tests is drawn: the scene's scale and the target's
// origin in its device pixels.
#[derive(Clone, Copy, Debug)]
struct View {
    scale: f32,
    offset: [f32; 2],
    transform: SegmentTransform,
}

impl View {
    fn random(random: &mut Lcg) -> Self {
        let across = random.spread();
        let offset = [random.place(across), random.place(300.0)];
        Self {
            scale: random.pick(&[0.37, 1.0, 1.5, 2.625, 3.0]),
            offset: if random.one_in(2) {
                offset.map(f32::round)
            } else {
                offset
            },
            transform: SegmentTransform::Identity,
        }
    }

    // What `draw` reaches here within its clip and without it.
    fn reaches(self, draw: &RunDraw) -> [Option<TargetRect>; 2] {
        let written = WrittenLayer::of(|_| {});
        let segment = PassSegment::plain(written.view(), self.offset, self.scale);
        let bound = viewport_at(self.offset, self.transform);
        let binding = SegmentBinding {
            uniform_slot: 0,
            bound,
            scissor: None,
        };
        let turns = ShapeTurns::of(self.transform, false);
        let run = SegmentRun::new(&segment, bound, binding, ([0.0; 2], None), turns);
        let whole = placed_snapped_bounds(draw.bounds, &draw.placement, self.scale);
        let item = ShapeItem::Run(draw);
        [
            run_draw_bounds(draw, self.scale)
                .and_then(|bounds| RunReach::new(item, bounds, &run).get()),
            unclipped_reach(item, whole, &run),
        ]
    }

    // The outermost pixels, left, top, right and bottom, that the shape stage
    // of an upright view colours for the rects of `draw` cut by `clip`, where a pixel's centre lies
    // less than half a pixel past an edge, past the least coverage kept. The
    // edges are worked out in `f64`. `moved` of what the sums of the shape stage
    // lose at most puts them outward; that loss in pixels comes along.
    fn coloured(self, draw: &RunDraw, clip: Option<Rect>, moved: f64) -> (Option<[f64; 4]>, f64) {
        // No pass draws a run that its clip leaves nothing of.
        if clip.is_some() && run_draw_bounds(draw, self.scale).is_none() {
            return (None, 0.0);
        }
        let placement = &draw.placement;
        let delta = placement
            .snap_anchor()
            .map_or_default(|anchor| snap_delta_for_anchor(anchor, self.scale));
        let (shapes, scale) = (draw.bounds, f64::from(self.scale));
        let target = viewport_at(self.offset, self.transform);
        let mut lost: f64 = 0.0;
        let mut axis = |numbers: [f32; 5], clip: Option<[f32; 2]>, size: u32| {
            let [start, length, delta, place, offset] = numbers.map(f64::from);
            let ends = [start + delta, start + delta + length];
            let largest = ends[0].abs().max(ends[1].abs()) + place.abs();
            let error = 2.0 * (largest * scale + offset.abs()) * f64::from(f32::EPSILON);
            lost = lost.max(error);
            let mut edges = [
                ends[0] * scale - moved * error,
                ends[1] * scale + moved * error,
            ];
            if placement.has_snap_anchor() {
                edges = edges.map(|edge| (edge * 16.0).round() / 16.0);
            }
            if let Some([start, length]) = clip {
                // The scissor of a clip rounds its edges to sixteenths.
                let [start, length] = [start, length].map(|side| f64::from(side) * scale);
                edges[0] = edges[0].max(start - 1.0 / 32.0);
                edges[1] = edges[1].min(start + length + 1.0 / 32.0);
                lost = lost.max(4.0 * (start.abs() + length) * f64::from(f32::EPSILON));
            }
            let first = (edges[0] - offset - 1.0 + 0.001).ceil().max(0.0);
            let last = (edges[1] - offset - 0.001).floor();
            let last = last.min(f64::from(size) - 1.0);
            (first <= last).then_some([first, last])
        };
        let [across, down] = self.offset;
        let x = axis(
            [shapes.x, shapes.width, delta.x, placement.offset.x, across],
            clip.map(|clip| [clip.x, clip.width]),
            target.width,
        );
        let y = axis(
            [shapes.y, shapes.height, delta.y, placement.offset.y, down],
            clip.map(|clip| [clip.y, clip.height]),
            target.height,
        );
        let pixels = x
            .zip(y)
            .map(|([left, right], [top, bottom])| [left, top, right, bottom]);
        (pixels, lost)
    }
}

// The left, the top, the right and the bottom pixel of `rect`.
fn outermost((x, y, width, height): TargetRect) -> [f64; 4] {
    let [x, y, width, height] = [x, y, width, height].map(f64::from);
    [x, y, x + width - 1.0, y + height - 1.0]
}

// How far `reach` goes past each of the outermost pixels `held`.
fn past(reach: Option<TargetRect>, held: [f64; 4]) -> [f64; 4] {
    let [left, top, right, bottom] = outermost(reach.unwrap_or_default());
    [
        held[0] - left,
        held[1] - top,
        right - held[2],
        bottom - held[3],
    ]
}

// The reach is what the held draws and the scissors of the slots go by, so a pixel
// that the shape stage colours outside it is a wrong picture.
#[test]
fn a_reach_holds_the_pixels_that_the_rects_of_a_run_colour() {
    let mut random = Lcg(13);
    let (mut near, mut far) = (0, 0);
    for _ in 0..40_000 {
        let view = View::random(&mut random);
        let Some(draw) = random.run(None).filter(RunDraw::holds_only_rects) else {
            continue;
        };
        let clips = [draw.placement.clip(), None];
        let reaches = view.reaches(&draw);
        if let [Some(within), whole] = reaches {
            assert!(
                past(whole, outermost(within))
                    .iter()
                    .all(|past| *past >= 0.0),
                "a clip leaves {within:?} of {whole:?}"
            );
        }
        for (reach, clip) in reaches.into_iter().zip(clips) {
            for moved in [-1.0, 0.0, 1.0] {
                let (Some(pixels), lost) = view.coloured(&draw, clip, moved) else {
                    continue;
                };
                let past = past(reach, pixels);
                let most = if lost < 0.01 { 1.0 } else { f64::INFINITY };
                assert!(
                    past.iter().all(|past| (0.0..=most).contains(past)),
                    "{reach:?} is {past:?} past {pixels:?} of {:?} in {clip:?}, {view:?}",
                    draw.bounds
                );
                if lost < 0.01 { near += 1 } else { far += 1 }
            }
        }
    }
    assert!(
        near > 10_000 && far > 1_000,
        "each kind of run was asked: {near} near, {far} far"
    );
}

// A coordinate that is not finite, such as one of a chart that divides by zero,
// takes its own shape away and none beside it.
#[test]
fn a_reach_holds_what_stands_beside_a_shape_that_is_not_finite() {
    let mut random = Lcg(17);
    let (mut upright, mut turned) = (0, 0);
    for _ in 0..40_000 {
        let mut view = View::random(&mut random);
        if random.one_in(4) {
            let (sin, cos) = random.place(3.0).sin_cos();
            let place = [random.place(400.0), 900.0];
            view.transform = SegmentTransform::affine([cos, -sin, sin, cos], place)
                .expect("a turn is invertible");
        }
        let mut lost = [(); 4].map(|()| random.place(400.0));
        for _ in 0..=random.next(2) {
            lost[random.next(4) as usize] =
                random.pick(&[f32::INFINITY, f32::NEG_INFINITY, f32::NAN]);
        }
        let [x, y, width, height] = lost;
        let lost = Rect {
            x,
            y,
            width,
            height,
        };
        let shape = if random.one_in(2) {
            slanted(lost, Stroke::default())
        } else {
            DrawPrimitive::Rect {
                rect: lost,
                brush: Brush::solid(Color::WHITE),
                stroke: None,
            }
        };
        let state = random.0;
        let finite = |run: &RunDraw| run.holds_only_rects() && run.bounds.width.is_finite();
        let alone = random.run(None).filter(finite);
        random.0 = state;
        let (Some(alone), Some(beside)) = (alone, random.run(Some(shape))) else {
            continue;
        };
        let clips = [alone.placement.clip(), None];
        let reaches = view.reaches(&beside).into_iter().zip(view.reaches(&alone));
        for ((reach, reach_alone), clip) in reaches.zip(clips) {
            // A turned view's reach takes a pixel more than it needs on each side.
            let (coloured, rounding) = view.coloured(&alone, clip, 0.0);
            let (pixels, least) = if view.transform.is_identity() {
                (coloured, 0.0)
            } else {
                (reach_alone.map(outermost), -1.0)
            };
            // Far bounds round to other units beside other shapes.
            let Some(pixels) = pixels.filter(|_| rounding < 0.01) else {
                continue;
            };
            let past = past(reach, pixels);
            assert!(
                past.iter().all(|past| *past >= least),
                "{reach:?} is {past:?} past {pixels:?} of {:?} beside {lost:?}, {view:?}",
                alone.bounds
            );
            if view.transform.is_identity() {
                upright += 1;
            } else {
                turned += 1;
            }
        }
    }
    assert!(
        upright > 10_000 && turned > 3_000,
        "each kind of view was asked: {upright} upright, {turned} turned"
    );
}

#[cfg(not(target_arch = "wasm32"))]
fn assert_cached_reach_matches(
    cache: &mut ReachCache,
    written: &WrittenLayer,
    rect: Rect,
    idx: usize,
    placement: Placement,
    scale: f32,
    offset: [f32; 2],
) {
    let mut recorder = ShapeRecorder::default();
    recorder.push_primitive(DrawPrimitive::Rect {
        rect,
        brush: Brush::solid(Color::WHITE),
        stroke: None,
    });
    let draw = RunDraw::whole(Arc::new(recorder), placement).expect("rect records a run");
    let segment = PassSegment::plain(written.view(), offset, scale);
    let bound = viewport_at(offset, SegmentTransform::Identity);
    let binding = SegmentBinding {
        uniform_slot: 0,
        bound,
        scissor: None,
    };
    let turns = ShapeTurns::of(SegmentTransform::Identity, false);
    let run = SegmentRun::new(&segment, bound, binding, ([0.0; 2], None), turns);
    let item = ShapeItem::Run(&draw);
    let bounds = placed_snapped_bounds(draw.bounds, &draw.placement, scale);
    assert_eq!(
        RunReach::new(item, bounds, &run).cached(cache),
        RunReach::new(item, bounds, &run).get(),
        "cached reach diverged from uncached at case {idx}"
    );
    let inf_bounds = Rect {
        x: f32::INFINITY,
        ..bounds
    };
    assert_eq!(
        RunReach::new(item, inf_bounds, &run).cached(cache),
        RunReach::new(item, inf_bounds, &run).get(),
        "cached reach diverged on infinite edge at case {idx}"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn reach_cache_matches_uncached_across_alternating_clips_scales_and_snaps() {
    let written = WrittenLayer::of(|_| {});
    let mk = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    let rect = mk(4.0, 6.0, 48.0, 22.0);
    let clip_a = mk(10.0, 8.0, 80.0, 50.0);
    let clip_b = mk(24.0, 12.0, 60.0, 40.0);
    let clip_c = mk(0.0, 0.0, 30.0, 20.0);
    let snap_zero = Some(SnapAnchor::rigid(Point::ZERO));
    let snap_a = Some(SnapAnchor::rigid(Point::new(0.3, 0.7)));
    let snap_b = Some(SnapAnchor::rigid(Point::new(1.6, 2.4)));
    let cases = [
        (
            Placement::at(Point::new(8.0, 6.0), None, Some(clip_a)),
            2.0,
            [0.0, 0.0],
        ),
        (
            Placement::at(Point::new(12.0, 9.0), snap_zero, Some(clip_a)),
            2.0,
            [0.0, 0.0],
        ),
        (
            Placement::at(Point::new(14.0, 10.0), snap_a, Some(clip_b)),
            2.0,
            [0.0, 0.0],
        ),
        (
            Placement::at(Point::new(16.0, 12.0), snap_a, Some(clip_a)),
            2.0,
            [0.0, 0.0],
        ),
        (
            Placement::at(Point::new(18.0, 14.0), snap_b, Some(clip_a)),
            2.0,
            [0.0, 0.0],
        ),
        (
            Placement::at(Point::new(18.0, 14.0), snap_b, Some(clip_a)),
            1.5,
            [0.0, 0.0],
        ),
        (
            Placement::at(Point::new(18.0, 14.0), snap_b, Some(clip_a)),
            2.0,
            [12.5, -3.25],
        ),
        (
            Placement::at(Point::new(20.0, 16.0), snap_a, Some(clip_c)),
            2.0,
            [0.0, 0.0],
        ),
        (
            Placement::at(Point::new(22.0, 18.0), snap_a, None),
            2.0,
            [0.0, 0.0],
        ),
        (
            Placement::at(Point::new(f32::NAN, 10.0), snap_a, Some(clip_a)),
            2.0,
            [0.0, 0.0],
        ),
    ];
    let mut cache = ReachCache::default();
    for (idx, (placement, scale, offset)) in cases.into_iter().enumerate() {
        assert_cached_reach_matches(&mut cache, &written, rect, idx, placement, scale, offset);
    }
}

#[test]
fn rect_box_overlap_matches_rect_intersect_for_non_finite_rects() {
    let viewport = Rect {
        x: 0.0,
        y: 0.0,
        width: 200.0,
        height: 100.0,
    };
    let viewport_box = rect_box(viewport);
    let cases = [
        Rect {
            x: 2.0,
            y: f32::NEG_INFINITY,
            width: 188.0,
            height: f32::INFINITY,
        },
        Rect {
            x: f32::INFINITY,
            y: 10.0,
            width: f32::NEG_INFINITY,
            height: 20.0,
        },
        Rect {
            x: f32::NEG_INFINITY,
            y: 10.0,
            width: 4.0,
            height: 20.0,
        },
        Rect {
            x: f32::INFINITY,
            y: 10.0,
            width: 4.0,
            height: 20.0,
        },
        Rect {
            x: f32::NAN,
            y: 10.0,
            width: 20.0,
            height: 20.0,
        },
        Rect {
            x: 10.0,
            y: 10.0,
            width: f32::NAN,
            height: 20.0,
        },
        Rect {
            x: 10.0,
            y: 10.0,
            width: 0.0,
            height: 20.0,
        },
        Rect {
            x: 10.0,
            y: 10.0,
            width: -5.0,
            height: 20.0,
        },
    ];
    for candidate in cases {
        let box_hit = op_bounds::boxes_overlap(rect_box(candidate), viewport_box);
        let rect_hit = candidate.intersect(viewport).is_some();
        assert_eq!(
            box_hit, rect_hit,
            "rect_box overlap must match Rect::intersect for {candidate:?}"
        );
    }
}
