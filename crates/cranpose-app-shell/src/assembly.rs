use std::{cell::RefCell, fmt::Debug, rc::Rc};

use cranpose_core::{Composition, MemoryApplier};
use cranpose_foundation::DEFAULT_ROTARY_SCROLL_FACTOR_DP;
use cranpose_render_common::{RenderScene, Renderer};
use web_time::Instant;

use crate::{
    AppShell, DevOptions, FrameUpdateResult, PAUSABLE_BUDGET, RootId, RootSurface, ShellApp,
    display_scale, fps_monitor, shell_frame, surface::TextInputRoutes,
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
        for surface in &mut shell.surfaces {
            surface.renderer.flush_pending_recorded_shaders();
        }
        shell
    }

    /// Settles non-frame-clock work queued since construction (such as initial
    /// safe-area insets, density or size updates, or semantics) without
    /// draining frame callbacks (`withFrameNanos`), so the first present shows
    /// Frame 0 from the initial composition instead of advancing and
    /// recomposing before the first draw.
    pub fn settle_initial_frame(&mut self) -> FrameUpdateResult {
        if self.needs_initial_settle() {
            let result = self.update_without_frame();
            return FrameUpdateResult {
                visual_changed: true,
                ..result
            };
        }
        for surface in &mut self.surfaces {
            surface.is_dirty = false;
        }
        if let Some(primary) = self.surfaces.first_mut()
            && primary.dpad_navigation
            && primary.focus_check_due
        {
            primary.focus_check_due = false;
            self.primary().keep_focus();
        }
        FrameUpdateResult {
            visual_changed: true,
            ..FrameUpdateResult::default()
        }
    }

    fn needs_initial_settle(&self) -> bool {
        self.app.app_context.enter(|| {
            self.surfaces
                .iter()
                .any(|surface| surface.scene_dirty || surface.inspector.dirty)
                || self.app.has_stale_work_in_context()
                || self.app.composition.should_recompose()
                || self.app.composition.runtime().has_pending_ui()
                || (self.app.semantics_enabled
                    && self.app.app_context.has_pending_semantics_invalidations())
        })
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
        renderer.flush_pending_recorded_shaders();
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
            semantics_changed: false,
            revealed_focus: None,
            layout_requested: true,
            content_moved: false,
            force_layout_pass: true,
            modifiers: None,
            rotary_scroll_factor: DEFAULT_ROTARY_SCROLL_FACTOR_DP,
            #[cfg(all(feature = "clipboard-native", target_os = "linux"))]
            clipboard: crate::system_clipboard::PrimaryClipboard::default(),
            dev_options: DevOptions::default(),
            inspector: None,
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
            routing_scratch: shell_frame::SurfaceRoutingScratch::default(),
            pending_dirty_nodes: Vec::new(),
            pending_lane_nodes: Vec::new(),
            geometry_scene_nodes: cranpose_ui::GeometrySceneNodes::default(),
            rest: shell_frame::RestTrim::empty(),
            refresh_inspector: None,
        }
    }
}
