use cranpose_core::{NodeId, run_in_mutable_snapshot};
use cranpose_render_common::Renderer;

use crate::AppShell;

#[expect(clippy::multiple_inherent_impl, reason = "one file per shell concern")]
impl<R: Renderer> AppShell<R>
where
    R::Error: std::fmt::Debug,
{
    pub(crate) fn update_modal_focus(&mut self) {
        // The search for the top modal visits every placed node, so it runs
        // only while a modal is counted. A menu without one searches nothing.
        let context = &self.app.app_context;
        let count_modals = self.app.semantics_enabled
            || context.dismissable_popup_open()
            || cranpose_ui::modal::has_open_modal()
            || self
                .surfaces
                .iter()
                .any(|surface| !surface.modal_focus.is_empty());
        let modal_may_be_live =
            context.modal_node_may_be_live(&self.app.composition.applier_handle(), count_modals);
        if !count_modals {
            return;
        }
        self.refocus_modal_surfaces(modal_may_be_live);
    }

    /// Moves focus into the top modal of each surface whose top modal
    /// changed, or back to the control that opened it. Nothing has focus when
    /// no control had it or the control is gone. Out of line, as most frames
    /// have no modal.
    #[inline(never)]
    fn refocus_modal_surfaces(&mut self, modal_may_be_live: bool) {
        for surface in &mut self.surfaces {
            let modal = if modal_may_be_live {
                surface.top_modal(&mut self.app)
            } else {
                None
            };
            if modal == surface.modal_focus.last().map(|entry| entry.0) {
                continue;
            }
            let current = self.app.app_context.active_focus_target();
            let order = surface
                .layout_tree_in_context(&mut self.app)
                .map_or_default(cranpose_ui::collect_focus_order);
            let in_order = |node: &NodeId| order.iter().any(|entry| entry.node_id == *node);
            let opener = current.or_else(|| surface.reader_press.take());
            let target = match modal_change(&mut surface.modal_focus, modal, opener) {
                ModalChange::Opened => current
                    .filter(in_order)
                    .or_else(|| {
                        order
                            .iter()
                            .find(|entry| Some(entry.node_id) != modal)
                            .map(|entry| entry.node_id)
                    })
                    .or_else(|| order.first().map(|entry| entry.node_id)),
                // Focus on any other control would scroll the content to it.
                ModalChange::Closed { opener } => opener.filter(in_order),
            };
            if let Some(target) = target {
                let _ =
                    run_in_mutable_snapshot(|| cranpose_ui::request_focus_from_platform(target));
            } else {
                let _ = run_in_mutable_snapshot(|| cranpose_ui::FocusManager.clear_focus());
            }
        }
    }
}

enum ModalChange {
    Opened,
    // `opener` had focus when the modal opened, or a screen reader pressed it.
    Closed { opener: Option<NodeId> },
}

fn modal_change(
    history: &mut Vec<(NodeId, Option<NodeId>)>,
    modal: Option<NodeId>,
    opener: Option<NodeId>,
) -> ModalChange {
    let Some(modal) = modal else {
        let opener = history.first().and_then(|entry| entry.1);
        history.clear();
        return ModalChange::Closed { opener };
    };
    if let Some(index) = history.iter().position(|entry| entry.0 == modal) {
        let opener = history.get(index + 1).and_then(|entry| entry.1);
        history.truncate(index + 1);
        ModalChange::Closed { opener }
    } else {
        history.push((modal, opener));
        ModalChange::Opened
    }
}
