// The checks of a layer's color filter on text, run through the wgpu
// renderer.

use std::{rc::Rc, sync::MutexGuard};

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_render_common::Renderer;
use cranpose_render_wgpu::WgpuRenderer;

use crate::support;

#[path = "../../common/tests/support/filtered_word.rs"]
mod filtered_word;
#[path = "../../common/tests/support/painted_subtree.rs"]
mod painted_subtree;

use filtered_word::{FilteredFrames, HEIGHT, WIDTH};

struct WgpuFrames {
    shell: AppShell<WgpuRenderer>,
    _context: Rc<cranpose_ui::AppContext>,
    _lock: MutexGuard<'static, ()>,
}

impl WgpuFrames {
    fn drawn_by(
        parts: Result<(MutexGuard<'static, ()>, WgpuRenderer), String>,
        content: impl FnMut() + 'static,
    ) -> Self {
        let (lock, mut renderer) = parts.expect("text renderer");
        let context = cranpose_ui::AppContext::new();
        renderer.attach_app_context_services(&context);
        let shell = AppShell::new_with_size(
            renderer,
            location_key(file!(), line!(), column!()),
            content,
            (WIDTH, HEIGHT),
            (WIDTH as f32, HEIGHT as f32),
        );
        Self {
            shell,
            _context: context,
            _lock: lock,
        }
    }
}

impl FilteredFrames for WgpuFrames {
    fn compose(content: impl FnMut() + 'static) -> Self {
        Self::drawn_by(support::headless_renderer_parts(), content)
    }

    fn rgba(&mut self) -> Vec<u8> {
        self.shell.update();
        self.shell.update();
        let frame = self
            .shell
            .renderer()
            .capture_frame(WIDTH, HEIGHT)
            .expect("text frame");
        frame.pixels
    }
}

// The frames of a device without storage buffers, as WebGL is: the shape shader
// reads its placements from another table there.
struct UniformFrames(WgpuFrames);

impl FilteredFrames for UniformFrames {
    fn compose(content: impl FnMut() + 'static) -> Self {
        Self(WgpuFrames::drawn_by(
            support::headless_renderer_parts_without_storage(),
            content,
        ))
    }

    fn rgba(&mut self) -> Vec<u8> {
        self.0.rgba()
    }
}

#[test]
fn a_layer_color_filter_reaches_text_that_has_its_own_color() {
    filtered_word::reaches_text_that_has_its_own_color::<WgpuFrames>();
}

#[test]
fn a_layer_color_filter_reaches_stroked_text_that_has_its_own_color() {
    filtered_word::reaches_stroked_text_that_has_its_own_color::<WgpuFrames>();
}

#[test]
fn a_parent_layer_color_filter_reaches_text_that_has_its_own_color() {
    filtered_word::a_parent_filter_reaches_text_that_has_its_own_color::<WgpuFrames>();
}

#[test]
fn a_changed_layer_color_filter_repaints_the_color_of_a_span() {
    filtered_word::repaints_the_color_of_a_span::<WgpuFrames>();
}

#[test]
fn a_layers_paint_falls_on_all_it_draws() {
    painted_subtree::a_layers_paint_falls_on_all_it_draws::<WgpuFrames>();
    painted_subtree::a_layers_paint_falls_on_all_it_draws::<UniformFrames>();
}

#[test]
fn the_filter_of_a_child_layer_comes_before_its_parents() {
    painted_subtree::the_filter_of_a_child_comes_first::<WgpuFrames>();
}
