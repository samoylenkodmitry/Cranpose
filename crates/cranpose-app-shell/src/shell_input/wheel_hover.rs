// Hover clearing when wheel scrolling starts and one-shot hover hit-testing
// once scrolling settles, so hover follows scrolled content without an event
// per wheel step.

use std::{fmt::Debug, time::Duration};

use cranpose_core::{NodeId, enter_event_handler_scope, run_in_mutable_snapshot};
use cranpose_foundation::{PointerButtons, PointerEventKind, PointerId};
use cranpose_render_common::{HitTestTarget, RenderScene, Renderer};
use cranpose_ui_graphics::Point;

use super::{Hover, Stop};
use crate::{AppShell, FrameUpdateResult, Instant, PointerEventTime, PointerIcon, SurfaceMut};

// Quiet span after the last wheel sample or scroll motion before hit-testing
// the stationary pointer once.
const WHEEL_HOVER_SETTLE_NANOS: u64 = 120_000_000;

// Deadline (in nanoseconds since `ShellApp::start_time`) for refreshing hover
// after a wheel scroll settles.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct WheelHoverSettle {
    due_nanos: Option<u64>,
}

impl WheelHoverSettle {
    pub(crate) fn arm(&mut self, now_nanos: u64) {
        self.due_nanos = Some(now_nanos.saturating_add(WHEEL_HOVER_SETTLE_NANOS));
    }

    pub(crate) fn defer_if_armed(&mut self, now_nanos: u64) {
        if self.due_nanos.is_some() {
            self.arm(now_nanos);
        }
    }

    pub(crate) fn clear(&mut self) {
        self.due_nanos = None;
    }

    pub(crate) fn deadline(&self, start_time: Instant) -> Option<Instant> {
        self.due_nanos
            .map(|nanos| start_time + Duration::from_nanos(nanos))
    }

    pub(crate) fn take_if_due(&mut self, now_nanos: u64) -> bool {
        if self.due_nanos.is_some_and(|due| now_nanos >= due) {
            self.due_nanos = None;
            true
        } else {
            false
        }
    }
}

impl<R> SurfaceMut<'_, R>
where
    R: Renderer,
    R::Error: Debug,
{
    // Ends active hover on every hovered target and restores the default cursor
    // icon. Used both when a gesture cancels and once when a wheel scroll
    // starts.
    pub(super) fn clear_hover_targets(&mut self, event_time: PointerEventTime) {
        if self.surface().hovered_nodes.is_empty() {
            return;
        }
        let pos = Point {
            x: self.surface().cursor.0,
            y: self.surface().cursor.1,
        };
        let hovered_nodes = std::mem::take(&mut self.surface_mut().hovered_nodes);
        for node_id in hovered_nodes {
            if let Some(target) = self.surface().renderer.scene().find_target(node_id) {
                let exit_event = self
                    .pointer_event(PointerEventKind::Exit, pos, pos, event_time)
                    .with_source(self.surface().pointer_source);
                self.dispatch_targets(std::slice::from_ref(&target), exit_event, Stop::Never);
            }
        }
        self.surface().pointer_icon.set(PointerIcon::DEFAULT);
    }

    pub(super) fn note_wheel_scrolled(&mut self, event_time: PointerEventTime) {
        self.clear_hover_targets(event_time);
        if self.surface().buttons_pressed == PointerButtons::NONE {
            let now_nanos = self
                .shell
                .app
                .last_frame_time_nanos
                .max(event_time.animation_time_nanos);
            self.surface_mut().wheel_hover.arm(now_nanos);
        }
    }

    // Hit-tests the stationary cursor once after wheel scrolling settles,
    // sending Enter to the targets now under the cursor and updating the
    // pointer icon.
    fn refresh_hover_after_wheel(&mut self, now_nanos: u64) {
        if self.surface().buttons_pressed != PointerButtons::NONE {
            return;
        }
        let (x, y) = self.surface().cursor;
        let hits = if self.inspector_blocks_pointer(x, y) {
            Vec::new()
        } else {
            self.surface().renderer.scene().hit_test(x, y)
        };
        let new_ids: Vec<NodeId> = hits.iter().map(HitTestTarget::node_id).collect();
        let pos = Point { x, y };
        let event_time = PointerEventTime {
            platform_time_ms: None,
            animation_time_nanos: now_nanos,
            received_at: self.shell.app.start_time + Duration::from_nanos(now_nanos),
        };
        let previously_hovered = std::mem::take(&mut self.surface_mut().hovered_nodes);
        self.send_hover_changes(
            Hover {
                pointer: PointerId::PRIMARY,
                hovered: &previously_hovered,
                at: pos,
                buttons: self.surface().buttons_pressed,
                time: event_time,
            },
            &hits,
        );
        self.surface_mut().hovered_nodes = new_ids;
        self.apply_hovered_pointer_icon(&hits);
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per shell concern")]
impl<R> AppShell<R>
where
    R: Renderer,
    R::Error: Debug,
{
    pub(crate) fn next_wheel_hover_deadline(&self) -> Option<Instant> {
        self.surfaces
            .iter()
            .filter_map(|surface| surface.wheel_hover.deadline(self.app.start_time))
            .min()
    }

    pub(crate) fn settle_wheel_hovers(&mut self, frame_time: Option<u64>) {
        if self.app.layout_requested {
            return;
        }
        let now_nanos = frame_time
            .unwrap_or_else(|| self.app.frame_time_nanos_at(Instant::now()))
            .max(self.app.last_frame_time_nanos);
        for index in 0..self.surfaces.len() {
            let surface = &mut self.surfaces[index];
            if surface.scene_dirty {
                continue;
            }
            if !surface.wheel_hover.take_if_due(now_nanos) {
                continue;
            }
            let _event_handler = enter_event_handler_scope();
            if let Err(err) = run_in_mutable_snapshot(|| {
                SurfaceMut::new(self, index).refresh_hover_after_wheel(now_nanos);
            }) {
                log::warn!(target: "cranpose::input", "wheel hover refresh failed: {err}");
            }
        }
    }

    pub(crate) fn defer_wheel_hovers_on_motion(
        &mut self,
        result: FrameUpdateResult,
        frame_time: Option<u64>,
    ) {
        if !result.content_moved {
            return;
        }
        let now_nanos = frame_time
            .unwrap_or_else(|| self.app.frame_time_nanos_at(Instant::now()))
            .max(self.app.last_frame_time_nanos);
        for surface in &mut self.surfaces {
            surface.wheel_hover.defer_if_armed(now_nanos);
        }
    }
}
