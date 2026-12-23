use std::{
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use cranpose_core::debug_toggles::{debug_toggle_os, set_debug_toggle_os};
use cranpose_render_common::{
    Renderer,
    graph::{CachePolicy, LayerNode, ProjectiveTransform, RenderNode},
};
use cranpose_render_wgpu::{
    CapturedFrame, CompileHoldGuard, pipeline_disk_cache::whole_reads, pipelines_created,
    pipelines_created_off_frame,
};
use cranpose_ui_graphics::{
    Brush, Color, CornerRadii, DrawPrimitive, LiquidGlassRect, LiquidGlassSpec, Rect, RenderEffect,
    Size, Stroke, liquid_glass_effect,
};

use crate::{
    shared_test_support,
    support::{
        self,
        glass_page::{GlassFolds, panes_page},
    },
};

const CACHE_FILE: &str = "CRANPOSE_PIPELINE_CACHE_FILE";
const CACHE_ENABLED: &str = "CRANPOSE_PIPELINE_DISK_CACHE";

pub(crate) struct CacheFiles {
    root: PathBuf,
    previous_file: Option<OsString>,
    previous_enabled: Option<OsString>,
}

impl CacheFiles {
    pub(crate) fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock follows the Unix epoch")
            .as_nanos();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../target/test-output")
            .join(format!(
                "cranpose-cache-lifecycle-{}-{stamp}",
                std::process::id()
            ));
        fs::create_dir_all(&root).expect("create cache lifecycle directory");
        let files = Self {
            root,
            previous_file: debug_toggle_os(CACHE_FILE),
            previous_enabled: debug_toggle_os(CACHE_ENABLED),
        };
        set_debug_toggle_os(CACHE_ENABLED, Some(OsStr::new("1")));
        files
    }

    pub(crate) fn select(&self, name: &str) -> PathBuf {
        let path = self.root.join(name);
        set_debug_toggle_os(CACHE_FILE, Some(path.as_os_str()));
        path
    }
}

