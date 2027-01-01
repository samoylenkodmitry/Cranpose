//! The GPU paints an app's heavy shader in bands between the frames. The page
//! goes on meanwhile and shows the last whole picture.

use std::{cell::Cell, thread, time::Duration};

use cranpose_app_shell::AppShell;
use cranpose_core::MutableState;
use cranpose_render_common::Renderer;
use cranpose_render_wgpu::{PresentOutcome, PublishOutcome, TestImages, WgpuRenderer};

use crate::{
    heavy_draws::{
        AWAY, HEIGHT, PAGES, PHASE, Page, SPAN, Shown, WIDTH, Weight, assert_same, shell,
    },
    pipeline_cache_lifecycle::CacheFiles,
    present_runtime_contract::{drain_outcomes, threaded_parts_beside_locked},
    support,
};

#[expect(
    clippy::disallowed_methods,
    reason = "the test stands in for the display"
)]
fn wait(time: Duration) {
    thread::sleep(time);
}

// The time that a display leaves between two frames.
const BETWEEN_FRAMES: Duration = Duration::from_millis(2);
// The same for a page that has the pace of a common display.
const REFRESH: Duration = Duration::from_millis(16);

type State = &'static thread::LocalKey<Cell<Option<MutableState<f32>>>>;

// A window that shows the frames of one app. A test holds the lock of the GPU
// for all its windows.
struct Window {
    shell: AppShell<WgpuRenderer>,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    between_frames: Duration,
    // The bands painted before each frame that drew.
    bands: Vec<u32>,
}

impl Window {
    fn open(shown: Shown) -> Self {
        let renderer = support::headless_renderer_beside_locked().expect("the test needs a GPU");
        Self::of(renderer, shown)
    }

    // The window of an app that starts and compiles in the background. What it
    // recorded in earlier starts is built.
    fn start(shown: Shown) -> Self {
        let format = wgpu::TextureFormat::Bgra8UnormSrgb;
        let renderer = support::headless_renderer_compiling_in_background_for_beside_locked(format);
        let renderer = renderer.expect("the test needs a GPU");
        support::wait_for_background_compiler_idle();
        Self::of(renderer, shown)
    }

    fn of(renderer: WgpuRenderer, shown: Shown) -> Self {
        let mut shell = shell(renderer, shown);
        let device = shell.renderer().try_device().expect("device").clone();
        let (texture, view) = support::swapchain_target(&device, WIDTH, HEIGHT);
        Self {
            shell,
            texture,
            view,
            between_frames: BETWEEN_FRAMES,
            bands: Vec::new(),
        }
    }

    // One turn of the frame loop. Returns whether it drew.
    fn frame(&mut self) -> bool {
        wait(self.between_frames);
        self.shell.update();
        let renderer = self.shell.renderer();
        if renderer.shows_scene(WIDTH, HEIGHT) {
            return false;
        }
        // A loaded host's GPU may lag: the frame waits for it and draws again.
        support::draw_settled(renderer, |renderer| {
            renderer.render_kept_texture(&self.view)
        })
        .expect("the frame draws");
        let stats = renderer.last_frame_stats().expect("frame stats");
        self.bands.push(stats.effect_bands);
        true
    }

    fn picture(&mut self) -> Vec<u8> {
        let shown = self.texture.clone();
        self.read(&shown)
    }

    fn gpu(&mut self) -> (wgpu::Device, wgpu::Queue) {
        let renderer = self.shell.renderer();
        let device = renderer.try_device().expect("device").clone();
        (
            device,
            renderer.try_queue_for_tests().expect("queue").clone(),
        )
    }

    fn read(&mut self, texture: &wgpu::Texture) -> Vec<u8> {
        let (device, queue) = self.gpu();
        support::read_texture(&device, &queue, texture)
    }

    // What the window shows now, for a look at it after later frames.
    fn copy(&mut self) -> wgpu::Texture {
        let (device, queue) = self.gpu();
        let (copy, _) = support::swapchain_target(&device, WIDTH, HEIGHT);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_texture(
            self.texture.as_image_copy(),
            copy.as_image_copy(),
            copy.size(),
        );
        queue.submit([encoder.finish()]);
        copy
    }

