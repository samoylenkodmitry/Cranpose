// Glass that answers a finger by itself: it swells and lights up as the
// interactive glass of iOS does. The press never shows as a rectangle.

use std::{cell::Cell, rc::Rc, time::Duration};

use cranpose::liquid::{Glass, GlassTouch, LiquidModifierExt, LiquidShape};
use cranpose_app_shell::AppShell;
use cranpose_foundation::PointerSource;
use cranpose_render_wgpu::{CapturedFrame, WgpuRenderer};
use cranpose_ui::{
    widgets::{Box, BoxSpec},
    Alignment, Color, Modifier, Size,
};

use crate::liquid_page_support::headless_renderer;

const WINDOW: (u32, u32) = (320, 200);
const PANE: Size = Size {
    width: 240.0,
    height: 60.0,
};
const MIDDLE: u32 = 100;
const LEFT: u32 = 90;
const RIGHT: u32 = 230;
// The renderer draws this many pixels for one dp of the window.
const DENSITY: u32 = 3;

struct Pane {
    shell: AppShell<WgpuRenderer>,
    clicks: Rc<Cell<u32>>,
}

fn glass(size: Size, touch: GlassTouch) -> Modifier {
    Modifier::empty()
        .absolute_offset(
            (WINDOW.0 as f32 - size.width) * 0.5,
            (WINDOW.1 as f32 - size.height) * 0.5,
        )
        .size(size)
        .glass_effect(
            Glass::regular()
                .shape(LiquidShape::RoundedRect(24.0f32.min(size.height * 0.5)))
                .no_clip()
                .shadow(false)
                .tint(Color(1.0, 1.0, 1.0, 0.4))
                .touch(touch),
        )
}

impl Pane {
    fn open(size: Size, touch: GlassTouch) -> Option<Self> {
        Self::show(move |clicks| {
            Box(
                glass(size, touch).clickable(move |_| clicks.set(clicks.get() + 1)),
                BoxSpec::default(),
                || {},
            );
        })
    }

    fn show(content: impl Fn(Rc<Cell<u32>>) + Clone + 'static) -> Option<Self> {
        let renderer = headless_renderer("glass-touch")?;
        let clicks = Rc::new(Cell::new(0));
        let counted = Rc::clone(&clicks);
        let mut shell = AppShell::new_with_size_and_density(
            renderer,
            cranpose_core::location_key(file!(), line!(), column!()),
            move || {
                let counted = Rc::clone(&counted);
                let content = content.clone();
                Box(
                    Modifier::empty()
                        .size(Size::new(WINDOW.0 as f32, WINDOW.1 as f32))
                        .background(Color(0.10, 0.16, 0.42, 1.0)),
                    BoxSpec::default(),
                    move || content(Rc::clone(&counted)),
                );
            },
            WINDOW,
            (WINDOW.0 as f32, WINDOW.1 as f32),
            1.0,
        );
        shell.set_pointer_source(PointerSource::Touch);
        let mut pane = Self { shell, clicks };
        pane.wait(640);
        Some(pane)
    }

    fn wait(&mut self, millis: u64) {
        for _ in 0..millis / 16 {
            self.shell
                .update_after_exact_interval(Duration::from_millis(16));
        }
    }

    // The frames here follow a clock of their own, 16 ms each. An event with
    // the time of the real clock would start its spring late on a busy host.
    fn move_to(&mut self, x: u32) {
        let now = self.shell.exact_pointer_event_time(None);
        self.shell
            .set_cursor_at_event_time(x as f32, MIDDLE as f32, now);
    }

    fn press(&mut self, x: u32) {
        self.move_to(x);
        let now = self.shell.exact_pointer_event_time(None);
        self.shell.pointer_pressed_at_event_time(now);
        self.wait(640);
    }

    fn drag(&mut self, x: u32) {
        self.move_to(x);
        self.wait(640);
    }

    fn release(&mut self) {
        let now = self.shell.exact_pointer_event_time(None);
        self.shell.pointer_released_at_event_time(now);
        self.wait(640);
    }

    fn frame(&mut self) -> CapturedFrame {
        self.shell
            .renderer()
            .capture_frame_with_scale(WINDOW.0, WINDOW.1, 1.0)
            .expect("the pane draws")
    }

    // The width and the height of what differs from the ground, in dp.
    fn extent(&mut self) -> (f32, f32) {
        let frame = self
            .shell
            .renderer()
            .capture_frame_with_scale(WINDOW.0 * DENSITY, WINDOW.1 * DENSITY, DENSITY as f32)
            .expect("the pane draws");
        let ground = luma(&frame, 1, 1);
        let differs = |x, y| (luma(&frame, x, y) - ground).abs() > 5.0;
        let along = |length: u32, hit: &dyn Fn(u32) -> bool| {
            let first = (0..length).find(|at| hit(*at)).expect("the glass shows");
            let last = (0..length).rfind(|at| hit(*at)).expect("the glass shows");
            (last - first + 1) as f32 / DENSITY as f32
        };
        (
            along(frame.width, &|x| differs(x, frame.height / 2)),
            along(frame.height, &|y| differs(frame.width / 2, y)),
        )
    }
}

