// What a frame does once pipelines that earlier frames waited for land.

use web_time::{Duration, Instant};

use super::GpuRenderer;
use crate::{frame::StandInMark, frame_packet::FramePacket};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "pipeline landings in their file"
)]
impl GpuRenderer {
    // Starts a frame whose fresh fills follow `packet`'s limit: once a
    // pipeline a placeholder waited for has landed, the retained layers,
    // which may hold that placeholder, are dropped.
    pub(super) fn begin_kept_frame(&mut self, packet: &FramePacket) -> StandInMark {
        let limit = packet.fresh_fill_limit;
        self.layer_cache.fills.set_limit(limit);
        self.layer_cache
            .set_idle_floor(limit.map_or(0, |limit| limit.idle_bytes));
        self.pipelines.drew_placeholder.set(false);
        if self
            .pipelines
            .take_landing_at_frame_start(packet.culled_landings)
        {
            self.drop_kept_drawing();
        }
        self.stand_in_mark()
    }

    /// Counts the landing of pipelines the browser compiled in the
    /// background, whose draws earlier frames left out: the next frame drops
    /// what those frames drew and kept, the layers and the blurred shadows.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn background_pipelines_landed(&mut self) {
        self.pipelines.compiler.note_landing();
    }

    // The stand-ins drawn so far: a layer drawn while the mark moved may
    // hold one.
    pub(crate) fn stand_in_mark(&self) -> StandInMark {
        StandInMark(
            self.pipelines.stand_ins.drawn()
                + self.effect_renderer.skipped_draws()
                + self.layer_cache.interim_reads()
                + self.shadow_surfaces.interim_reads(),
        )
    }

    // Drops the layers that may hold stand-ins and the blurred shadows
    // earlier frames drew and kept, as pipelines landed.
    fn drop_kept_drawing(&mut self) {
        self.layer_cache.drop_interim();
        self.shadow_surfaces.clear();
        self.pipelines.stand_ins.drop_kept();
    }

    /// Queues every pipeline the cache file records, as the first frame of
    /// an updated build does, and returns whether any is left to build: for
    /// a renderer that prepares an app's pipelines without drawing.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn prepare_recorded(&mut self) -> bool {
        self.effect_renderer.warm_after_first_frame();
        if let Some(records) = self.pipelines.recent_after_update.take() {
            self.warm_recent(&records);
        }
        self.pipelines.compiling()
    }

    pub(crate) fn needs_frame_warmup(&self) -> bool {
        self.history.warming_up()
            || self.pipelines.placeholder_awaits_frame()
            || self.layer_cache.disk.awaits_frame()
            || self.warmup_due_in() == Some(Duration::ZERO)
    }

    // How long until a fill the fresh fill limit held back may be drawn.
    pub(crate) fn warmup_due_in(&self) -> Option<Duration> {
        let due = self.layer_cache.fills.due()?;
        Some(due.saturating_duration_since(Instant::now()))
    }
}