    fn set(&self, state: State, value: f32) {
        let state = state.with(Cell::get).expect("the page is composed");
        self.shell.debug_enter_app_context(|| state.set(value));
    }

    fn rests(&mut self) -> bool {
        !self.shell.renderer().needs_frame_warmup()
    }

    // Lets the frames run until the page rests. Returns the pictures that it
    // showed on the way.
    fn settle(&mut self) -> Vec<Vec<u8>> {
        let mut pictures = Vec::new();
        for _ in 0..2000 {
            if self.frame() {
                pictures.push(self.picture());
            } else if self.rests() {
                return pictures;
            }
        }
        panic!("the page asks for frames for good");
    }
}

// The picture that the page of `shown` comes to after `states`.
fn settled(shown: Shown, states: &[(State, f32)]) -> Vec<u8> {
    let mut window = Window::open(shown);
    for (state, value) in states {
        window.set(state, *value);
    }
    window.settle();
    window.picture()
}

#[test]
fn a_page_shows_its_layer_until_the_whole_painting() {
    let _lock = support::gpu_test_lock();
    for opacity in [1.0, 0.6] {
        let bare = settled((Page::Bare, Weight::Light, opacity), &[]);
        for page in [Page::Layer, Page::Tail] {
            let whole = settled((page, Weight::Light, opacity), &[]);
            let mut window = Window::open((page, Weight::Heavy, opacity));
            let pictures = window.settle();
            let told = format!("{page:?} at {opacity}");
            assert_eq!(pictures.len(), 2, "{told}: frames between draw nothing");
            assert_same(&told, &bare, &pictures[0]);
            assert_same(&told, &whole, &pictures[1]);
            assert_eq!(
                window.bands[0], 0,
                "{told}: the first frame waits for no band"
            );
            assert!(window.bands[1] > 4, "{told}: {:?}", window.bands);
        }
    }
}

#[test]
fn every_page_comes_to_the_picture_of_a_whole_draw() {
    let _lock = support::gpu_test_lock();
    for page in PAGES {
        let whole = settled((page, Weight::Light, 0.6), &[]);
        let painted = settled((page, Weight::Heavy, 0.6), &[]);
        assert_same(&format!("{page:?}"), &whole, &painted);
    }
}

#[test]
fn the_newest_state_follows_a_running_painting() {
    let _lock = support::gpu_test_lock();
    let whole = |phase| settled((Page::Tail, Weight::Light, 1.0), &[(&PHASE, phase)]);
    let (first, last) = (whole(0.0), whole(5.0));
    let mut window = Window::open((Page::Tail, Weight::Slow, 1.0));
    assert!(window.frame(), "the first frame shows the layer");
    let bare = window.picture();
    // A slider moves while the first painting runs.
    let mut pictures = vec![bare.clone()];
    for phase in [1.0, 2.0, 3.0, 4.0, 5.0] {
        window.set(&PHASE, phase);
        if window.frame() {
            pictures.push(window.picture());
        }
    }
    pictures.extend(window.settle());
    pictures.dedup();
    assert_eq!(pictures.len(), 3, "the page shows no state between");
    assert_same("the layer", &bare, &pictures[0]);
    assert_same("the painting that ran", &first, &pictures[1]);
    assert_same("the newest state", &last, &pictures[2]);
}

#[test]
fn a_painting_ends_while_the_page_moves() {
    let _lock = support::gpu_test_lock();
    let mut window = Window::open((Page::Tail, Weight::Heavy, 0.6));
    let mut turns = 0u16;
    while turns < 200 && window.bands.iter().sum::<u32>() < 5 || !window.rests() {
        window.set(&AWAY, f32::from(turns));
        assert!(window.frame(), "the page moves in each frame");
        turns += 1;
        assert!(turns < 2000, "the page paints for good");
    }
    let away = f32::from(turns - 1);
    window.settle();
    let whole = settled((Page::Tail, Weight::Light, 0.6), &[(&AWAY, away)]);
    assert_same("while a card moves", &whole, &window.picture());
}

