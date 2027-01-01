// A drop shadow whose colour changes every frame blurs again each frame into
// the one surface its draw keeps: the renderer keeps no surface for each
// colour it showed, and after the first frames it creates no texture. A
// surface it blurs into again draws what a fresh one draws, and once the
// shadows stop changing the renderer lets go of the surfaces it set aside.

use std::{cell::RefCell, rc::Rc, sync::MutexGuard};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, mutableStateOf};
use cranpose_render_wgpu::{CapturedFrame, RenderStatsSnapshot, WgpuRenderer};
use cranpose_ui::{LayerShape, RoundedCornerShape};
use support::page::*;

use crate::support;

const FRAME: u32 = 160;
// The cards, each casting its own shadow.
const CARDS: u32 = 3;
// The frames that change the shadows' colour.
const FRAMES: i32 = 12;
// Still frames after which no texture a frame let go of is held: twice the
// frames a pool keeps an unused texture, once in the shadow cache and once
// in the offscreen pool.
const STILL_FRAMES: usize = 250;

// `CARDS` white cards in a column, each casting a shadow blurred 8 points
// whose darkness `tint` picks, 90 points wide or, when `narrow`, 70.
#[composable]
fn Cards(tint: MutableState<i32>, narrow: MutableState<bool>) {
    FramePage(FRAME, FRAME, Color(0.85, 0.85, 0.9, 1.0), move || {
        let width = if narrow.get() { 70.0 } else { 90.0 };
        for card in 0..CARDS {
            Box(
                rect_modifier([30.0, 12.0 + card as f32 * 48.0, width, 32.0])
                    .drop_shadow(
                        LayerShape::Rounded(RoundedCornerShape::uniform(8.0)),
                        move |shadow| {
                            shadow.radius = 8.0;
                            shadow.offset.y = 3.0;
                            shadow.color = Color(
                                0.03 * tint.get() as f32 + 0.1 * card as f32,
                                0.0,
                                0.0,
                                0.3 + tint.get() as f32 * 0.03 + card as f32 * 0.01,
                            );
                        },
                    )
                    .background(Color::WHITE),
                BoxSpec::default(),
                || {},
            );
        }
    });
}

struct Page {
    shell: AppShell<WgpuRenderer>,
    tint: MutableState<i32>,
    narrow: MutableState<bool>,
}

impl Page {
    // The cards on a headless renderer, behind the GPU test lock, tinted
    // `tint` and 90 points wide; `None` where no GPU renders.
    fn open(tint: i32) -> Option<(MutexGuard<'static, ()>, Self)> {
        let (lock, renderer) = match support::headless_renderer_parts() {
            Ok(parts) => parts,
            Err(err) => {
                eprintln!("skipping (headless WGPU init failed): {err}");
                return None;
            }
        };
        type States = (MutableState<i32>, MutableState<bool>);
        let remembered: Rc<RefCell<Option<States>>> = Rc::new(RefCell::new(None));
        let remembered_by_app = Rc::clone(&remembered);
        let mut shell = AppShell::new(renderer, location_key(file!(), line!(), column!()), {
            move || {
                let tint = cranpose_core::remember(|| mutableStateOf(tint)).with(|tint| *tint);
                let narrow =
                    cranpose_core::remember(|| mutableStateOf(false)).with(|narrow| *narrow);
                *remembered_by_app.borrow_mut() = Some((tint, narrow));
                Cards(tint, narrow);
            }
        });
        shell.set_viewport(FRAME as f32, FRAME as f32);
        shell.set_buffer_size(FRAME, FRAME);
        shell.update();
        let (tint, narrow) = (*remembered.borrow()).expect("the page remembers its states");
        Some((
            lock,
            Self {
                shell,
                tint,
                narrow,
            },
        ))
    }

    fn capture(&mut self) -> CapturedFrame {
        self.shell.update();
        self.shell
            .renderer()
            .capture_frame(FRAME, FRAME)
            .expect("the frame draws")
    }

    fn frame(&mut self) -> RenderStatsSnapshot {
        self.capture();
        self.shell
            .renderer()
            .last_frame_stats()
            .expect("frame stats")
    }

    // The textures the renderer's device holds once its GPU work is done.
    fn live_textures(&mut self) -> u64 {
        let device = self.shell.renderer().try_device().expect("a device");
        drop(device.poll(wgpu::PollType::wait_indefinitely()));
        u64::try_from(device.get_internal_counters().hal.textures.read())
            .expect("non-negative HAL texture count")
    }
}

#[test]
fn drop_shadows_that_change_every_frame_create_no_textures() {
    let Some((_lock, mut page)) = Page::open(0) else {
        return;
    };
    page.frame();
    for tint in 1..=FRAMES {
        page.tint.set(tint);
        let stats = page.frame();
        assert_eq!(
            stats.shadow_shape_cache_misses, CARDS,
            "frame {tint} blurs each changed shadow"
        );
        if tint > 2 {
            assert_eq!(
                stats.offscreen_news, 0,
                "frame {tint} creates {} textures",
                stats.offscreen_news
            );
        }
    }
}

// The cards' last frame after `FRAMES` frames that change their tint and
// their width, each frame's shadows blurred into the surfaces the frame
// before last drew, and the stats of that frame.
fn reused_last_frame() -> Option<(CapturedFrame, RenderStatsSnapshot)> {
    let (_lock, mut page) = Page::open(0)?;
    page.frame();
    for tint in 1..FRAMES {
        page.tint.set(tint);
        page.narrow.set(tint % 2 == 1);
        page.frame();
    }
    page.tint.set(FRAMES);
    page.narrow.set(FRAMES % 2 == 1);
    let last = page.capture();
    let stats = page
        .shell
        .renderer()
        .last_frame_stats()
        .expect("frame stats");
    Some((last, stats))
}

#[test]
fn a_shadow_blurred_into_a_surface_set_aside_draws_what_a_fresh_surface_draws() {
    let Some((reused, stats)) = reused_last_frame() else {
        return;
    };
    assert_eq!(
        stats.offscreen_news, 0,
        "the last frame reuses its surfaces"
    );
    let Some((_lock, mut fresh)) = Page::open(FRAMES) else {
        return;
    };
    fresh.narrow.set(FRAMES % 2 == 1);
    let fresh = fresh.capture();
    assert!(
        reused.pixels == fresh.pixels,
        "the reused surfaces draw other pixels than fresh ones"
    );
}

// The textures the device holds after `STILL_FRAMES` frames of the cards
// tinted `FRAMES`, tinted 0 at first and changed every frame up to `FRAMES`
// when `animated`.
fn live_textures_after_still_frames(animated: bool) -> Option<u64> {
    let (_lock, mut page) = Page::open(if animated { 0 } else { FRAMES })?;
    page.frame();
    if animated {
        for tint in 1..=FRAMES {
            page.tint.set(tint);
            page.frame();
        }
    }
    for _ in 0..STILL_FRAMES {
        page.frame();
    }
    Some(page.live_textures())
}

#[test]
fn shadows_that_stopped_changing_hold_no_more_textures_than_shadows_that_never_changed() {
    let Some(animated) = live_textures_after_still_frames(true) else {
        return;
    };
    let Some(still) = live_textures_after_still_frames(false) else {
        return;
    };
    assert!(
        animated <= still,
        "the stopped shadows hold {animated} textures, shadows that never changed {still}"
    );
}
