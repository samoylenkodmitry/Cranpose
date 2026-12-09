use std::sync::{Arc, Mutex};

use cranpose_ui_graphics::{
    BRUSH_KIND_LINEAR, BlendMode, FRAGMENT_KIND_FILL, RecordLane, RecordSegment,
};

use super::{KeyedBuild, ShapePipelines};
use crate::{
    ablation::ShapeAblation,
    pipeline_compiler::PipelineCompiler,
    pipeline_recorder::PipelineRecorder,
    render::{RunTier, SegmentClip, ShapeDepth, ShapePipelineKey, ShapeTurns, ShapeVariant},
};

/// A rect fill's key in `tier`, plain or with a gradient: specialized keys
/// one universal pipeline stands in for.
fn fill(tier: RunTier, gradient: bool) -> ShapePipelineKey {
    let segment = RecordSegment {
        lane: RecordLane::Shapes,
        start: 0,
        count: 1,
        blend: BlendMode::SrcOver,
        gradient,
        vertex_gradient: false,
        brushes: if gradient { 1 << BRUSH_KIND_LINEAR } else { 1 },
        kinds: 1 << FRAGMENT_KIND_FILL,
        band_class: 0,
        interiors: false,
        occluders: false,
        bare_interiors: false,
    };
    ShapePipelineKey {
        blend_mode: BlendMode::SrcOver,
        tier,
        variant: ShapeVariant::of_segment(
            &segment,
            SegmentClip::Tested,
            ShapeAblation::default(),
            false,
            (true, true),
        ),
        turns: ShapeTurns::None,
        depth: ShapeDepth::Off,
    }
}

fn built(list: &Mutex<Vec<ShapePipelineKey>>) -> Vec<ShapePipelineKey> {
    list.lock().expect("built keys").clone()
}

/// Builds each key as itself, as a browser compiling in the background
/// does: a pipeline draws once `landed` lists its key.
struct BrowserBuilder {
    built: KeyList,
    landed: KeyList,
    awaited: KeyList,
    settled: KeyList,
}

impl KeyedBuild for BrowserBuilder {
    type Output = (ShapePipelineKey, KeyList, KeyList, KeyList);

    fn build(&self, key: ShapePipelineKey) -> Self::Output {
        self.built.lock().expect("built keys").push(key);
        (
            key,
            Arc::clone(&self.landed),
            Arc::clone(&self.awaited),
            Arc::clone(&self.settled),
        )
    }

    fn landed((key, landed, _, _): &Self::Output) -> bool {
        landed.lock().expect("landed keys").contains(key)
    }

    fn await_ready((key, landed, awaited, settled): &Self::Output) -> bool {
        if landed.lock().expect("landed keys").contains(key)
            || settled.lock().expect("settled keys").contains(key)
        {
            return true;
        }
        awaited.lock().expect("awaited keys").push(*key);
        false
    }
}

/// Keys a test lists, shared with the builder that lists them.
type KeyList = Arc<Mutex<Vec<ShapePipelineKey>>>;

struct BrowserLists {
    built: KeyList,
    landed: KeyList,
    awaited: KeyList,
    settled: KeyList,
}

/// Pipelines that stand in as in a browser, with the keys built and the
/// keys whose pipelines landed.
fn browser_pipelines() -> (ShapePipelines<BrowserBuilder>, BrowserLists) {
    let built = Arc::new(Mutex::new(Vec::new()));
    let landed = Arc::new(Mutex::new(Vec::new()));
    let awaited = Arc::new(Mutex::new(Vec::new()));
    let settled = Arc::new(Mutex::new(Vec::new()));
    let pipelines = ShapePipelines::new(
        BrowserBuilder {
            built: Arc::clone(&built),
            landed: Arc::clone(&landed),
            awaited: Arc::clone(&awaited),
            settled: Arc::clone(&settled),
        },
        wgpu::Backend::BrowserWebGpu,
        &PipelineCompiler::inactive(),
        [],
        PipelineRecorder::default(),
    );
    (
        pipelines,
        BrowserLists {
            built,
            landed,
            awaited,
            settled,
        },
    )
}

