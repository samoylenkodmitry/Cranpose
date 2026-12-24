use std::{cell::RefCell, rc::Rc};

use cranpose_core::{Composition, MemoryApplier, NodeId};
use cranpose_foundation::Modifiers;
use cranpose_runtime_std::StdRuntime;
use cranpose_ui::{AppContext, process_semantics_invalidations};
use web_time::Instant;

use crate::{
    DevOptions, fps_monitor, inspector,
    surface::{TextInputRouter, TextInputRoutes},
};

// What the surfaces of a shell share: the composition, its runtime and the
// state that a frame hands to the next.
pub(crate) struct ShellApp {
    pub(crate) app_context: Rc<AppContext>,
    pub(crate) runtime: StdRuntime,
    pub(crate) composition: Composition<MemoryApplier>,
    pub(crate) content: Box<dyn FnMut()>,
    pub(crate) start_time: Instant,
    pub(crate) last_frame_time_nanos: u64,
    pub(crate) semantics_enabled: bool,
    pub(crate) semantics_snapshot_revision: u64,
    // Whether a composition changed the tree, or a node queued its semantics,
    // since a bridge without a semantics tree last looked.
    pub(crate) semantics_changed: bool,
    pub(crate) revealed_focus: Option<NodeId>,
    pub(crate) layout_requested: bool,
    pub(crate) content_moved: bool,
    pub(crate) force_layout_pass: bool,
    pub(crate) modifiers: Option<Modifiers>,
    pub(crate) rotary_scroll_factor: f32,
    #[cfg(all(feature = "clipboard-native", target_os = "linux"))]
    pub(crate) clipboard: Option<arboard::Clipboard>,
    pub(crate) dev_options: DevOptions,
    pub(crate) inspector_projector: Option<inspector::InspectorProjector>,
    pub(crate) fps_monitor: fps_monitor::FpsMonitor,
    pub(crate) text_input_routes: Rc<RefCell<TextInputRoutes>>,
    pub(crate) text_input_router_installed: bool,
    pub(crate) window_roots_seen: Option<u64>,
    // Room for the nodes whose records the scenes dropped in a frame.
    pub(crate) left_nodes: Vec<NodeId>,
    /// The installed-font generation the renderers last took in.
    #[cfg(feature = "installed-fonts")]
    pub(crate) installed_fonts: usize,
}

impl ShellApp {
    pub(crate) fn flush_semantics_invalidations(&mut self) {
        if self.app_context.has_pending_semantics_invalidations() {
            self.bubble_semantics_invalidations();
        }
    }

    /// Marks the semantics of the queued nodes and their ancestors dirty.
    /// Out of line, as a frame seldom has any.
    #[inline(never)]
    fn bubble_semantics_invalidations(&mut self) {
        self.semantics_changed = true;
        let mut applier = self.composition.applier_mut();
        process_semantics_invalidations(|node_id| {
            cranpose_core::bubble_semantics_dirty(&mut *applier, node_id);
        });
    }

    pub(crate) fn request_layout_pass(&mut self) {
        self.layout_requested = true;
    }

    pub(crate) fn request_forced_layout_pass(&mut self) {
        self.layout_requested = true;
        self.force_layout_pass = true;
    }

    pub(crate) fn composition_tree_needs_layout(&mut self) -> bool {
        let Some(root) = self.composition.root() else {
            return true;
        };
        let mut applier = self.composition.applier_mut();
        cranpose_ui::tree_needs_layout(&mut *applier, root).unwrap_or_else(|err| {
            log::warn!("Cannot check layout dirty status for root #{root}: {err}");
            true
        })
    }

    pub(crate) fn has_stale_work_in_context(&self) -> bool {
        self.layout_requested || self.app_context.has_stale_work()
    }

    pub(crate) fn wants_frame_in_context(&self) -> bool {
        self.layout_requested
            || self.app_context.has_pending_frame_work()
            || self.composition.should_render()
    }

    pub(crate) fn needs_ui_update_in_context(&self, surfaces_dirty: bool) -> bool {
        surfaces_dirty
            || self.has_stale_work_in_context()
            || self.composition.runtime().has_pending_ui()
            || self.app_context.has_pending_semantics_invalidations()
            || self.composition.should_render()
    }

    pub(crate) fn next_event_time(&self) -> Option<Instant> {
        let blink = self.app_context.enter(cranpose_ui::next_cursor_blink_time);
        match (blink, cranpose_core::concurrency::next_alarm_deadline()) {
            (Some(blink), Some(alarm)) => Some(blink.min(alarm)),
            (blink, alarm) => blink.or(alarm),
        }
    }

    pub(crate) fn frame_time_nanos_at(&self, now: Instant) -> u64 {
        now.checked_duration_since(self.start_time)
            .unwrap_or_default()
            .as_nanos()
            .min(u128::from(u64::MAX)) as u64
    }

    pub(crate) fn install_text_input_router(&mut self) {
        if self.text_input_router_installed {
            return;
        }
        let router = Rc::new(TextInputRouter {
            routes: Rc::clone(&self.text_input_routes),
        });
        self.app_context
            .enter(|| cranpose_ui::text_input_session::set_platform_text_input_handler(router));
        self.text_input_router_installed = true;
    }
}