#[test]
fn an_earlier_picture_keeps_its_size_and_place() {
    let _lock = support::gpu_test_lock();
    let mut window = Window::open((Page::Tail, Weight::Heavy, 1.0));
    window.settle();
    let before = window.picture();
    window.set(&SPAN, 430.0);
    assert!(window.frame(), "the page draws the change");
    // The new end of the layer stays empty and nothing is stretched.
    assert_same("before the new painting", &before, &window.picture());
    window.settle();
    let whole = settled((Page::Tail, Weight::Light, 1.0), &[(&SPAN, 430.0)]);
    assert_same("at the new size", &whole, &window.picture());
}

// The rest of a layer whose page goes on.
#[derive(Clone, Copy, Debug)]
enum Rest {
    Long,
    // The host lets idle memory go in it.
    Trimmed,
}

#[test]
fn a_layer_that_changes_after_a_rest_shows_its_earlier_picture() {
    let _lock = support::gpu_test_lock();
    for (page, rest) in [
        (Page::Space, Rest::Long),
        (Page::Space, Rest::Trimmed),
        (Page::Tail, Rest::Long),
    ] {
        let mut window = Window::open((page, Weight::Slow, 1.0));
        window.settle();
        let turns: u8 = match rest {
            Rest::Long => 150,
            Rest::Trimmed => 3,
        };
        // The frames draw the layer from a picture kept around it.
        for turn in (0..turns).rev() {
            window.set(&AWAY, f32::from(turn));
            assert!(window.frame(), "the page moves in each frame");
        }
        if matches!(rest, Rest::Trimmed) {
            window.shell.renderer().release_idle_memory(false);
        }
        let before = window.picture();
        window.set(&PHASE, 5.0);
        assert!(window.frame(), "the page draws the change");
        let told = format!("{page:?} after a rest: {rest:?}");
        assert_same(&told, &before, &window.picture());
    }
}

#[test]
fn a_capture_while_a_painting_runs_is_complete() {
    let _lock = support::gpu_test_lock();
    let shown = |weight| (Page::Tail, weight, 0.6);
    let (_, whole) = {
        let mut light = Window::open(shown(Weight::Light));
        support::update_and_capture(&mut light.shell, WIDTH, HEIGHT)
    };
    let mut window = Window::open(shown(Weight::Slow));
    window.frame();
    window.frame();
    assert!(!window.rests(), "the painting runs");
    let (_, capture) = support::update_and_capture(&mut window.shell, WIDTH, HEIGHT);
    assert_same("the capture", &whole.pixels, &capture.pixels);
    window.settle();
    let settled = settled(shown(Weight::Light), &[]);
    assert_same("the window after it", &settled, &window.picture());
}

#[test]
fn a_small_shader_draws_without_bands_at_every_start() {
    let _lock = support::gpu_test_lock();
    let whole = settled((Page::Tail, Weight::Light, 1.0), &[]);
    let files = CacheFiles::new();
    files.select("small-shader.bin");
    for start in ["the first start", "the second start"] {
        let mut window = Window::start((Page::Tail, Weight::Bounded, 1.0));
        window.settle();
        let bands = window.bands.iter().sum::<u32>();
        assert_eq!(bands, 0, "{start}: four rounds at most are no heavy draw");
        assert_same(start, &whole, &window.picture());
    }
}

#[test]
fn memory_pressure_starts_a_painting_again() {
    let _lock = support::gpu_test_lock();
    let mut window = Window::open((Page::Tail, Weight::Slow, 0.6));
    window.frame();
    window.frame();
    assert!(!window.rests(), "the painting runs");
    window.shell.renderer().release_idle_memory(true);
    window.settle();
    let whole = settled((Page::Tail, Weight::Light, 0.6), &[]);
    assert_same("after the pressure", &whole, &window.picture());
}