impl Drop for CacheFiles {
    fn drop(&mut self) {
        set_debug_toggle_os(CACHE_FILE, self.previous_file.as_deref());
        set_debug_toggle_os(CACHE_ENABLED, self.previous_enabled.as_deref());
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn wait_until(what: &str, path: &Path, done: impl Fn(&[u8]) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fs::read(path).is_ok_and(|bytes| done(&bytes)) {
        assert!(Instant::now() < deadline, "{what}: {}", path.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_for_cache(path: &Path) {
    wait_until(
        "live renderer did not persist its pipeline cache",
        path,
        |bytes| !bytes.is_empty(),
    );
}

fn cache_process(test: &str, cache: &Path, environment: &[(&str, &OsStr)]) -> std::process::Output {
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", test, "--nocapture"])
        .env(CACHE_FILE, cache)
        .env(CACHE_ENABLED, "1")
        .envs(environment.iter().copied())
        .output()
        .expect("launch cache lifecycle process");
    assert!(
        output.status.success(),
        "{test} {environment:?} failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

/// A renderer drawing a white square, or `None` where its backend keeps no
/// pipeline cache.
fn caching_renderer() -> Option<support::LockedRenderer> {
    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    if !renderer
        .try_device()
        .expect("GPU initialized")
        .features()
        .contains(wgpu::Features::PIPELINE_CACHE)
    {
        eprintln!("pipeline cache lifecycle requires PIPELINE_CACHE support");
        return None;
    }
    renderer.scene_mut().describe(&white_square());
    Some(renderer)
}

// A white square inset inside a 16 by 16 frame so full-pane clear folding does
// not skip compiling the rect pipeline that cache lifecycle tests persist.
fn white_square() -> LayerNode {
    support::layer_node(
        None,
        16.0,
        16.0,
        vec![support::draw_node(
            DrawPrimitive::Rect {
                rect: Rect {
                    x: 2.0,
                    y: 2.0,
                    width: 12.0,
                    height: 12.0,
                },
                brush: Brush::solid(Color::WHITE),
                stroke: None,
            },
            None,
        )],
    )
}

#[test]
fn a_cache_file_another_build_left_is_replaced_with_this_renderers_pipelines() {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let cache = files.select("another-build.bin");
    let stale = vec![0xa5; 64 * 1024];
    fs::write(&cache, &stale).expect("write another build's cache file");
    let Some(mut renderer) = caching_renderer() else {
        return;
    };
    let frame = renderer
        .capture_frame(16, 16)
        .expect("frame over a stale cache");
    assert!(frame.pixels.as_chunks::<4>().0.contains(&[255; 4]));
    wait_until(
        "the renderer kept another build's pipeline cache",
        &cache,
        |bytes| !bytes.is_empty() && bytes != stale.as_slice(),
    );
}

#[test]
fn dropping_a_renderer_finishes_its_pending_cache_write() {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let cache = files.select("pending-at-shutdown.bin");
    let Some(mut renderer) = caching_renderer() else {
        return;
    };
    renderer.capture_frame(16, 16).expect("first frame");
    drop(renderer);
    assert!(
        fs::read(&cache).is_ok_and(|bytes| !bytes.is_empty()),
        "dropping the renderer must finish its pending cache write"
    );
}

#[test]
fn dropping_a_renderer_stops_writing_its_previous_pipeline_cache() {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let previous_cache = files.select("previous.bin");
    let Some(mut renderer) = caching_renderer() else {
        return;
    };
    let original = renderer.capture_frame(16, 16).expect("original frame");
    assert!(original.pixels.as_chunks::<4>().0.contains(&[255; 4]));
    wait_for_cache(&previous_cache);

    drop(renderer);
    fs::remove_file(&previous_cache).expect("remove retired renderer's cache file");
    let replacement_cache = files.select("replacement.bin");
    let mut renderer = support::LockedRenderer::beside_locked().expect("replacement GPU required");
    renderer.scene_mut().describe(&white_square());
    let replacement = renderer.capture_frame(16, 16).expect("replacement frame");
    assert_eq!(replacement.pixels, original.pixels);
    wait_for_cache(&replacement_cache);
    assert!(
        !previous_cache.exists(),
        "a retired renderer rewrote its obsolete cache: {}",
        previous_cache.display()
    );
}

#[test]
fn cache_file_is_written_after_the_quiet_period_and_not_before() {
    const QUIET_PERIOD: Duration = Duration::from_millis(500);
    let _lock = support::gpu_test_lock();
    let clock = cranpose_render_wgpu::pipeline_disk_cache::QuietClock::install();
    let files = CacheFiles::new();
    let cache = files.select("quiet-period.bin");
    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    assert!(
        !cache.exists(),
        "an idle renderer must not write a cache file before any pipeline builds"
    );

    let built_before = pipelines_created();
    renderer.scene_mut().describe(&squares());
    renderer.capture_frame(16, 16).expect("first frame");
    assert!(
        pipelines_created() > built_before,
        "first frame must compile new shape pipelines"
    );
    let (rev_first, quiet_first) = clock.wait_until_settled_quiet_wait();
    assert_eq!(quiet_first, QUIET_PERIOD);
    assert_eq!(clock.persisted_count(), 0);
    assert!(
        !cache.exists(),
        "cache file must not be written before the quiet period expires"
    );

    let built_before_last = pipelines_created();
    renderer.scene_mut().describe(&gradient_round_rect());
    renderer.capture_frame(16, 16).expect("second frame");
    assert!(
        pipelines_created() > built_before_last,
        "second frame must compile another shape pipeline inside the quiet period"
    );
    let (rev_second, quiet_second) = clock.wait_until_settled_quiet_wait();
    assert!(
        rev_second > rev_first,
        "a build inside the quiet period must advance the watcher to a new quiet window"
    );
    assert_eq!(quiet_second, QUIET_PERIOD);

    // Expiring the superseded first deadline must not write while the
    // restarted quiet window for `rev_second` is still active.
    clock.expire(rev_first);
    let (rev_still_waiting, _) = clock.wait_until_settled_quiet_wait();
    assert_eq!(rev_still_waiting, rev_second);
    assert_eq!(clock.persisted_count(), 0);
    assert!(
        !cache.exists(),
        "cache file must stay unwritten through the restarted quiet period"
    );

    clock.expire(rev_second);
    clock.wait_until_persisted(rev_second);
    assert_eq!(clock.persisted_count(), 1);
    assert!(
        fs::read(&cache).is_ok_and(|bytes| !bytes.is_empty()),
        "cache file must be written once the restarted quiet period expires"
    );

    // Snapshot the file before dropping the renderer so shutdown flushing
    // cannot mask pipelines omitted from the quiet-period write.
    let snapshot = files.select("snapshot-before-shutdown.bin");
    fs::copy(&cache, &snapshot).expect("snapshot persisted cache before shutdown");
    drop(renderer);
    drop(clock);

    let mut relaunch =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    assert!(
        relaunch.first_screen_recorded(),
        "the pre-shutdown snapshot must record the built pipelines"
    );
    wait_for_warm_ups();
    let (frame, _, waits) =
        support::capture_with_waits(&mut relaunch, &gradient_round_rect(), 16, 16);
    drop(relaunch);
    assert_eq!(
        waits, 0,
        "relaunch from the pre-shutdown snapshot must prepare the final gradient pipeline"
    );
    assert!(
        frame
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[3] > 0),
        "relaunch must render the gradient round rect"
    );
}

fn gradient_round_rect() -> LayerNode {
    support::layer_node(
        None,
        16.0,
        16.0,
        vec![support::draw_node(
            DrawPrimitive::RoundRect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 16.0,
                    height: 16.0,
                },
                brush: Brush::linear_gradient(vec![Color::WHITE, Color::BLACK]),
                radii: CornerRadii::uniform(4.0),
                stroke: None,
            },
            None,
        )],
    )
}

#[test]
fn a_second_renderer_on_a_device_reads_the_cache_only_for_pipelines_the_device_lacks() {
    let _lock = support::gpu_test_lock();
    let clock = cranpose_render_wgpu::pipeline_disk_cache::QuietClock::install();
    let files = CacheFiles::new();
    let cache = files.select("one-device.bin");
    let device = support::device::HeadlessDevice::request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "Pipeline Cache Of One Device",
    )
    .expect("GPU required");
    let mut first = support::LockedRenderer::on_device(&device);
    if !first
        .try_device()
        .expect("GPU initialized")
        .features()
        .contains(wgpu::Features::PIPELINE_CACHE)
    {
        eprintln!("a device's pipeline cache requires PIPELINE_CACHE support");
        return;
    }
    let settle = || {
        let (revision, _) = clock.wait_until_settled_quiet_wait();
        clock.expire(revision);
        clock.wait_until_persisted(revision);
    };
    first.scene_mut().describe(&white_square());
    first.capture_frame(16, 16).expect("first renderer's frame");
    settle();
    wait_for_cache(&cache);
    let reads = whole_reads();

    let mut second = support::LockedRenderer::on_device(&device);
    drop(first);
    assert_eq!(
        whole_reads(),
        reads,
        "a second renderer on the device loaded the cache file again"
    );
    let built = pipelines_created();
    second.scene_mut().describe(&white_square());
    second
        .capture_frame(16, 16)
        .expect("second renderer's frame");
    assert_eq!(
        pipelines_created(),
        built,
        "a second renderer on the same device must reuse already-built pipelines"
    );
    assert_eq!(
        whole_reads(),
        reads,
        "the device's cache was read whole for pipelines it already held"
    );

    let written = fs::read(&cache).expect("the cache file");
    second.scene_mut().describe(&gradient_round_rect());
    second
        .capture_frame(16, 16)
        .expect("a frame with a new pipeline");
    settle();
    drop(second);
    assert!(
        whole_reads() > reads,
        "a pipeline new to the device was never read out of its cache"
    );
    assert_ne!(
        fs::read(&cache).expect("the cache file"),
        written,
        "a pipeline new to the device never reached the cache file"
    );
}

#[test]
fn dropping_an_idle_renderer_writes_no_cache_file_and_stops_promptly() {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let cache = files.select("idle-shutdown.bin");
    let renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    let before_drop = Instant::now();
    drop(renderer);
    assert!(
        !cache.exists(),
        "an idle renderer with no builds must not write a cache file"
    );
    assert!(
        before_drop.elapsed() < Duration::from_secs(5),
        "dropping an idle renderer must wake its watcher without waiting"
    );
}

/// A white square beside a stroked rounded one, so a frame draws with more
/// than one shape pipeline, one of them not among those a launch with no
/// record builds for every screen.
fn squares() -> LayerNode {
    let square = |x: f32| Rect {
        x,
        y: 0.0,
        width: 8.0,
        height: 8.0,
    };
    support::layer_node(
        None,
        16.0,
        16.0,
        vec![
            support::draw_node(
                DrawPrimitive::Rect {
                    rect: square(0.0),
                    brush: Brush::solid(Color::WHITE),
                    stroke: None,
                },
                None,
            ),
            support::draw_node(
                DrawPrimitive::RoundRect {
                    rect: square(8.0),
                    brush: Brush::solid(Color::WHITE),
                    radii: CornerRadii::uniform(3.0),
                    stroke: Some(Stroke::new(2.0)),
                },
                None,
            ),
        ],
    )
}

/// What `renderer`'s first frame waited for (see [`support::capture_waits`]);
/// a frame that waited for nothing shows its squares.
fn first_frame_waits(renderer: &mut support::LockedRenderer) -> u64 {
    // A build the frame asks for cannot land before the frame counts it.
    let _hold = CompileHoldGuard::install();
    let (frame, _, waits) = support::capture_with_waits(renderer, &squares(), 16, 16);
    if waits == 0 {
        assert!(frame.pixels.as_chunks::<4>().0.contains(&[255; 4]));
    }
    waits
}

/// Waits for the background compiler to finish every queued and in-flight
/// warm-up build.
fn wait_for_warm_ups() {
    support::wait_for_background_compiler_idle();
}

#[test]
fn a_relaunch_prepares_the_first_screen_even_when_startup_was_slow() {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let cache = files.select("first-screen.bin");

    let mut first_launch =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    assert!(
        !first_launch.first_screen_recorded(),
        "a first launch holds no record of its first screen"
    );
    std::thread::sleep(Duration::from_millis(2100));
    let first_launch_waits = first_frame_waits(&mut first_launch);
    drop(first_launch);
    wait_for_cache(&cache);

    let mut relaunch =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    assert!(
        relaunch.first_screen_recorded(),
        "a relaunch holds the first launch's first screen"
    );
    wait_for_warm_ups();
    let relaunch_waits = first_frame_waits(&mut relaunch);
    assert!(
        relaunch_waits < first_launch_waits,
        "the relaunch's first frame waited for {relaunch_waits} pipelines, \
         the first launch's for {first_launch_waits}"
    );
}

fn relaunch_after_cache_change(
    change: impl FnOnce(&mut Vec<u8>),
    check: impl FnOnce(&mut support::LockedRenderer),
) {
    relaunch_after_drawing(
        |previous| {
            assert!(
                first_frame_waits(previous) > 0,
                "a fresh first screen must compile pipelines"
            );
        },
        change,
        check,
    );
}

/// A launch that `draw`s its first screen and writes its cache, then a
/// relaunch over that cache once `change` has edited it, handed to `check`.
fn relaunch_after_drawing(
    draw: impl FnOnce(&mut support::LockedRenderer),
    change: impl FnOnce(&mut Vec<u8>),
    check: impl FnOnce(&mut support::LockedRenderer),
) {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let cache = files.select("updated-build.bin");
    let mut previous =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    draw(&mut previous);
    drop(previous);
    wait_for_cache(&cache);

    let mut old_build = fs::read(&cache).expect("previous build's cache");
    change(&mut old_build);
    fs::write(&cache, old_build).expect("replace the previous cache");

    let mut updated =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    check(&mut updated);
}

#[test]
fn an_updated_build_prepares_the_previous_first_screen_with_fresh_pipelines() {
    relaunch_after_cache_change(
        |bytes| bytes[0] ^= 0xff,
        |renderer| {
            wait_for_warm_ups();
            assert_eq!(
                first_frame_waits(renderer),
                0,
                "an update must retain which pipelines to prepare before the first screen"
            );
        },
    );
}

#[test]
fn a_cache_file_without_pipeline_records_keeps_its_first_screen_shapes() {
    relaunch_after_cache_change(
        |bytes| {
            bytes[0] ^= 0xff;
            let section = bytes
                .windows(4)
                .position(|window| window == b"RSP5")
                .expect("the cache file keeps its first screen's records");
            bytes.truncate(section);
        },
        |renderer| {
            wait_for_warm_ups();
            assert_eq!(
                first_frame_waits(renderer),
                0,
                "a file without pipeline records must keep its shape warm-ups"
            );
        },
    );
}

/// A striped page under one glass pane.
fn glass_page() -> LayerNode {
    panes_page([support::glass_page::glass_shader()])
}

/// A glass pane of the material `spec` describes.
fn glass_of(spec: &LiquidGlassSpec) -> RenderEffect {
    use support::glass_page::{GLASS_HEIGHT, GLASS_WIDTH};
    liquid_glass_effect(
        &LiquidGlassRect {
            left: 0.0,
            top: 0.0,
            width: GLASS_WIDTH,
            height: GLASS_HEIGHT,
            tint_color: Color(1.0, 1.0, 1.0, 0.12),
        },
        spec,
        GLASS_WIDTH,
        GLASS_HEIGHT,
    )
}

/// What `renderer` waited for while drawing `page`.
fn frame_waits_of(renderer: &mut support::LockedRenderer, page: LayerNode) -> u64 {
    use support::glass_page::{FRAME_HEIGHT, FRAME_WIDTH};
    support::capture_waits(renderer, &page, FRAME_WIDTH, FRAME_HEIGHT).1
}

/// Draws `page` until it draws without a placeholder, so the launch
/// records the pipelines it draws with.
fn draw_settled(renderer: &mut support::LockedRenderer, page: &LayerNode) {
    use support::glass_page::{FRAME_HEIGHT, FRAME_WIDTH};
    support::capture_graph_settled(renderer, page, FRAME_WIDTH, FRAME_HEIGHT);
}

/// After an update the compiled pipelines are gone, but the glass the last
/// launch drew its first screen with is built before the first frame from
/// the framework's own shader source, so that frame waits for nothing.
#[test]
fn an_updated_build_draws_its_first_glass_with_pipelines_built_before_it() {
    relaunch_after_drawing(
        |previous| {
            assert!(
                frame_waits_of(previous, glass_page()) > 0,
                "a fresh first screen waits for its glass"
            );
            draw_settled(previous, &glass_page());
        },
        |bytes| bytes[0] ^= 0xff,
        |updated| {
            wait_for_warm_ups();
            assert_eq!(
                frame_waits_of(updated, glass_page()),
                0,
                "the first glass after an update must find its pipelines built"
            );
        },
    );
}

/// A striped page under one frosted pane: its blur and the composite that
/// places it draw with fixed pipelines.
fn frosted_page() -> LayerNode {
    panes_page([RenderEffect::blur(8.0)])
}

/// What `renderer` waited for while drawing the frosted page.
fn frosted_frame_waits(renderer: &mut support::LockedRenderer) -> u64 {
    let waits = frame_waits_of(renderer, frosted_page());
    let stats = renderer
        .last_frame_stats()
        .expect("frosted frame statistics");
    assert!(
        stats.blur_passes > 0 || stats.placeholder_draws > 0,
        "the pane must blur, or wait for its blur"
    );
    waits
}

fn capture_frosted_page(renderer: &mut support::LockedRenderer) -> CapturedFrame {
    use support::glass_page::{FRAME_HEIGHT, FRAME_WIDTH};
    let frame = support::capture_graph(renderer, &frosted_page(), FRAME_WIDTH, FRAME_HEIGHT);
    let stats = renderer
        .last_frame_stats()
        .expect("frosted frame statistics");
    assert!(stats.blur_passes > 0, "the pane must blur");
    frame
}

/// The blur and composite pipelines the last launch drew its first screen
/// with are built before the next launch's first frame, like its shapes and
/// glass, so after an update that frame builds nothing.
#[test]
fn an_updated_build_draws_its_first_frosted_pane_with_pipelines_built_before_it() {
    relaunch_after_drawing(
        |previous| {
            assert!(
                frosted_frame_waits(previous) > 0,
                "a fresh first screen waits for its blur"
            );
            draw_settled(previous, &frosted_page());
        },
        |bytes| bytes[0] ^= 0xff,
        |updated| {
            wait_for_warm_ups();
            assert_eq!(
                frosted_frame_waits(updated),
                0,
                "the first frosted pane after an update must find its pipelines built"
            );
        },
    );
}

/// A launch that draws squares, then the frosted page once its first screen
/// is over, and a relaunch over its cache once `change` edited it.
fn relaunch_after_a_later_screen(
    change: impl FnOnce(&mut Vec<u8>),
    check: impl FnOnce(&mut support::LockedRenderer),
) {
    relaunch_after_drawing(
        |previous| {
            first_frame_waits(previous);
            std::thread::sleep(Duration::from_millis(2100));
            draw_settled(previous, &frosted_page());
        },
        change,
        check,
    );
}

/// After an update the pipelines the last launch drew past its first screen
/// are built once the first frame is drawn, before the screen that needs
/// them.
#[test]
fn an_updated_build_prepares_the_later_screens_of_its_last_launch_after_its_first_frame() {
    relaunch_after_a_later_screen(
        |bytes| bytes[0] ^= 0xff,
        |updated| {
            first_frame_waits(updated);
            wait_for_warm_ups();
            assert_eq!(
                frosted_frame_waits(updated),
                0,
                "a later screen after an update must find its pipelines built"
            );
        },
    );
}

/// Two processes of one app draw their own screens and write one file. The
/// one that writes last keeps what the other one recorded meanwhile.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the variable tells the second process of this test what it is"
)]
fn two_processes_keep_the_records_of_both() {
    const OTHER: &str = "CRANPOSE_CACHE_LIFECYCLE_OTHER";
    if std::env::var_os(OTHER).is_some() {
        let mut other = support::headless_renderer_compiling_in_background().expect("GPU required");
        draw_settled(&mut other, &frosted_page());
        return;
    }
    relaunch_after_drawing(
        |previous| {
            let cache = debug_toggle_os(CACHE_FILE).expect("cache file");
            cache_process(
                "pipeline_cache_lifecycle::two_processes_keep_the_records_of_both",
                Path::new(&cache),
                &[(OTHER, OsStr::new("1"))],
            );
            draw_settled(previous, &squares());
        },
        |bytes| bytes[0] ^= 0xff,
        |updated| {
            first_frame_waits(updated);
            wait_for_warm_ups();
            assert_eq!(
                frosted_frame_waits(updated),
                0,
                "the records of the other process are lost"
            );
        },
    );
}

/// The same build finds its compiled pipelines in the driver's cache, so it
/// builds a later screen's pipelines only when that screen draws.
#[test]
fn a_relaunch_of_the_same_build_leaves_later_screens_to_their_first_draw() {
    relaunch_after_a_later_screen(
        |_| {},
        |relaunch| {
            first_frame_waits(relaunch);
            wait_for_warm_ups();
            assert!(
                frosted_frame_waits(relaunch) > 0,
                "only an update prepares the pipelines of later screens"
            );
        },
    );
}

// Even when the loaded driver cache holds a later screen's pipelines, the
// first draw of that later screen queues them off-frame instead of compiling
// synchronously on the frame thread, and settles once workers finish.
#[test]
fn a_relaunch_of_the_same_build_draws_what_it_recorded_from_the_driver_cache() {
    relaunch_after_a_later_screen(
        |_| {},
        |relaunch| {
            if !relaunch
                .try_device()
                .expect("GPU initialized")
                .features()
                .contains(wgpu::Features::PIPELINE_CACHE)
            {
                eprintln!("the driver cache needs PIPELINE_CACHE support");
                return;
            }
            first_frame_waits(relaunch);
            wait_for_warm_ups();
            let before = pipelines_created();
            let mut waits = frosted_frame_waits(relaunch);
            assert_eq!(
                pipelines_created() - before,
                0,
                "later screen must not compile recorded pipelines synchronously on the frame thread"
            );
            assert!(
                waits > 0,
                "unbuilt later-screen pipelines must draw placeholders while workers load them"
            );
            for _ in 0..4 {
                wait_for_warm_ups();
                let before = pipelines_created();
                waits = frosted_frame_waits(relaunch);
                assert_eq!(
                    pipelines_created() - before,
                    0,
                    "later screen settle pass must not compile pipelines on the frame thread"
                );
                if waits == 0 {
                    break;
                }
            }
            assert_eq!(
                waits, 0,
                "once workers finish loading from the driver cache, the later screen settles"
            );
            let stats = relaunch
                .last_frame_stats()
                .expect("frosted frame statistics");
            assert_eq!(stats.placeholder_draws, 0);
            assert!(stats.blur_passes > 0);
        },
    );
}

// The offset of the key of the driver's version and the OS's in the header
// wgpu writes before the compiled pipelines: past its magic, header version,
// ABI, backend and adapter key.
const DRIVER_KEY_OFFSET: usize = 8 + 4 + 4 + 1 + 15;

// What an update of the driver or of the OS does to the compiled pipelines
// a cache file holds: the key of the driver's version in wgpu's header no
// longer matches.
fn refuse_compiled_pipelines(bytes: &mut [u8]) {
    if let Some(header) = bytes.windows(8).position(|window| window == b"WGPUPLCH") {
        bytes[header + DRIVER_KEY_OFFSET] ^= 0xff;
    }
}

// A driver or OS update makes the driver refuse the compiled pipelines the
// last launch left. The launch is cold: no recorded pipeline builds in a
// frame as a cache hit, which would compile it there and hold the frame,
// and a later screen draws its stand-ins while its pipelines compile.
#[test]
fn a_launch_on_a_refused_driver_cache_draws_stand_ins_while_it_compiles() {
    relaunch_after_a_later_screen(
        |bytes| refuse_compiled_pipelines(bytes),
        |relaunch| {
            if !relaunch
                .try_device()
                .expect("GPU initialized")
                .features()
                .contains(wgpu::Features::PIPELINE_CACHE)
            {
                eprintln!("the driver cache needs PIPELINE_CACHE support");
                return;
            }
            first_frame_waits(relaunch);
            wait_for_warm_ups();
            frosted_frame_waits(relaunch);
            let stats = relaunch
                .last_frame_stats()
                .expect("frosted frame statistics");
            assert!(
                stats.placeholder_draws > 0,
                "a refused cache builds no recorded pipeline in a frame: {stats:?}"
            );
        },
    );
}

/// After an update an app builds every pipeline its last launches drew
/// before it draws a frame, its later screens' included, so a screen it
/// opens later finds them built.
#[test]
fn preparing_an_update_builds_every_recorded_pipeline_before_any_frame() {
    relaunch_after_a_later_screen(
        |bytes| bytes[0] ^= 0xff,
        |updated| {
            assert!(
                updated.prepare_recorded_pipelines(Duration::from_secs(30), &|| false),
                "the recorded pipelines must build"
            );
            assert_eq!(
                frosted_frame_waits(updated),
                0,
                "a prepared update draws its last launch's later screen with pipelines built before it"
            );
        },
    );
}

/// An app that launches while its update is being prepared stops the
/// preparation: its own frames build what is left.
#[test]
fn preparing_an_update_stops_when_told() {
    relaunch_after_a_later_screen(
        |bytes| bytes[0] ^= 0xff,
        |updated| {
            assert!(
                !updated.prepare_recorded_pipelines(Duration::from_secs(30), &|| true),
                "a stopped preparation reports the pipelines unfinished"
            );
        },
    );
}

/// After an update the pipelines an app prepares in the background are
/// written for this build: its next launch is not an update.
#[test]
fn a_prepared_update_leaves_this_builds_cache() {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let cache = files.select("prepared-update.bin");
    let mut previous =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    draw_settled(&mut previous, &glass_page());
    drop(previous);
    wait_for_cache(&cache);
    let this_build = fs::read(&cache).expect("this build's cache");
    let mut old_build = this_build.clone();
    old_build[0] ^= 0xff;
    fs::write(&cache, &old_build).expect("an older build's cache");

    let mut preparing =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    assert!(preparing.prepare_recorded_pipelines(Duration::from_secs(30), &|| false));
    drop(preparing);
    let prepared = fs::read(&cache).expect("the prepared cache");
    assert_eq!(
        prepared[0], this_build[0],
        "the prepared file is this build's"
    );
}

/// A cache the app's build wrote while drawing its glass page, as an app
/// ships one for its fresh installs, with the cache file removed after.
fn shipped_cache(cache: &Path) -> Vec<u8> {
    let mut writer =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    draw_settled(&mut writer, &glass_page());
    drop(writer);
    wait_for_cache(cache);
    let shipped = fs::read(cache).expect("the shipped cache");
    fs::remove_file(cache).expect("a fresh install has no cache");
    shipped
}

/// A fresh install that ships the cache its build wrote on a device with
/// this GPU and driver starts from it whole, like a relaunch: its first
/// glass finds its pipelines built. A seed never replaces a cache the app
/// has.
#[test]
fn a_fresh_install_seeded_for_this_driver_launches_like_a_relaunch() {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let cache = files.select("seeded-same-driver.bin");
    let shipped = shipped_cache(&cache);
    cranpose_render_wgpu::pipeline_disk_cache::seed(&cache, shipped.clone(), true);
    assert_eq!(fs::read(&cache).expect("the seeded cache"), shipped);
    cranpose_render_wgpu::pipeline_disk_cache::seed(&cache, vec![0; 64], true);
    assert_eq!(
        fs::read(&cache).expect("the seeded cache"),
        shipped,
        "a seed never replaces a cache the app has"
    );
    let mut launch =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    wait_for_warm_ups();
    assert_eq!(
        frame_waits_of(&mut launch, glass_page()),
        0,
        "a seeded fresh install draws its first glass with pipelines built before it"
    );
}

/// Another device's seed counts only for its records: its compiled
/// pipelines are that driver's, but the records still build the first
/// screen before the first frame.
#[test]
fn a_seed_from_another_driver_keeps_only_its_records() {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let cache = files.select("seeded-other-driver.bin");
    let shipped = shipped_cache(&cache);
    cranpose_render_wgpu::pipeline_disk_cache::seed(&cache, shipped.clone(), false);
    let seeded = fs::read(&cache).expect("the seeded cache");
    assert_ne!(
        seeded[..8],
        shipped[..8],
        "another driver's seed is another build's"
    );
    assert_eq!(seeded[8..], shipped[8..]);
    let mut launch =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    wait_for_warm_ups();
    assert_eq!(
        frame_waits_of(&mut launch, glass_page()),
        0,
        "the records build the first glass before the first frame"
    );
}

// The driver cache holds what the last launch drew, so a relaunch queues its
// recorded specialized glass pipelines directly without building a stand-in,
// compiles nothing on the frame thread, and draws both panes with their own
// specialized pipelines once background warm-ups complete.
#[test]
fn a_relaunch_draws_cached_glass_with_its_own_pipelines() {
    use support::glass_page::{FRAME_HEIGHT, FRAME_WIDTH};
    // Folded, each material below is a pipeline of its own.
    let _folds = GlassFolds::set(true);
    let frosted = LiquidGlassSpec {
        blur_radius: 4.0,
        ..LiquidGlassSpec::default()
    };
    let page = || panes_page([support::glass_page::glass_shader(), glass_of(&frosted)]);
    relaunch_after_drawing(
        |previous| draw_settled(previous, &page()),
        |_| {},
        |relaunch| {
            if !relaunch
                .try_device()
                .expect("GPU initialized")
                .features()
                .contains(wgpu::Features::PIPELINE_CACHE)
            {
                eprintln!("the driver cache needs PIPELINE_CACHE support");
                return;
            }
            assert!(
                relaunch.wait_for_background_pipelines(Duration::from_secs(30)),
                "relaunch warm-ups finish off-frame"
            );
            let before = pipelines_created();
            support::capture_graph(relaunch, &page(), FRAME_WIDTH, FRAME_HEIGHT);
            assert_eq!(
                pipelines_created() - before,
                0,
                "a relaunch must not compile cached glass pipelines on the frame thread"
            );
            let stats = relaunch.last_frame_stats().expect("glass frame statistics");
            assert_eq!(
                stats.shader_pipeline_fallback_draws, 0,
                "a cached glass draws with its own pipelines"
            );
            assert_eq!(
                stats.shader_specialized_draws, 2,
                "both cached glass panes draw with their own specialized pipelines"
            );
            assert_eq!(
                stats.placeholder_draws, 0,
                "a relaunch's first frame leaves nothing of its cached screen out: {stats:?}"
            );
            assert!(relaunch.wait_for_background_pipelines(Duration::from_secs(30)));
            support::capture_graph(relaunch, &page(), FRAME_WIDTH, FRAME_HEIGHT);
            let settled = relaunch
                .last_frame_stats()
                .expect("settled glass statistics");
            assert_eq!(settled.shader_pipeline_fallback_draws, 0);
            assert_eq!(settled.shader_specialized_draws, 2);
            assert_eq!(
                settled.placeholder_draws, 0,
                "unexpected placeholder: {settled:?}"
            );
        },
    );
}

static BLUR_DELAYED: AtomicBool = AtomicBool::new(false);
static PIPELINES_AFTER_DELAY: AtomicU64 = AtomicU64::new(0);

// Holds the thread that built the first blur pipeline for 2.1 s, past the
// first-screen window, before the pipeline lands, and counts the pipelines
// built after it.
struct SlowBlurCompile;

impl log::Log for SlowBlurCompile {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Debug
            && metadata.target().starts_with("cranpose_render_wgpu")
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let message = record.args().to_string();
        if !message.starts_with("[gpu-pipeline]") && !message.starts_with("[pipeline-create]") {
            return;
        }
        if BLUR_DELAYED.load(Ordering::Acquire) {
            PIPELINES_AFTER_DELAY.fetch_add(1, Ordering::Relaxed);
            return;
        }
        if !message.starts_with("[gpu-pipeline]")
            || !message.contains("effect/blur")
            || BLUR_DELAYED.swap(true, Ordering::AcqRel)
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(2100));
    }

    fn flush(&self) {}
}

