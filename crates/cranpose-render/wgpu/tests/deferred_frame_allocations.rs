// Frames drawn without waiting for the GPU, which the renderer defers while
// the GPU runs behind and which are drawn again at once: a deferred attempt
// builds nothing and calls the allocator not once, so a drawn frame
// allocates as many times however often it was deferred. Its own process:
// it counts every allocation of the process.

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

use std::alloc::System;

use cranpose_render_common::Renderer;
use cranpose_render_wgpu::{CancelReason, PresentOutcome};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};
use support::heavy_page::{self, SIZE};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

// The frames before the counted ones: the GPU falls behind within them, and
// the renderer's pools reach their steady size.
const WARM_UP: usize = 48;
const COUNTED: usize = 64;

// The allocator calls of the counted frames' attempts, apart for the
// attempts the renderer deferred and for the drawn ones.
#[derive(Default)]
struct Counted {
    deferred: usize,
    deferred_calls: usize,
    drawn_calls: usize,
}

// Draws frame `index` of the heavy page into `target`, again at once each
// time the renderer defers it, until it is drawn; counts each attempt's
// allocator calls into `counted`.
fn draw(
    renderer: &mut support::LockedRenderer,
    target: &(wgpu::Texture, wgpu::TextureView),
    index: usize,
    counted: &mut Counted,
) {
    renderer.scene_mut().describe(&heavy_page::page(index));
    loop {
        let region = Region::new(GLOBAL);
        let (outcome, _) = renderer
            .draw_unpaced(&target.0, &target.1)
            .expect("frame renders or defers");
        let change = region.change();
        let calls = change.allocations + change.reallocations;
        match outcome {
            PresentOutcome::Presented => {
                counted.drawn_calls += calls;
                break;
            }
            PresentOutcome::Cancelled(CancelReason::UploadsBehind) => {
                counted.deferred += 1;
                counted.deferred_calls += calls;
            }
            other => panic!("an unpaced frame ended {other:?}"),
        }
    }
}

fn a_deferred_frame_allocates_nothing() {
    let mut renderer = match support::headless_renderer() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping the deferred frame allocations: {err}");
            return;
        }
    };
    let device = renderer.try_device().expect("device").clone();
    let target = support::render_target(
        &device,
        SIZE,
        SIZE,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let mut warm_up = Counted::default();
    for index in 0..WARM_UP {
        draw(&mut renderer, &target, index, &mut warm_up);
    }
    let mut counted = Counted::default();
    for index in WARM_UP..WARM_UP + COUNTED {
        draw(&mut renderer, &target, index, &mut counted);
    }
    drop(renderer);
    eprintln!(
        "{COUNTED} drawn frames: {} allocator calls; {} deferred attempts: {} calls",
        counted.drawn_calls, counted.deferred, counted.deferred_calls
    );
    if counted.deferred == 0 {
        eprintln!("skipping the deferred frame allocations: the GPU kept up");
        return;
    }
    assert_eq!(
        counted.deferred_calls, 0,
        "{} deferred attempts of {COUNTED} frames called the allocator",
        counted.deferred
    );
}

main_thread_test!(a_deferred_frame_allocates_nothing);
