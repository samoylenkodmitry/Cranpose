use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_render_wgpu::WgpuRenderer;
use web_time::Instant;

use super::reader_tree::ReaderTree;

// A phone's screen with accessibility on, the state `P` of its page and what
// a service holds of it.
pub(crate) struct ReaderPage<P> {
    pub(crate) shell: AppShell<WgpuRenderer>,
    pub(crate) page: P,
    pub(crate) tree: ReaderTree,
    pub(crate) now: Instant,
}

impl<P> ReaderPage<P> {
    // Shows `content`, which leaves its state where `composed` takes it.
    pub(crate) fn shown(content: fn(), composed: impl FnOnce() -> Option<P>) -> Self {
        let mut shell = AppShell::new(
            WgpuRenderer::new(&[]),
            location_key(file!(), line!(), column!()),
            content,
        );
        shell.set_buffer_size(320, 900);
        shell.set_viewport(320.0, 900.0);
        shell.set_semantics_enabled(true);
        shell.update();
        Self {
            shell,
            page: composed().expect("the page composed"),
            tree: ReaderTree::new(),
            now: Instant::now(),
        }
    }
}