static SLOW_BLUR_COMPILE: SlowBlurCompile = SlowBlurCompile;

// A first screen whose blur compiled slowly, past the first-screen window,
// still records the pipelines it drew with after the blur landed: the next
// launch builds them before its first scene and draws the same pixels.
#[test]
fn a_slow_first_screen_compile_keeps_the_pipelines_built_after_it() {
    const PHASE: &str = "CRANPOSE_CACHE_SLOW_COMPILE_PHASE";
    const PIXELS: &str = "CRANPOSE_CACHE_SLOW_COMPILE_PIXELS";

    if let Ok(phase) = std::env::var(PHASE) {
        if phase == "first" {
            log::set_logger(&SLOW_BLUR_COMPILE).expect("install the slow-compile logger");
            log::set_max_level(log::LevelFilter::Debug);
        }
        let _lock = support::gpu_test_lock();
        let cache = PathBuf::from(std::env::var_os(CACHE_FILE).expect("cache file"));
        let pixels = PathBuf::from(std::env::var_os(PIXELS).expect("pixel file"));
        let mut renderer =
            support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
        if !renderer
            .try_device()
            .expect("GPU initialized")
            .features()
            .contains(wgpu::Features::PIPELINE_CACHE)
        {
            eprintln!("PIPELINE_CACHE_UNSUPPORTED");
            return;
        }

        match phase.as_str() {
            "first" => {
                use support::glass_page::{FRAME_HEIGHT, FRAME_WIDTH};
                let frame = support::capture_graph_settled(
                    &mut renderer,
                    &frosted_page(),
                    FRAME_WIDTH,
                    FRAME_HEIGHT,
                );
                assert!(
                    renderer
                        .last_frame_stats()
                        .expect("frosted frame statistics")
                        .blur_passes
                        > 0,
                    "the settled pane must blur"
                );
                assert!(
                    frame.pixels.iter().any(|pixel| *pixel != 0),
                    "the frosted first screen must produce visible pixels"
                );
                assert!(
                    BLUR_DELAYED.load(Ordering::Acquire),
                    "the blur pipeline was never built"
                );
                assert!(
                    PIPELINES_AFTER_DELAY.load(Ordering::Acquire) > 0,
                    "no later pipeline was built after the delay"
                );
                fs::write(&pixels, frame.pixels).expect("save the delayed first-screen pixels");
                drop(renderer);
                wait_for_cache(&cache);
            }
            "reopened" => {
                wait_for_warm_ups();
                let before = pipelines_created();
                let frame = capture_frosted_page(&mut renderer);
                assert_eq!(
                    pipelines_created() - before,
                    0,
                    "the first scene after a slow compile must build no pipelines"
                );
                assert_eq!(
                    frame.pixels,
                    fs::read(&pixels).expect("read the first launch pixels"),
                    "warm-up must preserve the rendered first screen"
                );
            }
            _ => panic!("unknown demand-wait phase"),
        }
        return;
    }

    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let cache = files.select("demand-wait.bin");
    let pixels = cache.with_extension("first-screen.rgba");
    for phase in ["first", "reopened"] {
        let output = cache_process(
            "pipeline_cache_lifecycle::a_slow_first_screen_compile_keeps_the_pipelines_built_after_it",
            &cache,
            &[(PHASE, OsStr::new(phase)), (PIXELS, pixels.as_os_str())],
        );
        if String::from_utf8_lossy(&output.stderr).contains("PIPELINE_CACHE_UNSUPPORTED") {
            eprintln!("pipeline cache lifecycle requires PIPELINE_CACHE support");
            return;
        }
    }
}

