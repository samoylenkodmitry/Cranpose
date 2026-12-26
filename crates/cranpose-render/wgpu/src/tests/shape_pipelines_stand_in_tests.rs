use std::sync::{Arc, Mutex};

use cranpose_ui_graphics::{
    BRUSH_KIND_LINEAR, BlendMode, FRAGMENT_KIND_FILL, FRAGMENT_KIND_STROKE,
    FRAGMENT_KIND_TRAPEZOID, RecordLane, RecordSegment,
};

use super::{KeyedBuild, ShapePipelines};
use crate::{
    ablation::ShapeAblation,
    pipeline_compiler::PipelineCompiler,
    pipeline_recorder::PipelineRecorder,
    render::{RunTier, SegmentClip, ShapeDepth, ShapePipelineKey, ShapeTurns, ShapeVariant},
    run_store::PathLayout,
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
    settled: KeyList,
}

impl KeyedBuild for BrowserBuilder {
    type Output = (ShapePipelineKey, KeyList, KeyList);

    fn build(&self, key: ShapePipelineKey) -> Self::Output {
        self.built.lock().expect("built keys").push(key);
        (key, Arc::clone(&self.landed), Arc::clone(&self.settled))
    }

    fn landed((key, landed, _): &Self::Output) -> bool {
        landed.lock().expect("landed keys").contains(key)
    }

    fn await_ready((key, landed, settled): &Self::Output) -> bool {
        landed.lock().expect("landed keys").contains(key)
            || settled.lock().expect("settled keys").contains(key)
    }
}

/// Keys a test lists, shared with the builder that lists them.
type KeyList = Arc<Mutex<Vec<ShapePipelineKey>>>;

struct BrowserLists {
    built: KeyList,
    landed: KeyList,
    settled: KeyList,
}