#[test]
fn the_present_thread_paints_between_its_frames() {
    let _lock = support::gpu_test_lock();
    let format = wgpu::TextureFormat::Bgra8UnormSrgb;
    let (mut renderer, target) =
        threaded_parts_beside_locked(format).expect("the test needs a GPU");
    let mut runtime = renderer.init_gpu_inline_for_tests(target);
    let attached = renderer.present_thread().and_then(|thread| {
        thread.send_attach_offscreen_unacked_for_tests(WIDTH, HEIGHT, TestImages::Kept(3))
    });
    runtime.pump();
    let attached = attached.expect("the runtime takes a surface");
    attached.try_recv().expect("the surface is attached");
    let mut shell = shell(renderer, (Page::Tail, Weight::Heavy, 0.6));
    let mut drawn = Vec::new();
    let mut turns = 0;
    while turns == 0 || shell.renderer().needs_frame_warmup() || shell.renderer().awaits_pipelines()
    {
        wait(BETWEEN_FRAMES);
        turns += 1;
        assert!(turns < 2000, "the page asks for frames for good");
        shell.update();
        let published = shell.renderer().publish_frame(WIDTH, HEIGHT);
        assert_eq!(published, PublishOutcome::Published);
        runtime.pump();
        for (_, outcome) in drain_outcomes(shell.renderer()) {
            if outcome != PresentOutcome::Unchanged {
                assert_eq!(outcome, PresentOutcome::Presented);
                let stats = shell.renderer().last_frame_stats().expect("frame stats");
                drawn.push((stats.placeholder_draws > 0, stats.effect_bands));
            }
        }
    }
    let last = drawn.last().expect("the page is drawn");
    assert!(!last.0, "the last frame shows the painting: {drawn:?}");
    let bands: u32 = drawn.iter().map(|frame| frame.1).sum();
    assert!(bands > 4, "the picture comes in bands: {drawn:?}");
}

#[test]
fn a_page_at_rest_paints_on_between_two_frames() {
    let _lock = support::gpu_test_lock();
    // A frame that ends gives the GPU two bands at most. Another process may
    // keep the host from its timers, so one of some tries is enough.
    let paints_on = (0..5).any(|_| {
        let mut window = Window::open((Page::Tail, Weight::Heavy, 1.0));
        window.frame();
        let mut frames = 1;
        while window.bands.len() < 2 {
            wait(Duration::from_millis(40));
            window.frame();
            frames += 1;
            assert!(frames < 1000, "the page asks for frames for good");
        }
        window.bands[1] > 2 * frames
    });
    assert!(paints_on, "the GPU rests until the next frame");
}

// Whether the window of a page in motion comes to show in each frame the picture
// that the frame asks for, within so many `rounds` of its animation.
fn follows_each_frame(page: Page, weight: Weight, rounds: usize) -> bool {
    let phases = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0];
    let mut light = Window::open((page, Weight::Light, 0.6));
    let whole = phases.map(|phase| {
        light.set(&PHASE, phase);
        assert!(light.frame(), "a light shader draws in its frame");
        light.picture()
    });
    let mut window = Window::open((page, weight, 0.6));
    window.between_frames = REFRESH;
    (0..rounds).any(|_| {
        window.bands.clear();
        let shown = phases.map(|phase| {
            window.set(&PHASE, phase);
            assert!(window.frame(), "the page moves in each frame");
            // Reading each frame would hold up the page.
            window.copy()
        });
        window.bands == [0; 7]
            && shown.iter().zip(&whole).all(|(shown, whole)| {
                let shown = window.read(shown);
                support::pixels_differing_beyond(WIDTH, whole, &shown, 1).is_empty()
            })
    })
}

#[test]
fn a_frame_draws_an_animated_effect_that_it_has_room_for() {
    let _lock = support::gpu_test_lock();
    for page in [Page::Tail, Page::Layer] {
        // Another process may take the GPU, so the page may lose some refreshes.
        assert!(follows_each_frame(page, Weight::Heavy, 60), "{page:?}");
        assert!(!follows_each_frame(page, Weight::Slow, 4), "{page:?}");
    }
}