fn luma(frame: &CapturedFrame, x: u32, y: u32) -> f32 {
    let at = (y * frame.width + x) as usize * 4;
    let [r, g, b] = [0, 1, 2].map(|channel| f32::from(frame.pixels[at + channel]));
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[test]
fn the_light_of_a_touched_glass_follows_the_finger() {
    let Some(mut pane) = Pane::open(PANE, GlassTouch::Lift) else {
        return;
    };
    let rest = pane.frame();
    let gain = |frame: &CapturedFrame, x| luma(frame, x, MIDDLE) - luma(&rest, x, MIDDLE);

    pane.press(LEFT);
    let left = pane.frame();
    assert!(
        gain(&left, LEFT) > gain(&left, RIGHT) + 6.0,
        "it lights up under the finger: {} beside {}",
        gain(&left, LEFT),
        gain(&left, RIGHT)
    );
    pane.drag(RIGHT);
    let right = pane.frame();
    assert!(
        gain(&right, RIGHT) > gain(&right, LEFT) + 6.0,
        "it follows the finger: {} beside {}",
        gain(&right, RIGHT),
        gain(&right, LEFT)
    );
    pane.release();
    pane.wait(640);
    assert!(gain(&pane.frame(), RIGHT).abs() < 2.0);
}

#[test]
fn a_press_on_round_glass_shows_no_rectangle() {
    for touch in [GlassTouch::Still, GlassTouch::Lift] {
        let Some(mut pane) = Pane::open(PANE, touch) else {
            return;
        };
        let rest = pane.frame();
        pane.press(160);
        let pressed = pane.frame();
        // A pixel in the corner of the swollen node lies outside its round shape.
        for (x, y) in [(35, 71), (284, 71), (35, 128), (284, 128)] {
            let change = (luma(&pressed, x, y) - luma(&rest, x, y)).abs();
            assert!(change < 2.0, "{touch:?} at {x}, {y}: {change}");
        }
        pane.release();
        assert_eq!(pane.clicks.get(), 1, "{touch:?} keeps its click");
    }
}

// The size of the interactive glass of iOS 27.2 at rest and under a finger,
// measured in recordings of the simulator.
const ON_IOS: [((f32, f32), (f32, f32)); 8] = [
    ((48.0, 48.0), (64.0, 64.0)),
    ((60.0, 36.0), (76.0, 46.0)),
    ((104.0, 44.0), (120.0, 51.0)),
    ((104.0, 104.0), (120.0, 120.0)),
    ((120.0, 48.0), (135.3, 54.7)),
    ((280.0, 56.0), (294.7, 59.3)),
    ((160.0, 80.0), (172.0, 86.3)),
    ((280.0, 160.0), (284.0, 162.7)),
];

#[test]
fn a_pressed_glass_swells_as_the_glass_of_ios() {
    for ((width, height), (wide, tall)) in ON_IOS {
        let Some(mut pane) = Pane::open(Size::new(width, height), GlassTouch::Lift) else {
            return;
        };
        let rest = pane.extent();
        pane.press(160);
        let held = pane.extent();
        for (name, grown, on_ios) in [
            ("width", held.0 - rest.0, wide - width),
            ("height", held.1 - rest.1, tall - height),
        ] {
            assert!(
                (grown - on_ios).abs() < 1.5,
                "the {name} of {width} by {height} grows by {grown}, on iOS by {on_ios}"
            );
        }
        pane.release();
        pane.wait(640);
        assert_eq!(pane.extent(), rest, "{width} by {height} comes back");
    }
}

#[test]
fn only_the_upper_of_two_glasses_answers() {
    let card = Size::new(280.0, 120.0);
    let Some(mut alone) = Pane::open(card, GlassTouch::Lift) else {
        return;
    };
    let mut under = Pane::show(move |_| {
        Box(
            glass(card, GlassTouch::Lift),
            BoxSpec::default().content_alignment(Alignment::CENTER),
            || {
                Box(
                    Modifier::empty()
                        .size(Size::new(80.0, 44.0))
                        .glass_effect(Glass::regular().shadow(false).touch(GlassTouch::Lift)),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    })
    .expect("a renderer is here");
    let rest = under.extent().0;
    alone.press(160);
    under.press(160);
    let swollen = alone.extent().0;
    assert!(
        swollen > rest + 5.0,
        "a card alone swells from {rest}: {swollen}"
    );
    assert_eq!(
        under.extent().0,
        rest,
        "the card under a button keeps its size"
    );
}
