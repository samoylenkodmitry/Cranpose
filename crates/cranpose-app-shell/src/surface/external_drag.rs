use std::fmt::Debug;

use cranpose_core::{NodeId, run_in_mutable_snapshot};
use cranpose_render_common::Renderer;
use cranpose_ui::{DragAndDropPayload, DragAndDropPoint};
use cranpose_ui_graphics::Point;

use super::SurfaceMut;

impl<R> SurfaceMut<'_, R>
where
    R: Renderer,
    R::Error: Debug,
{
    fn external_drag_hit(&self, local: Option<Point>) -> Option<(NodeId, Point)> {
        let source = self.index;
        local.and_then(|point| {
            self.shell.drag_and_drop_target_at(
                DragAndDropPoint {
                    screen: None,
                    local: point,
                },
                source,
            )
        })
    }

    /// Routes an external OS drag hover step over this surface to any
    /// [`Modifier::drag_and_drop_target`](cranpose_ui::Modifier::drag_and_drop_target)
    /// under `local`.
    pub fn external_drag_hover(&mut self, payload: DragAndDropPayload, local: Option<Point>) {
        let hit = self.external_drag_hit(local);
        let app_context = &self.shell.app.app_context;
        let delivered = app_context.enter(|| {
            run_in_mutable_snapshot(|| {
                app_context
                    .drag_and_drop()
                    .route_external_hover(payload, hit)
            })
            .unwrap_or(false)
        });
        if delivered {
            self.shell.mark_all_dirty();
        }
    }

    /// Notifies any hovered `drag_and_drop_target` that an external OS drag left the window.
    pub fn external_drag_exit(&mut self) {
        let app_context = &self.shell.app.app_context;
        let delivered = app_context.enter(|| {
            run_in_mutable_snapshot(|| app_context.drag_and_drop().route_external_exit())
                .unwrap_or(false)
        });
        if delivered {
            self.shell.mark_all_dirty();
        }
    }

    /// Routes an external OS drop over this surface to any `drag_and_drop_target`
    /// under `local`, returning whether a target accepted the drop.
    pub fn external_drag_drop(
        &mut self,
        payload: &DragAndDropPayload,
        local: Option<Point>,
    ) -> bool {
        let hit = self.external_drag_hit(local);
        let app_context = &self.shell.app.app_context;
        let accepted = app_context.enter(|| {
            run_in_mutable_snapshot(|| {
                app_context
                    .drag_and_drop()
                    .route_external_drop(payload, hit)
            })
            .unwrap_or(false)
        });
        self.shell.mark_all_dirty();
        accepted
    }
}
