use std::rc::Rc;

use cranpose_app_shell::{AppShell, DisplayScale, default_root_key};
use cranpose_render_wgpu::WgpuRenderer;

use crate::native_window::{NativeWindowRegistry, with_native_window_registry};

// The shell of an app shown in a window: a desktop window or an embedding
// host's view. It registers the windows it opens in `registry` and copies and
// pastes through the system clipboard. Semantics stay off until an
// accessibility reader or test driver asks for them.
pub(crate) fn window_shell(
    renderer: WgpuRenderer,
    registry: &Rc<NativeWindowRegistry>,
    content: impl FnMut() + 'static,
    buffer_size: (u32, u32),
    viewport: (f32, f32),
    scale: DisplayScale,
) -> AppShell<WgpuRenderer> {
    let shell = with_native_window_registry(registry, || {
        AppShell::new_with_display_scale(
            renderer,
            default_root_key(),
            content,
            buffer_size,
            viewport,
            scale,
        )
    });
    shell.use_system_clipboard();
    crate::paste_observers::connect(shell.app_context());
    shell
}

#[cfg(test)]
#[path = "tests/window_shell_semantics.rs"]
mod tests;
