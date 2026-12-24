// The lens of a held control is larger than the control and draws past it: a
// frame that draws only what changed equals the frame drawn whole, while the
// lens moves, also when an edge cuts the control off and leaves the lens.

use std::{cell::RefCell, rc::Rc, time::Duration};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, mutableStateOf, remember};
use cranpose_liquid::{
    LiquidTheme, LiquidThemeSpec,
    widgets::{LiquidSlider, LiquidToggle},
};
use cranpose_render_wgpu::{FrameDamage, WgpuRenderer};
use cranpose_ui::{Box, BoxSpec, Color, Modifier, composable};

use crate::support::{self, rect_modifier};

const WIDTH: u32 = 480;
const HEIGHT: u32 = 480;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const FRAME: Duration = Duration::from_nanos(16_666_667);
const CONTROL_X: f32 = 60.0;
// How tall the box of each control is.
const TOGGLE_HEIGHT: f32 = 28.0;
const SLIDER_HEIGHT: f32 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Toggle,
    Slider,
}

impl Control {
    fn height(self) -> f32 {
        match self {
            Self::Toggle => TOGGLE_HEIGHT,
            Self::Slider => SLIDER_HEIGHT,
        }
    }
}

// What cuts the control off at its top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    Window,
    // A container that clips, `CONTAINER_Y` below the window's edge.
    Container,
}

const CONTAINER_Y: u16 = 60;

impl Edge {
    fn row(self) -> u16 {
        match self {
            Self::Window => 0,
            Self::Container => CONTAINER_Y,
        }
    }

    fn y(self) -> f32 {
        f32::from(self.row())
    }
}

#[composable]
fn Page(control: Control, edge: Edge, y: MutableState<f32>) {
    Box(
        Modifier::empty()
            .fill_max_size()
            .background(Color(0.96, 0.93, 0.9, 1.0)),
        BoxSpec::default(),
        move || {
            for stripe in 0..24_u8 {
                let stripe = f32::from(stripe);
                Box(
                    rect_modifier([0.0, stripe * 20.0, WIDTH as f32, 7.0]).background(Color(
                        0.2 + stripe * 0.05,
                        0.5,
                        0.8,
                        1.0,
                    )),
                    BoxSpec::default(),
                    || {},
                );
            }
            let frame = rect_modifier([0.0, edge.y(), WIDTH as f32, 150.0]);
            let frame = match edge {
                Edge::Window => frame,
                Edge::Container => frame.clip_to_bounds(),
            };
            Box(frame, BoxSpec::default(), move || {
                let place = Modifier::empty().offset(CONTROL_X, y.get());
                match control {
                    Control::Toggle => LiquidToggle(place, true, |_| {}),
                    Control::Slider => LiquidSlider(place.width(120.0), 0.4, |_| {}),
                }
            });
        },
    );
}

struct Harness {
    shell: AppShell<WgpuRenderer>,
    y: MutableState<f32>,
    kept: (wgpu::Texture, wgpu::TextureView),
    whole: (wgpu::Texture, wgpu::TextureView),
    frames: u32,
}

impl Harness {
    fn new(renderer: WgpuRenderer, control: Control, edge: Edge) -> Self {
        let device = renderer.try_device().expect("device").clone();
        let target = || {
            support::render_target(
                &device,
                WIDTH,
                HEIGHT,
                FORMAT,
                wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::TEXTURE_BINDING,
            )
        };
        let (kept, whole) = (target(), target());
        let slot = Rc::new(RefCell::new(None));
        let remembered = Rc::clone(&slot);
        let shell = AppShell::new_with_size_and_density(
            renderer,
            location_key(file!(), line!(), column!()),
            move || {
                let y = remember(|| mutableStateOf(40.0_f32)).with(|state| *state);
                *remembered.borrow_mut() = Some(y);
                LiquidTheme(LiquidThemeSpec::default(), move || Page(control, edge, y));
            },
            (WIDTH, HEIGHT),
            (WIDTH as f32, HEIGHT as f32),
            1.0,
        );
        let y = slot.borrow().expect("the page remembers its place");
        Self {
            shell,
            y,
            kept,
            whole,
            frames: 0,
        }
    }