#[test]
fn browser_draws_take_the_universal_pipeline_until_their_own_compiled_in_the_background() {
    let (mut pipelines, lists) = browser_pipelines();
    let plain = fill(RunTier::Arena, false);
    let gradient = fill(RunTier::Arena, true);
    let general = plain.universal();
    assert_eq!(general, gradient.universal());

    pipelines.ensure(plain);
    pipelines.ensure(gradient);
    pipelines.build_wanted();
    assert_eq!(
        built(&lists.built),
        vec![general],
        "the first screen compiles one universal pipeline for both"
    );
    let drawn = |pipelines: &ShapePipelines<BrowserBuilder>, key| {
        pipelines
            .get(key)
            .map(|((built, _, _, _), fallback)| (*built, fallback))
    };
    assert_eq!(
        drawn(&pipelines, plain),
        None,
        "an unlanded universal pipeline stays unavailable instead of skipping draws silently"
    );
    assert_eq!(
        built(&lists.awaited),
        vec![general, general],
        "readiness is awaited in preparation once per unready ensure call"
    );
    let awaited_after_prepare = built(&lists.awaited).len();
    assert_eq!(drawn(&pipelines, plain), None);
    assert_eq!(
        built(&lists.awaited).len(),
        awaited_after_prepare,
        "draw lookup must not re-query pipeline readiness"
    );

    lists.landed.lock().expect("landed keys").push(general);
    assert_eq!(
        drawn(&pipelines, plain),
        None,
        "latched readiness updates on the next preparation pass, not per draw"
    );
    pipelines.ensure(plain);
    assert_eq!(drawn(&pipelines, plain), Some((general, true)));

    pipelines.begin_frame();
    pipelines.ensure(plain);
    pipelines.ensure(gradient);
    pipelines.build_in_background();
    pipelines.build_wanted();
    assert_eq!(
        built(&lists.built),
        vec![general, plain, gradient],
        "once the browser compiles in the background, each specialized one builds"
    );
    assert_eq!(
        drawn(&pipelines, plain),
        Some((general, true)),
        "until it compiled, the universal one draws"
    );
    assert_eq!(
        built(&lists.awaited).len(),
        awaited_after_prepare,
        "drawing with the ready universal pipeline does not mark the specialized one left out"
    );

    lists.landed.lock().expect("landed keys").push(plain);
    pipelines.ensure(plain);
    assert_eq!(drawn(&pipelines, plain), Some((plain, false)));
    assert_eq!(drawn(&pipelines, gradient), Some((general, true)));
}

#[test]
fn settled_failed_universal_pipeline_stops_reporting_unavailable_on_draw() {
    let (mut pipelines, lists) = browser_pipelines();
    let plain = fill(RunTier::Arena, false);
    let general = plain.universal();
    pipelines.ensure(plain);
    assert!(pipelines.get(plain).is_none());
    lists.settled.lock().expect("settled keys").push(general);
    pipelines.ensure(plain);
    assert_eq!(
        pipelines
            .get(plain)
            .map(|((key, _, _, _), fallback)| (*key, fallback)),
        Some((general, true))
    );
}

// A frame that keeps the stand-ins of the frame before draws none of them
// again: the pipelines they stand in for still build, and each landing is
// told once, for a frame to draw the stand-ins again.
#[test]
fn a_browser_builds_what_its_first_frames_stood_in_for_though_no_frame_draws_it_again() {
    let (mut pipelines, lists) = browser_pipelines();
    let (list, landed) = (lists.built, lists.landed);
    let plain = fill(RunTier::Arena, false);
    let gradient = fill(RunTier::Arena, true);

    pipelines.begin_frame();
    pipelines.ensure(plain);
    pipelines.ensure(gradient);
    pipelines.build_wanted();
    pipelines.begin_frame();
    pipelines.build_wanted();
    assert_eq!(built(&list), vec![plain.universal()]);

    pipelines.build_in_background();
    pipelines.begin_frame();
    pipelines.build_wanted();
    assert_eq!(
        built(&list),
        vec![plain.universal(), plain, gradient],
        "once the browser compiles in the background"
    );
    pipelines.count_landings();
    assert_eq!(pipelines.landings(), 0, "none landed yet");

    landed.lock().expect("landed keys").push(plain);
    pipelines.count_landings();
    assert_eq!(pipelines.landings(), 1);
    pipelines.count_landings();
    assert_eq!(pipelines.landings(), 1, "a landing is counted once");
    landed.lock().expect("landed keys").push(gradient);
    pipelines.count_landings();
    assert_eq!(pipelines.landings(), 2);
}

#[test]
fn a_browser_builds_the_universal_pipeline_for_a_recorded_first_screen() {
    let (mut pipelines, lists) = browser_pipelines();
    let list = lists.built;
    let plain = fill(RunTier::Arena, false);
    pipelines.build_ahead(plain);
    assert_eq!(built(&list), vec![plain.universal()]);
}
