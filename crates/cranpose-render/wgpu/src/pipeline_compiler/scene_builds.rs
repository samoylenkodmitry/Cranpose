// When the pipelines of a scene's surfaces are built.

use std::cell::Cell;

use super::PipelineCompiler;
use crate::frame_packet::SceneMotion;

// The first frame of the demo's 3D tab links seven programs: 380 ms of the GPU
// process on a Huawei Mate 20 X whose browser kept none of them. That GPU
// process links one program at a time, so a frame that starts them all holds
// every frame behind it, and the page shows nothing of the new tab meanwhile.
// There a scene's pipelines are built one by one after the first whole frame
// of the page. Elsewhere the builds run beside the page, so the frame that
// needs them starts them all.
pub(crate) struct SceneBuilds {
    compiler: PipelineCompiler,
    // Whether this frame drew a scene without one of its pipelines, and
    // whether the frame before did.
    left_out: Cell<[bool; 2]>,
}

impl SceneBuilds {
    #[cfg_attr(
        not(target_arch = "wasm32"),
        expect(unused_variables, reason = "native builds compile on threads")
    )]
    pub(crate) fn new(
        compiler: &PipelineCompiler,
        backend: wgpu::Backend,
        device: &wgpu::Device,
    ) -> Self {
        let compiler = compiler.clone();
        #[cfg(target_arch = "wasm32")]
        let compiler = if backend == wgpu::Backend::Gl && !device.has_parallel_shader_compile() {
            PipelineCompiler {
                builds: super::WebBuilds::PacedInBackground,
                ..compiler
            }
        } else {
            compiler
        };
        Self {
            compiler,
            left_out: Cell::default(),
        }
    }

    pub(crate) fn compiler(&self) -> &PipelineCompiler {
        &self.compiler
    }

    pub(crate) fn note_left_out(&self) {
        let [_, before] = self.left_out.get();
        self.left_out.set([true, before]);
    }

    // Ends a frame: how the scene moved, for the paced builds. A scene that
    // waits for its pipelines has no picture that a build could hold, however
    // much it moves. Its first frame shows what else is on the screen before
    // any build starts.
    pub(crate) fn end_frame(&self, scene_motion: SceneMotion) -> SceneMotion {
        let [now, before] = self.left_out.get();
        self.left_out.set([false, now]);
        if now && before && self.compiler.is_active() {
            SceneMotion::Still
        } else {
            scene_motion
        }
    }
}
