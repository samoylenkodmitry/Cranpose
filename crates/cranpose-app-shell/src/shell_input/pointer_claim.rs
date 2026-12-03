use std::fmt::Debug;

use cranpose_core::{enter_event_handler_scope, run_in_mutable_snapshot};
use cranpose_foundation::{PointerEventKind, PointerId};
use cranpose_render_common::{HitTestTarget, Renderer};
use cranpose_ui::{PointerClaim, PointerClaimKind};
use cranpose_ui_graphics::Point;

use super::Stop;
use crate::{AppShell, PointerEventTime, SurfaceMut};

#[expect(clippy::multiple_inherent_impl, reason = "one file per shell concern")]
impl<R> AppShell<R>
where
    R: Renderer,
    R::Error: Debug,
{
    // Gives a held press that a node claimed during the frame, as a long
    // press does, to that node alone.
    pub(crate) fn apply_pointer_claim(&mut self) {
        let Some(claim) = self.app.app_context.take_pointer_claim() else {
            return;
        };
        self.give_press_to(claim);
    }

    // Out of line: a frame seldom has a claim, so the frame's own code
    // stays small.
    #[inline(never)]
    fn give_press_to(&mut self, claim: PointerClaim) {
        for index in 0..self.surfaces.len() {
            SurfaceMut::new(self, index).give_press_to(claim);
        }
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per shell concern")]
impl<R> SurfaceMut<'_, R>
where
    R: Renderer,
    R::Error: Debug,
{
    // Gives the press described by `claim` to `claim.node` alone:
    // `CancelAll` cancels every target in the hit path (including other
    // handlers on `claim.node`, as long press needs); `KeepClaimant` cancels
    // and exits every other target while leaving `claim.node` active (as a
    // scroller or draggable needs once motion crosses touch slop).
    pub(crate) fn give_press_to(&mut self, claim: PointerClaim) {
        let _event_handler = enter_event_handler_scope();
        if let Err(err) = run_in_mutable_snapshot(|| {
            self.give_press_to_in_snapshot(claim);
        }) {
            log::warn!(target: "cranpose::input", "pointer claim snapshot failed: {err}");
        }
    }

    pub(super) fn apply_pending_pointer_claim(&mut self) {
        let Some(claim) = self.shell.app.app_context.take_pointer_claim() else {
            return;
        };
        self.give_press_to_in_snapshot(claim);
    }

    // Out of line: pointer claims happen only on long press or touch-slop
    // handoff, and inlining into both `give_press_to` and
    // `apply_pending_pointer_claim` duplicates ~2 KB of code.
    #[inline(never)]
    fn give_press_to_in_snapshot(&mut self, claim: PointerClaim) {
        let holds = self
            .surface()
            .hit_path_tracker
            .get_path(claim.pointer)
            .is_some_and(|paths| paths.iter().any(|path| path.contains(&claim.node)));
        if !holds {
            return;
        }
        let event_time = self.shell.app.realtime_pointer_event_time(None);
        let mut targets = self.resolve_gesture_targets(claim.pointer);
        self.surface_mut()
            .hit_path_tracker
            .add_hit_path(claim.pointer, vec![vec![claim.node]]);
        if claim.kind == PointerClaimKind::KeepClaimant {
            targets.retain(|target| target.node_id() != claim.node);
        }
        if targets.is_empty() {
            return;
        }
        let cursor = self.pointer_position(claim.pointer);
        let cancel = self
            .pointer_event(PointerEventKind::Cancel, cursor, cursor, event_time)
            .with_source(self.surface().pointer_source)
            .with_id(claim.pointer);
        self.dispatch_targets(&targets, cancel, Stop::Never);
        if claim.kind == PointerClaimKind::KeepClaimant {
            self.exit_claimed_targets(&targets, claim.pointer, cursor, event_time);
        }
    }

    fn exit_claimed_targets(
        &mut self,
        targets: &[<<R as Renderer>::Scene as cranpose_render_common::RenderScene>::HitTarget],
        pointer: PointerId,
        cursor: Point,
        event_time: PointerEventTime,
    ) {
        if !self.surface().pointer_source.supports_hover() {
            return;
        }
        let (exited_ids, source) = if pointer.is_primary() {
            let source = self.surface().hovered_source;
            let mut exited = Vec::new();
            self.surface_mut().hovered_nodes.retain(|id| {
                let claimed = targets.iter().any(|target| target.node_id() == *id);
                if claimed {
                    exited.push(*id);
                }
                !claimed
            });
            (exited, source)
        } else {
            self.surface_mut()
                .independent_pointers
                .take_claimed_hovered(pointer, |id| {
                    targets.iter().any(|target| target.node_id() == id)
                })
        };
        if exited_ids.is_empty() {
            return;
        }
        let exit = self
            .pointer_event(PointerEventKind::Exit, cursor, cursor, event_time)
            .with_source(source)
            .with_id(pointer);
        for target in targets {
            if exited_ids.contains(&target.node_id()) {
                self.dispatch_targets(std::slice::from_ref(target), exit.clone(), Stop::Never);
            }
        }
    }
}
