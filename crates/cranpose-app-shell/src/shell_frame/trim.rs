// What the shell gives back at rest: the room a burst took in the lists its
// frames fill, such as a first frame's, which names every node, and in its
// context's, its scenes' and its renderers' storage; and the shells of
// removed nodes its recycle pools keep. An update that changes
// what the shell shows starts a rest of `REST_BEFORE_TRIM`; the first update
// past its end that changes nothing trims, and draws nothing. The schedule
// asks for a wake at the end of the rest, and the update checks report the
// trim due once it passed.

use std::{cell::Cell, fmt::Debug, num::NonZeroU64, time::Duration};

use cranpose_core::collections::growth_slack::GrowthSlack;
use cranpose_render_common::{RenderScene, Renderer};
use web_time::Instant;

use crate::{AppShell, FrameSchedule, FrameUpdateResult, RootSurface, ShellApp};

// How long the shell rests before it trims: a frame within it, such as the
// next frame of a hover, finds the room of the last one.
const REST_BEFORE_TRIM_NANOS: u64 = 500_000_000;

// When the trim at rest is due, tracked on one monotonic nanosecond clock from
// `ShellApp::start_time` that never trails `last_frame_time_nanos` or observed
// wall time. `due_nanos` is `None` once the shell trimmed.
pub(crate) struct RestTrim {
    clock_nanos: Cell<u64>,
    due_nanos: Cell<Option<NonZeroU64>>,
}

impl RestTrim {
    // An unstarted rest, begun once the initial frame finishes.
    pub(crate) fn empty() -> Self {
        Self {
            clock_nanos: Cell::new(0),
            due_nanos: Cell::new(None),
        }
    }

    #[inline]
    fn advance(&self, app: &ShellApp, sample: u64) -> u64 {
        let now = self
            .clock_nanos
            .get()
            .max(app.last_frame_time_nanos)
            .max(sample);
        self.clock_nanos.set(now);
        now
    }

    // Current monotonic rest clock read from wall time (shared cold path).
    #[inline(never)]
    fn now_wall(&self, app: &ShellApp) -> u64 {
        self.advance(app, app.frame_time_nanos_at(Instant::now()))
    }

    // Starts a fresh rest window from `now` (`due >= REST_BEFORE_TRIM_NANOS > 0`).
    #[inline]
    fn restart_at(&self, now: u64) {
        self.due_nanos
            .set(NonZeroU64::new(now.saturating_add(REST_BEFORE_TRIM_NANOS)));
    }

    // Whether the rest passed its end on the shared monotonic clock.
    pub(crate) fn passed(&self, app: &ShellApp) -> bool {
        self.due_nanos
            .get()
            .is_some_and(|due| due.get() <= self.now_wall(app))
    }

    // `schedule`, which asks while a trim waits for a wake at its time, and
    // once that time passed for an update. Active and trimmed guards stay
    // inline so production frame scheduling skips any call on hot frames.
    #[inline]
    pub(crate) fn schedule(&self, app: &ShellApp, schedule: FrameSchedule) -> FrameSchedule {
        if schedule.needs_frame || schedule.needs_update {
            return schedule;
        }
        let Some(due) = self.due_nanos.get() else {
            return schedule;
        };
        self.schedule_due(app, due, schedule)
    }

    #[inline(never)]
    fn schedule_due(
        &self,
        app: &ShellApp,
        due: NonZeroU64,
        mut schedule: FrameSchedule,
    ) -> FrameSchedule {
        if due.get() <= self.now_wall(app) {
            schedule.needs_update = true;
        } else {
            let at = app.start_time + Duration::from_nanos(due.get());
            schedule.next_deadline = Some(schedule.next_deadline.map_or(at, |cur| cur.min(at)));
        }
        schedule
    }
}