#[test]
fn an_incompatible_first_screen_key_layout_is_ignored() {
    relaunch_after_cache_change(
        |bytes| bytes[8] ^= 0xff,
        |renderer| {
            wait_for_warm_ups();
            assert!(
                first_frame_waits(renderer) > 0,
                "unknown key layouts must not queue pipelines"
            );
        },
    );
}

#[test]
fn warm_up_lists_follow_presented_frames_across_process_restarts() {
    const PHASE: &str = "CRANPOSE_CACHE_LIFECYCLE_PHASE";
    if let Ok(phase) = std::env::var(PHASE) {
        let _lock = support::gpu_test_lock();
        let mut renderer =
            support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
        let cache = PathBuf::from(std::env::var_os(CACHE_FILE).expect("cache file"));
        match phase.as_str() {
            "first" => {
                first_frame_waits(&mut renderer);
                wait_for_cache(&cache);
            }
            "closed" => {
                wait_for_warm_ups();
            }
            "reopened" => {
                wait_for_warm_ups();
                assert_eq!(
                    first_frame_waits(&mut renderer),
                    0,
                    "warm-up completion must not replace the known first screen with an empty list"
                );
            }
            "empty-screen" => {
                renderer
                    .scene_mut()
                    .describe(&support::layer_node(None, 16.0, 16.0, Vec::new()));
                renderer.capture_frame(16, 16).expect("empty screen");
                wait_for_warm_ups();
            }
            "changed-screen" => {
                wait_for_warm_ups();
                assert!(
                    first_frame_waits(&mut renderer) > 0,
                    "an empty screen must retire the earlier screen's warm-up list"
                );
            }
            _ => panic!("unknown lifecycle phase"),
        }
        return;
    }

    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let cache = files.select("closed-before-first-frame.bin");
    for phase in [
        "first",
        "closed",
        "reopened",
        "empty-screen",
        "changed-screen",
    ] {
        cache_process(
            "pipeline_cache_lifecycle::warm_up_lists_follow_presented_frames_across_process_restarts",
            &cache,
            &[(PHASE, OsStr::new(phase))],
        );
    }
}

