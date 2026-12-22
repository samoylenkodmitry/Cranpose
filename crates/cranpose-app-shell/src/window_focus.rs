use cranpose_core::{NodeId, enter_event_handler_scope, run_in_mutable_snapshot};
use cranpose_render_common::Renderer;

use crate::{AppShell, RootId};

#[expect(clippy::multiple_inherent_impl, reason = "one file per shell concern")]
impl<R: Renderer> AppShell<R>
where
    R::Error: std::fmt::Debug,
{
    /// Names the surface the platform considers focused, which is where the
    /// soft keyboard belongs. Pointer presses activate their surface on
    /// their own; a platform calls this for focus it grants otherwise.
    ///
    /// Each window keeps its own focus, as each Compose window has its own
    /// focus owner: the window that held focus keeps its focused node, and
    /// `root` takes back the node it held when another window took focus.
    pub fn set_active_root(&mut self, root: RootId) {
        self.app.text_input_routes.borrow_mut().set_active(root);
        let _event_handler = enter_event_handler_scope();
        let _app_context = self.app.app_context.enter_scope();
        let focused = self.app.app_context.active_focus_target();
        let holder = focused.and_then(|node| self.surface_holding(node));
        self.give_back_focus(root, focused, holder);
    }

    // A platform sends keys only to the window it made active, so the window
    // `root` that gets a key while another window holds the focus takes back
    // the node it held, as a window that becomes active does.
    pub(crate) fn take_back_focus_for_key(&mut self, root: RootId) {
        let Some(focused) = self.app.app_context.active_focus_target() else {
            return;
        };
        let holder = self.surface_holding(focused);
        if holder.is_some() && holder == self.surface_index(root) {
            return;
        }
        self.app.text_input_routes.borrow_mut().set_active(root);
        self.give_back_focus(root, Some(focused), holder);
    }

    // Notes the node `holder` holds and gives `root` back the node it held.
    fn give_back_focus(&mut self, root: RootId, focused: Option<NodeId>, holder: Option<usize>) {
        self.note_focus_other_windows_took();
        if let (Some(node), Some(holder)) = (focused, holder) {
            self.surfaces[holder].held_focus = Some(node);
        }
        let Some(active) = self.surface_index(root) else {
            return;
        };
        if holder == Some(active) {
            return;
        }
        let held = self.surfaces[active].held_focus;
        let Some(node) = held.filter(|&node| self.surface_holding(node) == Some(active)) else {
            return;
        };
        match run_in_mutable_snapshot(|| cranpose_ui::request_focus_from_platform(node)) {
            Ok(true) => {
                for index in [Some(active), holder].into_iter().flatten() {
                    self.surfaces[index].is_dirty = true;
                }
            }
            Ok(false) => {}
            Err(error) => log::warn!("the window's focus did not come back: {error}"),
        }
    }

    // Two windows that ask for focus in one composition pass it on before
    // either becomes active, so the window that lost it notes its node here. A
    // handoff waits while one of its windows has no surface yet.
    fn note_focus_other_windows_took(&mut self) {
        cranpose_ui::settle_focus_handoffs(|handoff| {
            let (Some(loser), Some(taker)) = (
                self.surface_holding(handoff.from),
                self.surface_holding(handoff.to),
            ) else {
                return false;
            };
            if loser != taker {
                self.surfaces[loser].held_focus = Some(handoff.from);
            }
            true
        });
    }

    fn surface_holding(&mut self, node: NodeId) -> Option<usize> {
        let primary_root = self.app.composition.root()?;
        let mut applier = self.app.composition.applier_mut();
        let attached = applier.scene_node_attached_to(node, primary_root)?;
        let window_root = cranpose_ui::nearest_window_root(&mut applier, attached);
        drop(applier);
        self.surfaces
            .iter()
            .position(|surface| surface.owns_nodes_under(window_root))
    }
}
