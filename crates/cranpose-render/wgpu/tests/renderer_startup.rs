#[macro_use]
#[path = "support/own_process.rs"]
mod own_process;
own_process_modules!();

use cranpose_render_wgpu::{pipelines_created, pipelines_created_off_frame};
use cranpose_ui_graphics::shader_warm_ups_after;

// A renderer builds no pipeline on the creating thread. With no record its
// first screen is unknown: its compiler builds the warm-ups requested so far,
// each once, the stand-ins (shape and instant triangles without depth), the
// horizontal text on whole pixels and the flat solid rect, which every screen
// draws. A target whose every frame goes through the output conversion, as an
// sRGB one's does, gets that conversion too. Its first frame queues what else
// its scene draws with.
#[test]
fn a_new_renderer_builds_only_the_requested_warm_ups() {
    let _lock = support::lock_gpu_test();
    for (format, conversion) in [
        (wgpu::TextureFormat::Bgra8Unorm, 0),
        (wgpu::TextureFormat::Bgra8UnormSrgb, 1),
    ] {
        support::wait_for_background_compiler_idle();
        let (created, created_off_frame, requested) = (
            pipelines_created(),
            pipelines_created_off_frame(),
            shader_warm_ups_after(0).len(),
        );
        let renderer = support::headless_renderer_compiling_in_background_for_beside_locked(format)
            .expect("GPU required for the startup contract");
        assert_eq!(
            pipelines_created(),
            created,
            "{format:?}: creating a renderer must not build pipelines no frame has asked for"
        );
        support::wait_for_background_compiler_idle();
        assert_eq!(
            pipelines_created_off_frame() - created_off_frame,
            requested as u64 + 4 + conversion,
            "{format:?}: a launch with no record must build the requested warm-ups, the \
             stand-ins, the text, the rect and the conversion that every frame of its target needs"
        );
        drop(renderer);
    }
}