// A launch keeps the outputs of its offscreen shader layers in a file beside
// its pipeline cache. A relaunch shows those outputs from its first frame
// with no shader drawn. A cell whose uniform changed draws its new shade,
// which the next launch finds too, as it finds a cell drawn a second later.
#[test]
fn a_relaunch_shows_the_kept_shader_outputs_from_its_first_frame() {
    use cranpose_ui_graphics::CompositingStrategy::{Auto, Offscreen};

    use crate::offscreen_shader_layers::{page, shader};

    // shades no other cell of the page has
    const CHANGED: f32 = 0.53;
    const LATER: f32 = 0.28;
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let pixels = files.select("kept-outputs.bin").with_extension("pixels");
    let shader = shader();
    let mut reference = support::LockedRenderer::beside_locked().expect("reference renderer");
    let expected = [0.0, CHANGED, LATER].map(|first| {
        support::capture_graph_settled(&mut reference, &page(&shader, Auto, first), 96, 96)
    });
    drop(reference);

    let mut launch = support::LockedRenderer::beside_locked().expect("GPU required");
    draw_kept_settled(&mut launch, &page(&shader, Offscreen, 0.0));
    drop(launch);
    assert!(
        fs::metadata(&pixels).is_ok_and(|file| file.len() > 0),
        "the first launch keeps its outputs: {}",
        pixels.display()
    );

    let mut relaunch = support::LockedRenderer::beside_locked().expect("GPU required");
    assert_drawn_from_disk(&mut relaunch, &page(&shader, Offscreen, 0.0), &expected[0]);
    let changed = page(&shader, Offscreen, CHANGED);
    let frame = support::capture_graph(&mut relaunch, &changed, 96, 96);
    support::assert_same_bytes(
        "a cell whose uniform changed",
        96,
        &frame.pixels,
        &expected[1].pixels,
    );
    draw_kept_settled(&mut relaunch, &changed);
    // a pause past the writer's, so the next cell is a write of its own
    #[expect(
        clippy::disallowed_methods,
        reason = "the writer writes after 1 s of quiet"
    )]
    std::thread::sleep(Duration::from_millis(1100));
    draw_kept_settled(&mut relaunch, &page(&shader, Offscreen, LATER));
    drop(relaunch);

    let mut third = support::LockedRenderer::beside_locked().expect("GPU required");
    assert_drawn_from_disk(&mut third, &page(&shader, Offscreen, CHANGED), &expected[1]);
    drop(third);

    let mut fourth = support::LockedRenderer::beside_locked().expect("GPU required");
    assert_drawn_from_disk(&mut fourth, &page(&shader, Offscreen, LATER), &expected[2]);
}