/// Pipelines that stand in as in a browser, with the keys built and the
/// keys whose pipelines landed.
fn browser_pipelines() -> (ShapePipelines<BrowserBuilder>, BrowserLists) {
    let built = Arc::new(Mutex::new(Vec::new()));
    let landed = Arc::new(Mutex::new(Vec::new()));
    let settled = Arc::new(Mutex::new(Vec::new()));
    let pipelines = ShapePipelines::new(
        BrowserBuilder {
            built: Arc::clone(&built),
            landed: Arc::clone(&landed),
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
            .get(key, PathLayout::Sides)
            .map(|((built, _, _), fallback)| (*built, fallback))
    };
    assert_eq!(
        drawn(&pipelines, plain),
        None,
        "an unlanded universal pipeline stays unavailable instead of skipping draws silently"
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
    assert!(pipelines.get(plain, PathLayout::Sides).is_none());
    lists.settled.lock().expect("settled keys").push(general);
    pipelines.ensure(plain);
    assert_eq!(
        pipelines
            .get(plain, PathLayout::Sides)
            .map(|((key, _, _), fallback)| (*key, fallback)),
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

#[test]
fn browser_ensure_reports_waiting_while_universal_pipeline_compiles() {
    let (mut pipelines, lists) = browser_pipelines();
    let plain = fill(RunTier::Arena, false);
    let general = plain.universal();
    assert!(
        pipelines.ensure(plain),
        "pending universal shape pipeline must request the mesh stand-in"
    );
    assert!(
        pipelines.ensure(plain),
        "repeated preparation stays waiting until the universal pipeline lands"
    );
    lists.landed.lock().expect("landed keys").push(general);
    assert!(
        !pipelines.ensure(plain),
        "once the universal pipeline lands, shapes stop waiting on the mesh stand-in"
    );
}

fn shape_key(kind: u32, clip: SegmentClip, vertex_gradient: bool) -> ShapePipelineKey {
    let segment = RecordSegment {
        lane: RecordLane::Shapes,
        start: 0,
        count: 1,
        blend: BlendMode::SrcOver,
        gradient: false,
        vertex_gradient,
        brushes: if vertex_gradient {
            1 << BRUSH_KIND_LINEAR
        } else {
            1
        },
        kinds: 1 << kind,
        band_class: 0,
        interiors: false,
        occluders: false,
        bare_interiors: false,
    };
    ShapePipelineKey {
        blend_mode: BlendMode::SrcOver,
        tier: RunTier::Arena,
        variant: ShapeVariant::of_segment(
            &segment,
            clip,
            ShapeAblation::default(),
            false,
            (true, true),
        ),
        turns: ShapeTurns::None,
        depth: ShapeDepth::Off,
    }
}

fn backend_pipelines(
    backend: wgpu::Backend,
) -> (ShapePipelines<BrowserBuilder>, KeyList, PipelineRecorder) {
    let built = Arc::new(Mutex::new(Vec::new()));
    let landed = Arc::new(Mutex::new(Vec::new()));
    let settled = Arc::new(Mutex::new(Vec::new()));
    let recorder = PipelineRecorder::default();
    let pipelines = ShapePipelines::new(
        BrowserBuilder {
            built: Arc::clone(&built),
            landed,
            settled,
        },
        backend,
        &PipelineCompiler::inactive(),
        [],
        recorder.clone(),
    );
    (pipelines, built, recorder)
}

#[test]
fn webgl_reuses_built_clip_superset_without_building_narrower_clip_variant() {
    let (mut gl, gl_built, recorder) = backend_pipelines(wgpu::Backend::Gl);
    let rounded_stroke = shape_key(FRAGMENT_KIND_STROKE, SegmentClip::Rounded, false);
    let tested_stroke = shape_key(FRAGMENT_KIND_STROKE, SegmentClip::Tested, false);
    let untested_stroke = shape_key(FRAGMENT_KIND_STROKE, SegmentClip::Untested, false);
    let rounded_trap = shape_key(FRAGMENT_KIND_TRAPEZOID, SegmentClip::Rounded, true);
    let tested_trap = shape_key(FRAGMENT_KIND_TRAPEZOID, SegmentClip::Tested, true);
    let untested_trap = shape_key(FRAGMENT_KIND_TRAPEZOID, SegmentClip::Untested, true);

    gl.build_ahead(rounded_stroke);
    gl.build_ahead(rounded_trap);
    assert_eq!(built(&gl_built), vec![rounded_stroke, rounded_trap]);

    for (narrow, expected) in [
        (tested_stroke, rounded_stroke),
        (untested_stroke, rounded_stroke),
        (tested_trap, rounded_trap),
        (untested_trap, rounded_trap),
    ] {
        assert!(
            !gl.ensure(narrow),
            "superset must satisfy draw synchronously"
        );
        assert_eq!(
            gl.get(narrow, PathLayout::Sides)
                .map(|((key, _, _), fallback)| (*key, fallback)),
            Some((expected, false)),
            "narrower clip variant must reuse built superset without stand-in fallback"
        );
    }
    assert_eq!(
        built(&gl_built),
        vec![rounded_stroke, rounded_trap],
        "reusing clip supersets on WebGL2 must build zero narrower clip variants"
    );
    let recorded_shapes: Vec<u64> = recorder
        .drawn()
        .shapes
        .iter()
        .map(|entry| entry.entry)
        .collect();
    assert_eq!(
        recorded_shapes,
        vec![rounded_stroke.to_bits(), rounded_trap.to_bits()],
        "recorder must note the reused superset keys, not unbuilt narrow keys"
    );

    // When both Tested and Rounded are built, Untested picks the narrower Tested variant.
    let tested_fill = shape_key(FRAGMENT_KIND_FILL, SegmentClip::Tested, false);
    let rounded_fill = shape_key(FRAGMENT_KIND_FILL, SegmentClip::Rounded, false);
    let untested_fill = shape_key(FRAGMENT_KIND_FILL, SegmentClip::Untested, false);
    gl.build_ahead(tested_fill);
    gl.build_ahead(rounded_fill);
    assert!(!gl.ensure(untested_fill));
    assert_eq!(
        gl.get(untested_fill, PathLayout::Sides)
            .map(|((key, _, _), fallback)| (*key, fallback)),
        Some((tested_fill, false))
    );

    // Depth interior keys have no rounded variant and never map to a clip superset.
    let interior_key = ShapePipelineKey {
        depth: ShapeDepth::Interior,
        ..tested_fill
    };
    assert_eq!(interior_key.clip_supersets(), [None, None]);

    // Native backends keep specialized clip pipelines instead of reusing Rounded.
    let (mut vk, vk_built, _) = backend_pipelines(wgpu::Backend::Vulkan);
    vk.build_ahead(rounded_stroke);
    assert!(!vk.ensure(tested_stroke));
    assert_eq!(built(&vk_built), vec![rounded_stroke, tested_stroke]);
}

struct ParallelGlBuilder {
    built: KeyList,
    landed: KeyList,
}

impl KeyedBuild for ParallelGlBuilder {
    type Output = (ShapePipelineKey, KeyList);

    fn build(&self, key: ShapePipelineKey) -> Self::Output {
        self.built.lock().expect("built keys").push(key);
        (key, Arc::clone(&self.landed))
    }

    fn checks_readiness(&self, backend: wgpu::Backend) -> bool {
        backend == wgpu::Backend::Gl
    }

    fn landed((key, landed): &Self::Output) -> bool {
        landed.lock().expect("landed keys").contains(key)
    }
}

#[test]
fn parallel_gl_clip_superset_latches_readiness_and_reports_pending_without_rebuilding() {
    let built_keys = Arc::new(Mutex::new(Vec::new()));
    let landed = Arc::new(Mutex::new(Vec::new()));
    let mut gl = ShapePipelines::new(
        ParallelGlBuilder {
            built: Arc::clone(&built_keys),
            landed: Arc::clone(&landed),
        },
        wgpu::Backend::Gl,
        &PipelineCompiler::inactive(),
        [],
        PipelineRecorder::default(),
    );
    let rounded_stroke = shape_key(FRAGMENT_KIND_STROKE, SegmentClip::Rounded, false);
    let tested_stroke = shape_key(FRAGMENT_KIND_STROKE, SegmentClip::Tested, false);
    gl.build_ahead(rounded_stroke);
    assert!(
        gl.ensure(tested_stroke),
        "compiling superset must report waiting without building the narrower clip variant"
    );
    assert!(
        gl.pending(tested_stroke).is_some(),
        "pending must resolve to the compiling clip superset"
    );
    assert_eq!(built(&built_keys), vec![rounded_stroke]);

    landed.lock().expect("landed keys").push(rounded_stroke);
    assert!(!gl.ensure(tested_stroke));
    assert_eq!(
        gl.get(tested_stroke, PathLayout::Sides)
            .map(|((key, _), fallback)| (*key, fallback)),
        Some((rounded_stroke, false))
    );
    assert_eq!(built(&built_keys), vec![rounded_stroke]);
}
