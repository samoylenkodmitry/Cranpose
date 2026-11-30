// Hover clearing when wheel scrolling starts and one-shot hover hit-testing
// once scrolling settles, so hover follows scrolled content without an event
// per wheel step.

use std::{fmt::Debug, time::Duration};

use cranpose_core::{NodeId, enter_event_handler_scope, run_in_mutable_snapshot};
use cranpose_foundation::{PointerButtons, PointerEventKind, PointerId};
use cranpose_render_common::{HitTestTarget, RenderScene, Renderer};
use cranpose_ui_graphics::Point;

use super::{Hover, Stop};
use crate::{AppShell, Instant, PointerEventTime, PointerIcon, SurfaceMut};

// Quiet span after the last wheel sample or scroll motion before hit-testing
// the stationary pointer once.
const WHEEL_HOVER_SETTLE_NANOS: u64 = 120_000_000;

struct PendingWheelHover<R: Renderer> {
    due_nanos: u64,
    // Stored only when wheel scrolling arms the settle timer, so targets
    // without wheel input (such as ESP32) never link hover refresh into their
    // frame loop.
    refresh: fn(&mut AppShell<R>, usize, u64),
}

// Deadline (in nanoseconds since `ShellApp::start_time`) for refreshing hover
// after a wheel scroll settles.
pub(crate) struct WheelHoverSettle<R: Renderer> {
    pending: Option<PendingWheelHover<R>>,
}

impl<R: Renderer> Default for WheelHoverSettle<R> {
    fn default() -> Self {
        Self { pending: None }
    }
}

impl<R: Renderer> WheelHoverSettle<R> {
    pub(crate) fn is_armed(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn arm(&mut self, now_nanos: u64, refresh: fn(&mut AppShell<R>, usize, u64)) {
        self.pending = Some(PendingWheelHover {
            due_nanos: now_nanos.saturating_add(WHEEL_HOVER_SETTLE_NANOS),
            refresh,
        });
    }

    pub(crate) fn defer_if_armed(&mut self, now_nanos: u64) {
        if let Some(pending) = &mut self.pending {
            pending.due_nanos = now_nanos.saturating_add(WHEEL_HOVER_SETTLE_NANOS);
        }
    }

    pub(crate) fn clear(&mut self) {
        self.pending = None;
    }

    pub(crate) fn deadline(&self, start_time: Instant) -> Option<Instant> {
        self.pending
            .as_ref()
            .map(|pending| start_time + Duration::from_nanos(pending.due_nanos))
    }

    // Out of line: keeps `compute_frame_schedule` and ESP32's `.iram0` frame
    // loop free of `Instant::now()` and deadline arithmetic when no wheel
    // scroll is settling.
    #[inline(never)]
    pub(crate) fn merge_schedule(
        &self,
        start_time: Instant,
        needs_update: &mut bool,
        next_deadline: &mut Option<Instant>,
    ) {
        let Some(due) = self.deadline(start_time) else {
            return;
        };
        if due <= Instant::now() {
            *needs_update = true;
        } else {
            *next_deadline = Some(next_deadline.map_or(due, |current| current.min(due)));
        }
    }

    fn take_if_due(&mut self, now_nanos: u64) -> Option<fn(&mut AppShell<R>, usize, u64)> {
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| now_nanos >= pending.due_nanos)
        {
            self.pending.take().map(|pending| pending.refresh)
        } else {
            None
        }
    }
}

fn refresh_surface_hover_after_wheel<R>(shell: &mut AppShell<R>, index: usize, now_nanos: u64)
where
    R: Renderer,
    R::Error: Debug,
{
    let _event_handler = enter_event_handler_scope();
    if let Err(err) = run_in_mutable_snapshot(|| {
        SurfaceMut::new(shell, index).refresh_hover_after_wheel(now_nanos);
    }) {
        log::warn!(target: "cranpose::input", "wheel hover refresh failed: {err}");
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
            self.surface_mut()
                .wheel_hover
                .arm(now_nanos, refresh_surface_hover_after_wheel::<R>);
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
    pub(crate) fn has_armed_wheel_hover(&self) -> bool {
        self.surfaces
            .iter()
            .any(|surface| surface.wheel_hover.is_armed())
    }

    pub(crate) fn merge_wheel_hover_deadline(&self, next: Option<Instant>) -> Option<Instant> {
        if self.has_armed_wheel_hover() {
            self.merge_wheel_hover_deadline_cold(next)
        } else {
            next
        }
    }

    #[inline(never)]
    fn merge_wheel_hover_deadline_cold(&self, next: Option<Instant>) -> Option<Instant> {
        let wheel = self
            .surfaces
            .iter()
            .filter_map(|surface| surface.wheel_hover.deadline(self.app.start_time))
            .min();
        match (next, wheel) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    pub(crate) fn settle_wheel_hovers(&mut self, frame_time: Option<u64>) {
        if self.has_armed_wheel_hover() {
            self.settle_wheel_hovers_cold(frame_time);
        }
    }

    // Out of line: keeps `update_with_frame_time` small in hot IRAM when no
    // wheel scroll is settling.
    #[inline(never)]
    fn settle_wheel_hovers_cold(&mut self, frame_time: Option<u64>) {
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
            let Some(refresh) = surface.wheel_hover.take_if_due(now_nanos) else {
                continue;
            };
            refresh(self, index, now_nanos);
        }
    }

    #[inline(never)]
    pub(crate) fn defer_wheel_hovers_on_motion(&mut self, frame_time: Option<u64>) {
        let now_nanos = frame_time
            .unwrap_or_else(|| self.app.frame_time_nanos_at(Instant::now()))
            .max(self.app.last_frame_time_nanos);
        for surface in &mut self.surfaces {
            surface.wheel_hover.defer_if_armed(now_nanos);
        }
    }
}