// Only an output that the frame after its fill shows again goes to the file.
// A cell drawn anew every frame stays off the disk, so the next launch draws
// it while its still neighbours come from the file.
#[test]
fn an_output_drawn_anew_every_frame_stays_off_the_disk() {
    use cranpose_ui_graphics::CompositingStrategy::{Auto, Offscreen};

    use crate::offscreen_shader_layers::{page, shader};

    // shades no other cell of the page has, each drawn for one frame
    const MOVING: [f32; 4] = [0.71, 0.73, 0.77, 0.79];
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    files.select("moving-outputs.bin");
    let shader = shader();
    let mut reference = support::LockedRenderer::beside_locked().expect("reference renderer");
    let expected =
        support::capture_graph_settled(&mut reference, &page(&shader, Auto, MOVING[1]), 96, 96);
    drop(reference);

    let mut launch = support::LockedRenderer::beside_locked().expect("GPU required");
    draw_kept_settled(&mut launch, &page(&shader, Offscreen, 0.0));
    for shade in MOVING {
        support::capture_graph(&mut launch, &page(&shader, Offscreen, shade), 96, 96);
    }
    drop(launch);

    let mut relaunch = support::LockedRenderer::beside_locked().expect("GPU required");
    let moving = page(&shader, Offscreen, MOVING[1]);
    let frame = support::capture_graph(&mut relaunch, &moving, 96, 96);
    let stats = relaunch.last_frame_stats().expect("frame statistics");
    drop(relaunch);
    assert_eq!(
        (stats.placeholder_draws, stats.effect_applies),
        (0, 1),
        "the moving cell draws and its neighbours come from the file: {stats:?}"
    );
    support::assert_same_bytes("a moving cell", 96, &frame.pixels, &expected.pixels);
}

// Kept outputs inside two offscreen parents that the cache keeps from the
// frame of the outputs' fills. The next frame draws the outer parent from
// the cache and visits no output. The parent's cache hit shows the outputs
// inside it again, so they go to the file. A relaunch uploads them all.
#[test]
fn kept_outputs_inside_a_cached_parent_go_to_the_file() {
    use cranpose_ui_graphics::CompositingStrategy::Offscreen;

    use crate::offscreen_shader_layers::{Grid, cells, shader};

    const GRID: Grid = Grid {
        cell: 24,
        columns: 4,
        rows: 4,
    };
    let (width, height) = GRID.size();
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    files.select("kept-in-parents.bin");
    let inner = offscreen_parent(cells(&shader(), Offscreen, 1.0, GRID), GRID.size());
    let outer = offscreen_parent(vec![inner], GRID.size());
    let page = support::page_graph(width, height, vec![outer]);
    let mut relaunch = relaunch_after_kept(&page, GRID.size());
    support::capture_graph(&mut relaunch, &page, width, height);
    let stats = relaunch.last_frame_stats().expect("frame statistics");
    drop(relaunch);
    assert_eq!(
        (stats.effect_applies, stats.placeholder_draws),
        (0, 0),
        "every output comes from the file: {stats:?}"
    );
}

