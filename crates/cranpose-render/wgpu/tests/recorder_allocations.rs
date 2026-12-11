// Gradient shadows of long colour lists that change every frame after a
// burst of plain shadows draw with the recorders they grew: from their
// second frame on, while the scenes give back the burst's room and after,
// their frames allocate fewer times more than the same frames after no burst
// than one frame that grows the gradients' recorders again would, one time
// for each. Its own process: it counts every allocation of the process.

#![allow(
    clippy::print_stderr,
    reason = "the test support prints what a test measured"
)]

#[path = "../src/record_columns.rs"]
#[allow(dead_code, reason = "this binary reads a part of the module")]
mod record_columns;
#[path = "../src/test_support.rs"]
#[allow(dead_code, reason = "this binary reads a part of the module")]
mod shared_test_support;
#[allow(
    dead_code,
    unused_imports,
    reason = "this binary reads a part of the module"
)]
mod support;
#[macro_use]
#[path = "../../../coroflow/tests/support/main_thread_test.rs"]
mod main_thread_test;

use std::{alloc::System, cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_ui::{
    Box, BoxSpec, Brush, Color, Column, ColumnSpec, LayerShape, Modifier, RoundedCornerShape, Row,
    RowSpec, composable,
};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const WIDTH: u32 = 160;
const HEIGHT: u32 = 120;
const COLUMNS: usize = 40;
// The plain shadows of the burst.
const BURST: usize = 400;
// The gradient shadows after it, each of `STOPS` colours.
const GRADIENTS: usize = 6;
const STOPS: usize = 1_024;
// The frames of the gradient shadows counted from their second on, past the
// frames after which the scenes give back a burst's room.
const COUNTED: usize = 32;

// What the page shows: its shadows and the frame that tints them.
#[derive(Clone, Copy, PartialEq)]
struct Shown {
    shadows: usize,
    gradient: bool,
    step: usize,
}

type Page = Rc<RefCell<Option<MutableState<Shown>>>>;

// A tile casting a blurred shadow, painted by a gradient of `STOPS`
// colours that `step` shifts when `gradient`.
#[composable]
fn Tile(index: usize, gradient: bool, step: usize) {
    let shade = ((index + step) % 7) as f32 / 7.0;
    Box(
        Modifier::empty()
            .size_points(4.0, 4.0)
            .drop_shadow(
                LayerShape::Rounded(RoundedCornerShape::uniform(1.0)),
                move |shadow| {
                    shadow.radius = 2.0;
                    shadow.color = Color(0.0, 0.0, 0.0, 0.5);
                    if gradient {
                        shadow.brush = Some(Brush::linear_gradient(
                            (0..STOPS)
                                .map(|stop| Color(shade, stop as f32 / STOPS as f32, 0.0, 0.5))
                                .collect(),
                        ));
                    }
                },
            )
            .background(Color(shade, 1.0 - shade, 0.5, 1.0)),
        BoxSpec::default(),
        || {},
    );
}

#[composable]
fn Tiles(page: Page, first: Shown) {
    let shown = rememberMutableStateOf(|| first);
    *page.borrow_mut() = Some(shown);
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        let Shown {
            shadows,
            gradient,
            step,
        } = shown.get();
        for row in 0..shadows.div_ceil(COLUMNS) {
            Row(Modifier::empty(), RowSpec::default(), move || {
                for column in 0..COLUMNS.min(shadows - row * COLUMNS) {
                    Tile(row * COLUMNS + column, gradient, step);
                }
            });
        }
    });
}

fn frame(shell: &mut AppShell<WgpuRenderer>, page: &Page, shown: Shown) {
    let state = (*page.borrow()).expect("the tiles are composed");
    shell.debug_enter_app_context(|| state.set(shown));
    shell.update();
    shell
        .renderer()
        .capture_frame(WIDTH, HEIGHT)
        .expect("the frame draws");
}

// The allocations of `COUNTED` frames of the gradient shadows after their
// first, which a frame of the burst comes before when `burst`; `None`
// without a renderer. Both runs count the same frames of the gradients,
// from their second on: the second frame makes the surfaces that the frames
// after it draw over in turn, in both runs.
fn counted_allocations(burst: bool) -> Option<usize> {
    let (_lock, renderer) = match support::headless_renderer_parts() {
        Ok(parts) => parts,
        Err(err) => {
            eprintln!("skipping the recorder allocations: {err}");
            return None;
        }
    };
    let gradients = |step| Shown {
        shadows: GRADIENTS,
        gradient: true,
        step,
    };
    let first = if burst {
        Shown {
            shadows: BURST,
            gradient: false,
            step: 0,
        }
    } else {
        gradients(0)
    };
    let page: Page = Rc::new(RefCell::new(None));
    let mut shell = AppShell::new(renderer, location_key(file!(), line!(), column!()), {
        let page = Rc::clone(&page);
        move || Tiles(Rc::clone(&page), first)
    });
    shell.set_viewport(WIDTH as f32, HEIGHT as f32);
    shell.set_buffer_size(WIDTH, HEIGHT);
    frame(&mut shell, &page, first);
    if burst {
        frame(&mut shell, &page, gradients(0));
    }
    support::wait_for_background_compiler_idle();
    let region = Region::new(GLOBAL);
    for step in 1..=COUNTED {
        frame(&mut shell, &page, gradients(step));
    }
    Some(region.change().allocations)
}

fn a_burst_leaves_the_gradients_their_recorders() {
    let (Some(after_burst), Some(alone)) = (counted_allocations(true), counted_allocations(false))
    else {
        return;
    };
    assert!(
        after_burst < alone + GRADIENTS,
        "{COUNTED} frames of {GRADIENTS} gradient shadows allocate {after_burst} times after a burst \
         of {BURST} plain shadows and {alone} times after none"
    );
    eprintln!("recorder allocations: {after_burst} after a burst, {alone} after none");
}

main_thread_test!(a_burst_leaves_the_gradients_their_recorders);
