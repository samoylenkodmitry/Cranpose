use std::{cell::RefCell, fmt::Debug, rc::Rc};

use cranpose_core::{Composition, MemoryApplier};
use cranpose_foundation::DEFAULT_ROTARY_SCROLL_FACTOR_DP;
use cranpose_render_common::{RenderScene, Renderer};
use web_time::Instant;

use crate::{
    AppShell, DevOptions, PAUSABLE_BUDGET, RootId, RootSurface, ShellApp, display_scale,
    fps_monitor, shell_frame, surface, surface::TextInputRoutes,
};

#[expect(clippy::multiple_inherent_impl, reason = "one file per shell concern")]
impl<R> AppShell<R>
where
    R: Renderer,
    R::Error: Debug,
{
    #[inline(never)]
    pub(crate) fn new_with_context(
        renderer: R,
        root_key: cranpose_core::Key,
        build: Box<dyn FnMut()>,
        buffer_size: (u32, u32),
        viewport: (f32, f32),
        scale: display_scale::InitialScale,
    ) -> Self {
        let mut shell = Self::assemble(renderer, root_key, build, buffer_size, viewport, scale);
        shell.run_initial_frame();
        shell
    }

    // Out of line: the values the shell is built from take kilobytes of the
    // stack, which would stay under the layout of the first frame. A device's
    // main task stack has no room for them there.
    #[inline(never)]
    fn assemble(
        mut renderer: R,
        root_key: cranpose_core::Key,
        mut build: Box<dyn FnMut()>,
        buffer_size: (u32, u32),
        viewport: (f32, f32),
        scale: display_scale::InitialScale,
    ) -> Self {
        let display_scale::ShellInitContext {
            runtime,
            app_context,
            density,
        } = display_scale::ShellInitContext::new(scale);
        renderer.set_root_scale(density);
        let mut composition = Composition::with_runtime(MemoryApplier::new(), runtime.runtime());
        composition.set_pausable_budget(Some(PAUSABLE_BUDGET));
        renderer.attach_app_context_services(&app_context);
        app_context.enter(|| {
            if let Err(err) = composition.render_stable(root_key, &mut *build) {
                log::error!("initial render failed: {err}");
            }
        });
        renderer.scene_mut().clear();
        let app = ShellApp {
            app_context,
            runtime,
            composition,
            content: build,
            start_time: Instant::now(),
            last_frame_time_nanos: 0,
            semantics_enabled: false,
            semantics_snapshot_revision: 0,
            revealed_focus: None,
            layout_requested: true,
            content_moved: false,
            force_layout_pass: true,
            modifiers: None,
            rotary_scroll_factor: DEFAULT_ROTARY_SCROLL_FACTOR_DP,
            #[cfg(all(feature = "clipboard-native", target_os = "linux"))]
            clipboard: arboard::Clipboard::new().ok(),
            dev_options: DevOptions::default(),
            inspector_projector: None,
            fps_monitor: fps_monitor::FpsMonitor::new(),
            text_input_routes: Rc::new(RefCell::new(TextInputRoutes::default())),
            text_input_router_installed: false,
            window_roots_seen: None,
            left_nodes: Vec::new(),
            #[cfg(feature = "installed-fonts")]
            installed_fonts: 0,
        };
        Self {
            app,
            surfaces: vec![RootSurface::new(
                RootId::Primary,
                renderer,
                buffer_size,
                viewport,
            )],
            routing_scratch: surface::SurfaceRoutingScratch::default(),
            pending_dirty_nodes: Vec::new(),
            pending_lane_nodes: Vec::new(),
            geometry_scene_nodes: cranpose_ui::GeometrySceneNodes::default(),
            rest: shell_frame::RestTrim::empty(),
        }
    }
}