// A layer the app draws offscreen, of `size`, holding `children`.
fn offscreen_parent(children: Vec<RenderNode>, (width, height): (u32, u32)) -> RenderNode {
    let layer = cranpose_ui_graphics::GraphicsLayer {
        compositing_strategy: cranpose_ui_graphics::CompositingStrategy::Offscreen,
        ..cranpose_ui_graphics::GraphicsLayer::default()
    };
    let mut node = shared_test_support::layer_node(
        Rect::from_size(Size::new(width as f32, height as f32)),
        ProjectiveTransform::identity(),
        layer,
        children,
    );
    // as the scene builder marks a layer the app draws offscreen
    node.isolation.explicit_offscreen = true;
    node.cache_policy = CachePolicy::Offscreen;
    RenderNode::Layer(Box::new(node))
}

// A renderer launched over the file of a first launch that drew `page`
// until it settled.
fn relaunch_after_kept(page: &LayerNode, size: (u32, u32)) -> support::LockedRenderer {
    let mut launch = support::LockedRenderer::beside_locked().expect("GPU required");
    settle_kept(&mut launch, page, size);
    drop(launch);
    support::LockedRenderer::beside_locked().expect("GPU required")
}

fn draw_kept_settled(renderer: &mut support::LockedRenderer, page: &LayerNode) {
    settle_kept(renderer, page, (96, 96));
}

fn settle_kept(
    renderer: &mut support::LockedRenderer,
    page: &LayerNode,
    (width, height): (u32, u32),
) {
    for _ in 0..64 {
        support::capture_graph(renderer, page, width, height);
        if !renderer.needs_frame_warmup() {
            return;
        }
    }
    panic!("the frames of a page of kept outputs settle");
}

fn assert_drawn_from_disk(
    renderer: &mut support::LockedRenderer,
    page: &LayerNode,
    expected: &CapturedFrame,
) {
    let frame = support::capture_graph(renderer, page, 96, 96);
    let stats = renderer.last_frame_stats().expect("frame statistics");
    assert_eq!(
        (stats.placeholder_draws, stats.effect_applies),
        (0, 0),
        "each output comes from the file: {stats:?}"
    );
    support::assert_same_bytes("kept outputs", 96, &frame.pixels, &expected.pixels);
}

// A relaunch over kept offscreen outputs uploads them from disk without
// compiling the runtime shaders that drew them on the first launch.
#[test]
fn a_relaunch_uploads_kept_shader_outputs_without_compiling_their_shaders() {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let cache = files.select("kept-no-compile.bin");
    let page = support::page_graph(
        96,
        16,
        crate::offscreen_shader_layers::distinct_offscreen_shader_cells(6, 16),
    );
    let mut launch = support::LockedRenderer::beside_locked().expect("GPU required");
    settle_kept(&mut launch, &page, (96, 16));
    let expected = support::capture_graph(&mut launch, &page, 96, 16);
    drop(launch);
    assert!(
        fs::metadata(cache.with_extension("pixels")).is_ok_and(|f| f.len() > 0),
        "first launch saved kept pixels"
    );

    let mut relaunch =
        support::LockedRenderer::beside_locked_compiling_in_background().expect("GPU required");
    support::wait_for_background_compiler_idle();
    let before_on = pipelines_created();
    let before_off = pipelines_created_off_frame();
    let frame = support::capture_graph(&mut relaunch, &page, 96, 16);
    support::wait_for_background_compiler_idle();
    let stats = relaunch.last_frame_stats().expect("frame stats");
    let compiled_on = pipelines_created() - before_on;
    let compiled_off = pipelines_created_off_frame() - before_off;
    drop(relaunch);

    assert_eq!(
        (stats.effect_applies, stats.placeholder_draws),
        (0, 0),
        "all 6 kept outputs upload directly from disk without drawing shaders: {stats:?}"
    );
    // At most the fixed composite blit pipeline may build; none of the 6 runtime shaders compile.
    assert!(
        compiled_on + compiled_off <= 2,
        "relaunch compiled kept-output runtime shaders: on={compiled_on}, off={compiled_off}"
    );
    support::assert_same_bytes("kept pixels match", 96, &frame.pixels, &expected.pixels);
}

// Cycling between pages (e.g. keyboard themes) past IDLE_FRAMES evicts the
// earlier page from LayerCache. Same-launch writes published to `.pixels` must
// restore it off the frame thread with 0 effect applies and 0 pipeline compiles,
// even under a FreshFillLimit.
#[test]
fn cyclic_page_switch_past_idle_eviction_uploads_from_same_launch_disk_cache() {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let _cache = files.select("cyclic-same-launch.bin");
    let shader = crate::offscreen_shader_layers::shader();
    let page_a = crate::offscreen_shader_layers::page(
        &shader,
        cranpose_ui_graphics::CompositingStrategy::Offscreen,
        0.15,
    );
    let page_b = crate::offscreen_shader_layers::page(
        &shader,
        cranpose_ui_graphics::CompositingStrategy::Offscreen,
        0.85,
    );

    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    renderer.set_fresh_fill_limit(Some(cranpose_render_wgpu::FreshFillLimit {
        fills: std::num::NonZeroU32::new(3).expect("three fills"),
        span: Duration::from_millis(30),
        idle_bytes: 0,
    }));

    let settle_paced = |r: &mut support::LockedRenderer, p: &LayerNode| {
        let started = Instant::now();
        loop {
            assert!(started.elapsed() < Duration::from_secs(10), "never settled");
            let frame = support::capture_graph(r, p, 96, 96);
            match r.frame_warmup_due_in() {
                Some(wait) => support::pause(wait),
                None if r.needs_frame_warmup() => support::pause(Duration::from_millis(5)),
                None => return frame,
            }
        }
    };

    let expected_a = settle_paced(&mut renderer, &page_a);
    // Show Page A two more frames so KeptPixels reads back and hands it to the writer.
    support::capture_graph(&mut renderer, &page_a, 96, 96);
    support::capture_graph(&mut renderer, &page_a, 96, 96);

    // Switch to Page B and run past IDLE_FRAMES (120) so Page A's unique cells
    // are evicted from LayerCache (idle_bytes = 0).
    settle_paced(&mut renderer, &page_b);
    for _ in 0..130 {
        support::capture_graph(&mut renderer, &page_b, 96, 96);
    }

    // Wait past the background writer's batch window so Page A publishes to
    // `.pixels` without any frame-thread writer flush.
    support::pause(Duration::from_millis(800));

    // Switch back to Page A: without a blocking frame-thread disk read, the
    // evicted cell follows the normal paced miss path immediately with 0
    // placeholders, 0 pipeline compiles, and exact pixel parity.
    let before = pipelines_created() + pipelines_created_off_frame();
    let frame = support::capture_graph(&mut renderer, &page_a, 96, 96);
    let stats = renderer.last_frame_stats().expect("frame statistics");
    let after = pipelines_created() + pipelines_created_off_frame();
    drop(renderer);
    assert_eq!(
        stats.placeholder_draws, 0,
        "cyclic return must draw immediately with no blank frame: {stats:?}"
    );
    support::assert_same_bytes("kept outputs", 96, &frame.pixels, &expected_a.pixels);
    assert_eq!(after - before, 0, "cyclic return compiled new pipelines");
}

