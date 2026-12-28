// Glass that answers a finger by itself: the light follows the finger, and the
// press never shows as a rectangle around the glass.

use std::{cell::Cell, rc::Rc, time::Duration};

use cranpose::liquid::{Glass, GlassTouch, LiquidModifierExt, LiquidShape};
use cranpose_app_shell::AppShell;
use cranpose_foundation::PointerSource;
use cranpose_render_wgpu::{CapturedFrame, WgpuRenderer};
use cranpose_ui::{
    widgets::{Box, BoxSpec},
    Color, Modifier, Size,
};

use crate::liquid_page_support::headless_renderer;

const WINDOW: (u32, u32) = (320, 160);
const PANE: (f32, f32, f32, f32) = (40.0, 50.0, 240.0, 60.0);
const MIDDLE: u32 = 80;
const LEFT: u32 = 90;
const RIGHT: u32 = 230;

struct Pane {
    shell: AppShell<WgpuRenderer>,
    clicks: Rc<Cell<u32>>,
}

impl Pane {
    fn open(touch: GlassTouch) -> Option<Self> {
        let renderer = headless_renderer("glass-touch")?;
        let clicks = Rc::new(Cell::new(0));
        let counted = Rc::clone(&clicks);
        let mut shell = AppShell::new_with_size_and_density(
            renderer,
            cranpose_core::location_key(file!(), line!(), column!()),
            move || {
                let counted = Rc::clone(&counted);
                Box(
                    Modifier::empty()
                        .size(Size::new(WINDOW.0 as f32, WINDOW.1 as f32))
                        .background(Color(0.16, 0.28, 0.42, 1.0)),
                    BoxSpec::default(),
                    move || {
                        let counted = Rc::clone(&counted);
                        let glass = Glass::regular()
                            .shape(LiquidShape::Capsule)
                            .no_clip()
                            .touch(touch);
                        Box(
                            Modifier::empty()
                                .absolute_offset(PANE.0, PANE.1)
                                .size(Size::new(PANE.2, PANE.3))
                                .glass_effect(glass)
                                .clickable(move |_| counted.set(counted.get() + 1)),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
            },
            WINDOW,
            (WINDOW.0 as f32, WINDOW.1 as f32),
            1.0,
        );
        shell.set_pointer_source(PointerSource::Touch);
        let mut pane = Self { shell, clicks };
        pane.settle();
        Some(pane)
    }

    fn settle(&mut self) {
        for _ in 0..40 {
            self.shell
                .update_after_exact_interval(Duration::from_millis(16));
        }
    }

    fn press(&mut self, x: u32) {
        self.shell.set_cursor(x as f32, MIDDLE as f32);
        self.shell.pointer_pressed();
        self.settle();
    }

    fn drag(&mut self, x: u32) {
        self.shell.set_cursor(x as f32, MIDDLE as f32);
        self.settle();
    }

    fn release(&mut self) {
        self.shell.pointer_released();
        self.settle();
    }

    fn frame(&mut self) -> CapturedFrame {
        self.shell
            .renderer()
            .capture_frame_with_scale(WINDOW.0, WINDOW.1, 1.0)
            .expect("the pane draws")
    }
}

fn luma(frame: &CapturedFrame, x: u32, y: u32) -> f32 {
    let at = (y * frame.width + x) as usize * 4;
    let [r, g, b] = [0, 1, 2].map(|channel| f32::from(frame.pixels[at + channel]));
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[test]
fn the_light_of_a_touched_glass_follows_the_finger() {
    for touch in [GlassTouch::Glow, GlassTouch::Lift] {
        let Some(mut pane) = Pane::open(touch) else {
            return;
        };
        let rest = pane.frame();
        let gain = |frame: &CapturedFrame, x| luma(frame, x, MIDDLE) - luma(&rest, x, MIDDLE);

        pane.press(LEFT);
        let left = pane.frame();
        assert!(
            gain(&left, LEFT) > gain(&left, RIGHT) + 6.0,
            "{touch:?} lights up under the finger: {} beside {}",
            gain(&left, LEFT),
            gain(&left, RIGHT)
        );
        pane.drag(RIGHT);
        let right = pane.frame();
        assert!(
            gain(&right, RIGHT) > gain(&right, LEFT) + 6.0,
            "{touch:?} follows the finger: {} beside {}",
            gain(&right, RIGHT),
            gain(&right, LEFT)
        );
        pane.release();
        pane.settle();
        assert!(gain(&pane.frame(), RIGHT).abs() < 2.0, "{touch:?}");
    }
}

#[test]
fn a_press_on_round_glass_shows_no_rectangle() {
    for touch in [GlassTouch::Still, GlassTouch::Glow] {
        let Some(mut pane) = Pane::open(touch) else {
            return;
        };
        let rest = pane.frame();
        pane.press(160);
        let pressed = pane.frame();
        // A pixel in the corner of the node lies outside the capsule.
        for (x, y) in [(43, 53), (276, 53), (43, 106), (276, 106)] {
            let change = (luma(&pressed, x, y) - luma(&rest, x, y)).abs();
            assert!(change < 2.0, "{touch:?} at {x}, {y}: {change}");
        }
        pane.release();
        assert_eq!(pane.clicks.get(), 1, "{touch:?} keeps its click");
    }
}