    // The next frame, drawn over the one before and then whole: both are
    // equal. Gives the pixels.
    fn frame(&mut self, label: &str) -> Vec<u8> {
        self.shell.update_after_exact_interval(FRAME);
        let renderer = self.shell.renderer();
        let device = renderer.try_device().expect("device").clone();
        let queue = renderer.try_queue_for_tests().expect("queue").clone();
        let holds_a_frame = self.frames > 0;
        support::draw_settled(renderer, |renderer| {
            renderer.render_swapchain_image_for_tests(
                &self.kept.0,
                &self.kept.1,
                0,
                1,
                holds_a_frame,
            )
        })
        .expect("the frame renders");
        let damage = renderer
            .last_frame_stats()
            .expect("frame statistics")
            .damage;
        let kept = support::read_texture(&device, &queue, &self.kept.0);
        support::render_drawn(renderer, &self.whole.0, &self.whole.1).expect("the frame renders");
        let whole = support::read_texture(&device, &queue, &self.whole.0);
        self.frames += 1;
        let label = format!("{label}, frame {}", self.frames);
        assert!(
            !holds_a_frame || matches!(damage, FrameDamage::Part(_)),
            "{label}: drew the window whole"
        );
        support::assert_same_bytes(&label, WIDTH, &kept, &whole);
        whole
    }

    fn point(&mut self, x: f32, y: f32) {
        let time = self
            .shell
            .exact_pointer_event_time(Some(i64::from(self.frames) * 17));
        self.shell.set_cursor_at_event_time(x, y, time);
    }

    fn press(&mut self) {
        let time = self
            .shell
            .exact_pointer_event_time(Some(i64::from(self.frames) * 17));
        assert!(
            self.shell.pointer_pressed_at_event_time(time),
            "the press reaches the control"
        );
    }

    fn place(&mut self, y: f32) {
        let state = self.y;
        self.shell.debug_enter_app_context(|| state.set(y));
    }
}

// The rows from `edge` down to where the lens of a held control still draws,
// once the control itself stands a pixel past the edge.
fn rows_below(edge: Edge, pixels: &[u8]) -> &[u8] {
    let row = WIDTH as usize * 4;
    let first = usize::from(edge.row());
    &pixels[first * row..(first + 3) * row]
}

fn check(control: Control, edge: Edge) {
    let Ok((_lock, renderer)) = support::headless_renderer_parts_with_display_format(FORMAT) else {
        eprintln!("skipping: no headless WGPU device");
        return;
    };
    let mut harness = Harness::new(renderer, control, edge);
    let name = format!("{control:?} at the edge of the {edge:?}");
    for _ in 0..2 {
        harness.frame(&format!("{name}: at rest"));
    }
    let y = edge.y() + 40.0 + control.height() * 0.5;
    harness.point(CONTROL_X + 44.0, y);
    harness.press();
    for _ in 0..6 {
        harness.frame(&format!("{name}: held"));
    }
    for step in 1..=3_u8 {
        harness.point(f32::from(step).mul_add(-12.0, CONTROL_X + 44.0), y);
        harness.frame(&format!("{name}: dragged"));
    }

    // The control past the edge, the lens still over it.
    harness.place(-200.0);
    harness.frame(&format!("{name}: far away"));
    let without_lens = harness.frame(&format!("{name}: far away"));
    harness.place(-1.0 - control.height());
    let mut with_lens = harness.frame(&format!("{name}: past the edge"));
    for step in 1..=3_u8 {
        harness.point(f32::from(step).mul_add(12.0, CONTROL_X + 8.0), y);
        with_lens = harness.frame(&format!("{name}: dragged past the edge"));
    }
    assert_ne!(
        rows_below(edge, &with_lens),
        rows_below(edge, &without_lens),
        "{name}: the lens still shows once its control is past the edge"
    );
}

#[test]
fn a_held_toggle_and_a_partial_frame() {
    check(Control::Toggle, Edge::Window);
    check(Control::Toggle, Edge::Container);
}

#[test]
fn a_held_slider_and_a_partial_frame() {
    check(Control::Slider, Edge::Window);
    check(Control::Slider, Edge::Container);
}
