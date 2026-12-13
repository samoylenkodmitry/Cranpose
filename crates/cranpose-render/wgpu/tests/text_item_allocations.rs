// A list of texts scrolled a screen a frame draws texts it never drew before
// in every frame: the prepared texts of the ones that left pile up until the
// renderer drops them all, which it does every few dozen frames. Once the
// first drop has passed, the frames reallocate nothing: the renderer keeps
// the room the texts fill again before the next drop. Its own process: it
// counts every allocation of the process.

#![allow(clippy::print_stderr, reason = "the test prints what it measured")]

#[macro_use]
#[path = "support/own_process.rs"]
mod own_process;
own_process_modules!();
#[macro_use]
#[path = "../../../coroflow/tests/support/main_thread_test.rs"]
mod main_thread_test;

use std::{alloc::System, cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_ui::{
    Box, BoxSpec, Color, Column, ColumnSpec, GraphicsLayer, Modifier, Text, TextStyle, composable,
    text::{SpanStyle, TextUnit},
};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const WIDTH: u32 = 160;
const HEIGHT: u32 = 120;
const ROW: f32 = 12.0;
// The rows a screen shows, which a frame scrolls by.
const SCREEN_ROWS: usize = 10;
// The rows of the list: more than the renderer keeps prepared texts for
// before it drops them all, so that drop comes before a lap of the list.
const ROWS: usize = 640;
// The frames before the counted ones: past the first drop.
const WARM_UP: usize = 64;
// The frames counted: two drops and more.
const COUNTED: usize = 128;

type Scroll = Rc<RefCell<Option<MutableState<usize>>>>;

#[composable]
fn List(scroll: Scroll) {
    let frame = rememberMutableStateOf(|| 0usize);
    *scroll.borrow_mut() = Some(frame);
    Box(
        Modifier::empty()
            .size_points(WIDTH as f32, HEIGHT as f32)
            .clip_to_bounds(),
        BoxSpec::default(),
        move || {
            Column(
                Modifier::empty().graphics_layer(move || GraphicsLayer {
                    translation_y: -(((frame.get() * SCREEN_ROWS) % ROWS) as f32 * ROW),
                    ..GraphicsLayer::default()
                }),
                ColumnSpec::default(),
                || {
                    for row in 0..ROWS {
                        Text(
                            format!("Row {row:03} quote"),
                            Modifier::empty().size_points(WIDTH as f32, ROW),
                            TextStyle::from_span_style(SpanStyle {
                                color: Some(Color(0.95, 0.92, 0.84, 1.0)),
                                font_size: TextUnit::Sp(9.0),
                                ..Default::default()
                            }),
                        );
                    }
                },
            );
        },
    );
}

fn frame(shell: &mut AppShell<WgpuRenderer>, scroll: &Scroll, index: usize) {
    let state = (*scroll.borrow()).expect("the list is composed");
    shell.debug_enter_app_context(|| state.set(index));
    shell.update();
    shell
        .renderer()
        .capture_frame(WIDTH, HEIGHT)
        .expect("the frame draws");
}

fn scrolled_frames_reallocate_nothing() {
    let (_lock, renderer) = match support::headless_renderer_parts() {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("skipping the text item allocations: {err}");
            return;
        }
    };
    let scroll: Scroll = Rc::new(RefCell::new(None));
    let mut shell = AppShell::new(renderer, location_key(file!(), line!(), column!()), {
        let scroll = Rc::clone(&scroll);
        move || List(Rc::clone(&scroll))
    });
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.set_buffer_size(WIDTH, HEIGHT);
    for index in 0..WARM_UP {
        frame(&mut shell, &scroll, index);
    }
    support::wait_for_background_compiler_idle();
    let region = Region::new(GLOBAL);
    for index in WARM_UP..WARM_UP + COUNTED {
        frame(&mut shell, &scroll, index);
    }
    let change = region.change();
    eprintln!(
        "{COUNTED} scrolled frames: {} reallocations, {} allocations",
        change.reallocations, change.allocations
    );
    assert_eq!(
        change.reallocations, 0,
        "{COUNTED} frames that scroll a screen of new texts each reallocate"
    );
}

main_thread_test!(scrolled_frames_reallocate_nothing);
