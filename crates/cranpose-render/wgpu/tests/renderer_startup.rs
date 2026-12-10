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

use cranpose_render_wgpu::{pipelines_created, pipelines_created_off_frame};
use cranpose_ui_graphics::shader_warm_ups_after;

/// A renderer with no recorded first screen builds no pipeline on the creating
/// thread and queues only the warm-ups explicitly requested so far.
#[test]
fn a_new_renderer_builds_only_the_requested_warm_ups() {
    let _lock = support::lock_gpu_test();
    support::wait_for_background_compiler_idle();
    let (created, created_off_frame, requested) = (
        pipelines_created(),
        pipelines_created_off_frame(),
        shader_warm_ups_after(0).len(),
    );
    let _renderer = support::compiling_renderer(support::device::Pipelines::Background)
        .expect("GPU required for the startup contract");
    assert_eq!(
        pipelines_created(),
        created,
        "creating a renderer must not build pipelines no frame has asked for"
    );
    support::wait_for_background_compiler_idle();
    assert_eq!(
        pipelines_created_off_frame() - created_off_frame,
        requested as u64,
        "an empty setup with no recorded first screen must build only requested warm-ups"
    );
}
