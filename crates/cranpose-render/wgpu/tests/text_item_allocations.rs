// Frames that each show a screen of texts the renderer has not drawn since it
// last dropped its prepared texts, as a list paged a screen a frame: the
// prepared texts of the screens that left pile up until the renderer drops
// them all, every few dozen frames. Those frames reallocate no more times
// than the same frames showing one screen throughout: the renderer keeps the
// room the texts fill again before the next drop. Its own process: it counts
// every allocation of the process.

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
    Box, BoxSpec, Color, Modifier, Point, Text, TextStyle, composable,
    text::{SpanStyle, TextUnit},
};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const WIDTH: u32 = 160;
const HEIGHT: u32 = 120;
const ROW: f32 = 12.0;
// The rows a screen shows.
const SCREEN_ROWS: usize = 10;
// The rows of the list: more than the renderer keeps prepared texts for
// before it drops them all, so that drop comes before the frames page back
// to the first screen.
const ROWS: usize = 640;
// The frames before the counted ones: past the first drop.
const WARM_UP: usize = 64;
// The frames counted: two drops and more.
const COUNTED: usize = 128;

// What the frames show: a screen a frame in turn, or the first screen.
#[derive(Clone, Copy, PartialEq)]
enum Paging {
    ScreenAFrame,
    Still,
}

type Shown = Rc<RefCell<Option<MutableState<usize>>>>;

// The rows of the list, all composed once: a row off the shown screen lies
// past the window's edge, which no frame draws.
#[composable]
fn List(shown: Shown, paging: Paging) {
    let frame = rememberMutableStateOf(|| 0usize);
    *shown.borrow_mut() = Some(frame);
    Box(Modifier::empty(), BoxSpec::default(), move || {
        for row in 0..ROWS {
            Text(
                format!("Row {row:03} quote"),
                Modifier::empty()
                    .offset_with(move || {
                        if row / SCREEN_ROWS == screen(paging, frame.get()) {
                            Point::new(0.0, (row % SCREEN_ROWS) as f32 * ROW)
                        } else {
                            Point::new(4.0 * WIDTH as f32, 0.0)
                        }
                    })
                    .size_points(WIDTH as f32, ROW),
                TextStyle::from_span_style(SpanStyle {
                    color: Some(Color(0.95, 0.92, 0.84, 1.0)),
                    font_size: TextUnit::Sp(9.0),
                    ..Default::default()
                }),
            );
        }
    });
}

// The screen frame `frame` shows.
fn screen(paging: Paging, frame: usize) -> usize {
    match paging {
        Paging::ScreenAFrame => frame % (ROWS / SCREEN_ROWS),
        Paging::Still => 0,
    }
}

fn frame(shell: &mut AppShell<WgpuRenderer>, shown: &Shown, index: usize) {
    let state = (*shown.borrow()).expect("the list is composed");
    shell.debug_enter_app_context(|| state.set(index));
    shell.update();
    shell
        .renderer()
        .capture_frame(WIDTH, HEIGHT)
        .expect("the frame draws");
}

// The reallocations of the `COUNTED` frames after `WARM_UP`; `None` without a
// renderer.
fn counted_reallocations(paging: Paging) -> Option<usize> {
    let (_lock, renderer) = match support::headless_renderer_parts() {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("skipping the text item allocations: {err}");
            return None;
        }
    };
    let shown: Shown = Rc::new(RefCell::new(None));
    let mut shell = AppShell::new(renderer, location_key(file!(), line!(), column!()), {
        let shown = Rc::clone(&shown);
        move || List(Rc::clone(&shown), paging)
    });
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.set_buffer_size(WIDTH, HEIGHT);
    for index in 0..WARM_UP {
        frame(&mut shell, &shown, index);
    }
    support::wait_for_background_compiler_idle();
    let region = Region::new(GLOBAL);
    for index in WARM_UP..WARM_UP + COUNTED {
        frame(&mut shell, &shown, index);
    }
    Some(region.change().reallocations)
}

fn paged_frames_reallocate_as_still_ones() {
    let (Some(paged), Some(still)) = (
        counted_reallocations(Paging::ScreenAFrame),
        counted_reallocations(Paging::Still),
    ) else {
        return;
    };
    eprintln!(
        "{COUNTED} frames reallocate {paged} times paged a screen a frame, {still} times still"
    );
    assert!(
        paged <= still,
        "{COUNTED} frames reallocate {paged} times paged a screen a frame and {still} times on one screen"
    );
}

main_thread_test!(paged_frames_reallocate_as_still_ones);