impl<R> AppShell<R>
where
    R: Renderer,
    R::Error: Debug,
{
    // Runs the initial build frame and begins the first rest window afterward
    // so a slow initial layout does not consume it.
    pub(crate) fn run_initial_frame(&mut self) {
        self.process_frame();
        let now = self.rest.now_wall(&self.app);
        self.rest.restart_at(now);
    }

    // Runs one frame outside `update` (viewport resize) and restarts the rest
    // window when it changed what the shell shows, so the following update
    // cannot trim unread scene journal entries before render.
    // Out of line: only a resize runs it, and the web compiles the frame loop without it.
    #[inline(never)]
    pub(crate) fn process_frame_restarting_rest(&mut self) {
        let result = self.process_frame();
        if result.visual_changed || result.structure_changed {
            let now = self.rest.now_wall(&self.app);
            self.rest.restart_at(now);
        }
    }

    // Ends the update at `frame_time`, nanoseconds since the shell started,
    // that made `result`: one that changed what the shell shows restarts the
    // rest inline on the shared monotonic clock (`update_with_frame_time`
    // already raised `app.last_frame_time_nanos` to any supplied `frame_time`),
    // and one that changed nothing trims once `passed` observes expiry against
    // both `last_frame_time_nanos` and wall time.
    #[inline]
    pub(crate) fn trim_at_rest(&mut self, result: FrameUpdateResult, frame_time: Option<u64>) {
        if result.visual_changed || result.structure_changed {
            let now = match frame_time {
                Some(_) => self.rest.advance(&self.app, self.app.last_frame_time_nanos),
                None => self.rest.now_wall(&self.app),
            };
            self.rest.restart_at(now);
        } else if self.rest.passed(&self.app) {
            self.rest.due_nanos.set(None);
            self.trim();
        }
    }

    /// Drops recyclable node pools plus retired text caches and scratch room at
    /// once when a host reports memory pressure.
    #[cold]
    #[inline(never)]
    pub fn trim_for_memory_pressure(&mut self) {
        self.rest.due_nanos.set(None);
        self.trim();
    }

    // Out of line: few updates end a rest.
    #[cold]
    #[inline(never)]
    fn trim(&mut self) {
        self.app.app_context.trim();
        self.app.composition.applier_mut().trim_recycled_nodes();
        self.routing_scratch.trim();
        self.pending_dirty_nodes.trim_growth_slack();
        self.pending_lane_nodes.trim_growth_slack();
        let geometry = &mut self.geometry_scene_nodes;
        geometry.reshaped.trim_growth_slack();
        geometry.moved.trim_growth_slack();
        geometry.unplaced.trim_growth_slack();
        self.app.left_nodes.trim_growth_slack();
        for surface in &mut self.surfaces {
            for list in [
                &mut surface.scoped_layout_scene_nodes,
                &mut surface.scoped_moved_scene_nodes,
                &mut surface.scoped_draw_nodes,
                &mut surface.scoped_layer_property_nodes,
                &mut surface.structural_scene_nodes,
            ] {
                list.trim_growth_slack();
            }
            surface.scene_updates.trim_growth_slack();
            if surface.renderer.scene_mut().trim() {
                rebuild_cleared_scene(&mut self.app, surface);
            }
            surface.renderer.trim();
        }
    }
}

// Builds the scene of `surface` anew once its trim let every record go:
// input reads its hit targets before the next frame does. The window keeps
// what it shows, and the next frame draws all of it.
fn rebuild_cleared_scene<R>(app: &mut ShellApp, surface: &mut RootSurface<R>)
where
    R: Renderer,
    R::Error: Debug,
{
    let Some(root) = surface.root_node(app) else {
        return;
    };
    let viewport = surface.viewport_size();
    let mut applier = app.composition.applier_mut();
    if let Err(err) = surface
        .renderer
        .rebuild_scene_from_applier(&mut applier, root, viewport)
    {
        log::error!("renderer rebuild at rest failed: {err:?}");
        surface.scene_dirty = true;
    }
}