fn warm_up_grid_shader() -> cranpose_ui_graphics::RuntimeShader {
    let mut shader = cranpose_ui_graphics::RuntimeShader::new(&format!(
        "{}\n// prepared-warm-up-grid\n@fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n    return vec4<f32>(0.2, u[0].x, 0.8, 1.0);\n}}",
        cranpose_ui_graphics::RUNTIME_SHADER_PRELUDE_WGSL,
    ));
    shader.set_position_independent(true);
    shader.set_placeholder(Some(cranpose_ui_graphics::ShaderPlaceholder {
        color: Color(1.0, 0.0, 0.0, 1.0),
        shape: None,
    }));
    shader
}

fn translucent_square() -> LayerNode {
    support::page_graph(
        16,
        16,
        vec![RenderNode::Layer(Box::new(
            shared_test_support::layer_node(
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 16.0,
                    height: 16.0,
                },
                ProjectiveTransform::identity(),
                cranpose_ui_graphics::GraphicsLayer {
                    alpha: 0.5,
                    ..cranpose_ui_graphics::GraphicsLayer::default()
                },
                vec![support::solid_rect(
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 16.0,
                        height: 16.0,
                    },
                    Color::WHITE,
                )],
            ),
        ))],
    )
}

// Preparing requested shader warm-ups without drawing any frame (as Android's
// `MY_PACKAGE_REPLACED` receiver does) persists those shader records alongside
// the compiled pipeline cache, so a later launch trusts them and renders an
// entire offscreen shader grid on Frame 0 with zero placeholders.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "subprocess test reads phase and cache path from environment"
)]
fn prepared_shader_warm_ups_persist_records_and_fill_offscreen_grid_on_frame_zero() {
    const PHASE: &str = "WARM_UP_GRID_PHASE";
    if let Ok(phase) = std::env::var(PHASE) {
        let _lock = support::gpu_test_lock();
        let cache = PathBuf::from(std::env::var_os(CACHE_FILE).expect("cache file"));
        let shader = warm_up_grid_shader();
        match phase.as_str() {
            "prepare" => {
                cranpose_ui_graphics::request_shader_warm_ups([shader.clone()]);
                let mut preparing =
                    support::LockedRenderer::compiling_in_background_beside_locked()
                        .expect("GPU required");
                assert!(
                    preparing.prepare_recorded_pipelines(Duration::from_secs(30), &|| false),
                    "requested shader warm-up must finish"
                );
                drop(preparing);
                wait_for_cache(&cache);
                let bytes = fs::read(&cache).expect("read prepared cache");
                let hash_bytes = shader.source_hash().to_le_bytes();
                assert!(
                    bytes.windows(8).any(|w| w == hash_bytes),
                    "prepared cache file must record the warmed shader's source hash"
                );
            }
            "relaunch" => {
                let page = crate::offscreen_shader_layers::page(
                    &shader,
                    cranpose_ui_graphics::CompositingStrategy::Offscreen,
                    0.4,
                );
                let expected = {
                    let mut reference =
                        support::LockedRenderer::beside_locked().expect("reference renderer");
                    support::capture_graph_settled(
                        &mut reference,
                        &crate::offscreen_shader_layers::page(
                            &shader,
                            cranpose_ui_graphics::CompositingStrategy::Auto,
                            0.4,
                        ),
                        96,
                        96,
                    )
                };
                let mut relaunch = support::LockedRenderer::compiling_in_background_beside_locked()
                    .expect("GPU required");
                let has_pipeline_cache = relaunch
                    .try_device()
                    .expect("GPU initialized")
                    .features()
                    .contains(wgpu::Features::PIPELINE_CACHE);
                cranpose_ui_graphics::request_shader_warm_ups([shader]);
                relaunch.prepare_recorded_pipelines(Duration::from_secs(30), &|| false);
                relaunch.set_fresh_fill_limit(Some(cranpose_render_wgpu::FreshFillLimit {
                    fills: std::num::NonZeroU32::new(64).expect("non-zero"),
                    span: Duration::from_millis(200),
                    idle_bytes: 48 * 1024 * 1024,
                }));
                support::capture_graph_settled(&mut relaunch, &translucent_square(), 16, 16);
                wait_for_warm_ups();
                let frame = support::capture_graph(&mut relaunch, &page, 96, 96);
                let stats = relaunch.last_frame_stats().expect("frame statistics");
                drop(relaunch);
                assert_eq!(
                    stats.placeholder_draws, 0,
                    "prepared shader warm-ups must render the full offscreen grid on Frame 0 (pipeline_cache={has_pipeline_cache}): {stats:?}"
                );
                support::assert_same_bytes(
                    "prepared warm-up grid",
                    96,
                    &frame.pixels,
                    &expected.pixels,
                );
            }
            _ => panic!("unknown phase: {phase}"),
        }
        return;
    }

    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let cache = files.select("prepared-warm-ups.bin");
    for phase in ["prepare", "relaunch"] {
        cache_process(
            "pipeline_cache_lifecycle::prepared_shader_warm_ups_persist_records_and_fill_offscreen_grid_on_frame_zero",
            &cache,
            &[(PHASE, OsStr::new(phase))],
        );
    }
}

// After an update discards the prior build's compiled driver blob, persisting
// this build's cache must NOT carry over uncompiled runtime shader records
// from the older build (otherwise the next launch would falsely trust them as
// cache hits and compile them synchronously on the present thread).
#[test]
fn an_updated_build_drops_uncompiled_runtime_shader_records() {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let cache = files.select("updated-uncompiled-shaders.bin");
    let old_shader = warm_up_grid_shader();
    let old_page = crate::offscreen_shader_layers::page(
        &old_shader,
        cranpose_ui_graphics::CompositingStrategy::Offscreen,
        0.25,
    );

    let mut previous =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    support::capture_graph_settled(&mut previous, &old_page, 96, 96);
    draw_kept_settled(&mut previous, &old_page);
    drop(previous);
    wait_for_cache(&cache);

    let mut old_build = fs::read(&cache).expect("read old build cache");
    let old_hash = old_shader.source_hash().to_le_bytes();
    assert!(
        old_build.windows(8).any(|w| w == old_hash),
        "old build must record its runtime shader"
    );
    old_build[0] ^= 0xff;
    fs::write(&cache, &old_build).expect("write updated build marker");

    // New build draws only a plain white square and never compiles `old_shader`.
    let mut updated =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    support::capture_graph_settled(&mut updated, &white_square(), 16, 16);
    drop(updated);
    wait_until(
        "updated build did not rewrite cache under its own build key",
        &cache,
        |bytes| bytes.first().copied() != Some(old_build[0]),
    );

    let rewritten = fs::read(&cache).expect("read rewritten cache");
    assert!(
        !rewritten.windows(8).any(|w| w == old_hash),
        "updated build must not carry uncompiled runtime shader records from the prior build"
    );
}

#[test]
fn shader_only_first_screen_skips_every_screen_warm_up_on_relaunch() {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let cache = files.select("shader-only-first-screen.bin");
    let shader = warm_up_grid_shader();
    let shader_page = crate::offscreen_shader_layers::page(
        &shader,
        cranpose_ui_graphics::CompositingStrategy::Offscreen,
        0.25,
    );

    let mut first =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    support::capture_graph_settled(&mut first, &shader_page, 96, 96);
    draw_kept_settled(&mut first, &shader_page);
    drop(first);
    wait_for_cache(&cache);

    support::wait_for_background_compiler_idle();
    let before = pipelines_created_off_frame();
    let requested = cranpose_ui_graphics::shader_warm_ups_after(0).len() as u64;
    let relaunch =
        support::LockedRenderer::compiling_in_background_beside_locked().expect("GPU required");
    support::wait_for_background_compiler_idle();
    let built_off_frame = pipelines_created_off_frame() - before;
    drop(relaunch);

    assert!(
        built_off_frame < requested + 12,
        "relaunching a recorded shader-only first screen built {built_off_frame} off-frame pipelines; warm_every_screen should not run"
    );
}
