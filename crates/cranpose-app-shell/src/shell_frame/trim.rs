// What the shell gives back at rest: the room a burst took in the lists its
// frames fill, such as a first frame's, which names every node, and in its
// context's, its scenes' and its renderers' storage; and the shells of
// removed nodes its recycle pools keep. An update that changes
// what the shell shows starts a rest of `REST_BEFORE_TRIM`; the first update
// past its end that changes nothing trims, and draws nothing. The schedule
// asks for a wake at the end of the rest, and the update checks report the
// trim due once it passed.

use std::{cell::Cell, fmt::Debug, time::Duration};

use cranpose_core::collections::growth_slack::GrowthSlack;
use cranpose_render_common::{RenderScene, Renderer};
use web_time::Instant;

use crate::{AppShell, FrameSchedule, FrameUpdateResult, RootSurface, ShellApp};

// How long the shell rests before it trims: a frame within it, such as the
// next frame of a hover, finds the room of the last one.
const REST_BEFORE_TRIM: Duration = Duration::from_millis(500);

// When the trim at rest is due: `None` once the shell trimmed.
pub(crate) struct RestTrim(Cell<Option<Instant>>);

fn rest_instant(start_time: Instant, frame_time: Option<u64>) -> Instant {
    frame_time.map_or_else(Instant::now, |nanos| {
        start_time + Duration::from_nanos(nanos)
    })
}

impl RestTrim {
    // An unstarted rest, begun once the initial frame finishes.
    pub(crate) fn empty() -> Self {
        Self(Cell::new(None))
    }

    // Starts a fresh rest window from `at`.
    fn restart_at(&self, at: Instant) {
        self.0.set(Some(at + REST_BEFORE_TRIM));
    }

    // Restarts the rest window after work outside `update`, anchored on the
    // later of the last frame clock and wall time.
    #[inline(never)]
    fn restart_from(&self, start_time: Instant, last_frame_time_nanos: u64) {
        let at = rest_instant(start_time, Some(last_frame_time_nanos)).max(Instant::now());
        self.restart_at(at);
    }

    // Advances the rest window for one update when it changed or a trim is
    // pending, returning whether the shell should trim now.
    #[inline(never)]
    fn step(&self, start_time: Instant, changed: bool, frame_time: Option<u64>) -> bool {
        let at = rest_instant(start_time, frame_time);
        if changed {
            self.restart_at(at);
            false
        } else if self.0.get().is_some_and(|due| due <= at) {
            self.0.set(None);
            true
        } else {
            false
        }
    }

    // Whether the rest passed its end.
    pub(crate) fn passed(&self) -> bool {
        self.0.get().is_some_and(|due| due <= Instant::now())
    }

    // `schedule`, which asks while a trim waits for a wake at its time, and
    // once that time passed for an update.
    pub(crate) fn schedule(&self, mut schedule: FrameSchedule) -> FrameSchedule {
        let Some(due) = self.0.get() else {
            return schedule;
        };
        if schedule.needs_frame || schedule.needs_update {
            return schedule;
        }
        if due <= Instant::now() {
            schedule.needs_update = true;
        } else {
            schedule.next_deadline = Some(schedule.next_deadline.map_or(due, |at| at.min(due)));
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
        self.rest.restart_at(Instant::now());
    }

    // Runs one frame outside `update` (viewport resize) and restarts the rest
    // window when it changed what the shell shows, so the following update
    // cannot trim unread scene journal entries before render.
    pub(crate) fn process_frame_restarting_rest(&mut self) {
        let result = self.process_frame();
        if result.visual_changed || result.structure_changed {
            self.rest
                .restart_from(self.app.start_time, self.app.last_frame_time_nanos);
        }
    }

    // Ends the update at `frame_time`, nanoseconds since the shell started,
    // that made `result`: one that changed what the shell shows starts the
    // rest anew, and one that changed nothing trims once the rest passed its
    // end on that same clock.
    #[inline]
    pub(crate) fn trim_at_rest(&mut self, result: FrameUpdateResult, frame_time: Option<u64>) {
        let changed = result.visual_changed || result.structure_changed;
        if (changed || self.rest.0.get().is_some())
            && self.rest.step(self.app.start_time, changed, frame_time)
        {
            self.trim();
        }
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
