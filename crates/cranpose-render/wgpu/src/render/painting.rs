use std::rc::Rc;

use cranpose_shader_passes::{BandTurn, PageMotion};
use web_time::{Duration, Instant};

use super::GpuRenderer;
use crate::{
    fill_budget::Deferral,
    frame_graph::{color_attachment, submit_nothing::submit_pass},
    frame_packet::PresentOutcome,
    layer_cache::Retained,
    paintings::{Ask, Job, Painted, Running},
    pending_pipelines::RetainedPixels,
    render::TargetRect,
};

// A host may end a frame twice. The second time finds the bands just sent.
const SAME_FRAME: Duration = Duration::from_millis(1);

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the steps of a painting in their file"
)]
impl GpuRenderer {
    // Gives the GPU the next bands of the painting, if there is one. It runs
    // after the present of the frame: some GPUs show a frame once they are
    // done with all that came before. `motion` tells what the frame did, or is
    // `None` for a cancelled one.
    #[inline]
    pub(crate) fn advance_painting(&mut self, outcome: Option<PresentOutcome>) {
        if self.layer_cache.paintings.at_work() {
            crate::apple_pool::drain_after(|| self.advance_job(outcome.and_then(motion_of)));
        }
    }

    #[cold]
    #[inline(never)]
    fn advance_job(&mut self, motion: Option<PageMotion>) {
        let Some(mut job) = self.layer_cache.paintings.take_job() else {
            return;
        };
        if job.running.is_none() {
            // A cancelled frame left no source to paint from.
            job.running = motion.and_then(|_| self.start_painting(&job.ask));
        }
        let Job {
            running: Some(running),
            ..
        } = &mut *job
        else {
            self.ask_again();
            return;
        };
        if self.device_errors.lost() {
            return;
        }
        if let Some(page) = motion
            && self.paint_bands(running, page)
        {
            self.finish_painting(*job);
        } else {
            self.layer_cache.paintings.put_back(job);
        }
    }

    // Lets the next frame draw what waits for a painting, or ask for one.
    fn ask_again(&self) {
        let deferred = &self.pipelines.stand_ins.deferred;
        deferred.set(Some(Deferral::NextFrame));
    }

    // Lets the frame of a capture draw whole what the page waits for. Returns
    // whether it waits for a painting.
    pub(super) fn begin_capture(&mut self) -> bool {
        self.layer_cache.paintings.capturing = true;
        let waits = self.layer_cache.paintings.at_work();
        if waits {
            self.ask_again();
        }
        waits
    }

    pub(super) fn end_capture(&mut self, waits: bool) {
        self.layer_cache.paintings.capturing = false;
        // The page may show now what the capture drew.
        if waits {
            self.ask_again();
        }
    }

    // Drops the painting. The next frame asks for it again.
    pub(crate) fn drop_painting(&mut self) {
        if self.layer_cache.paintings.take_job().is_some() {
            self.ask_again();
        }
    }

    fn start_painting(&mut self, ask: &Ask) -> Option<Running> {
        let draw = self.effect_renderer.painting_draw(
            &self.device,
            (&ask.source, ask.layer_pixel_rect),
            &ask.shader,
        )?;
        let size = ask.rect.pixel_size();
        let draws = &self.effect_renderer.shader_cache.heavy_draws;
        let bands = draws.bands(ask.shader.source_hash(), size)?;
        let target = Rc::new(self.acquire_retained_surface(size.0, size.1));
        Some(Running::new(target, draw, bands))
    }

    // Gives the GPU the bands that the page has room for. Returns whether the
    // picture is whole.
    fn paint_bands(&self, running: &mut Running, page: PageMotion) -> bool {
        let since = running.turned.elapsed();
        if running.given > 0 && since < SAME_FRAME {
            return false;
        }
        // The submit of a frame looks for what the GPU is done with. A band
        // done by then took nothing from the frame.
        if page == PageMotion::Rests {
            drop(self.device.poll(wgpu::PollType::Poll));
        }
        running.turned = Instant::now();
        running.bands.turn(BandTurn {
            page,
            at_work: running.at_work(),
            since,
        });
        while let Some(area) = running.bands.next() {
            self.paint_band(running, area);
        }
        running.bands.is_whole()
    }

    fn paint_band(&self, running: &mut Running, area: TargetRect) {
        let load = if running.given == 0 {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };
        let view = &running.target.view;
        let fast_clear = &self.effect_renderer.anv_fast_clear;
        // The next bands blend over the clear in other submits.
        let clear = fast_clear.prepare_whole(&self.device, view.texture(), load);
        submit_pass(
            (&self.device, &self.queue),
            &wgpu::RenderPassDescriptor {
                label: Some("Painting Band"),
                color_attachments: &[Some(color_attachment(view, load))],
                ..Default::default()
            },
            |pass| {
                fast_clear.draw_whole(pass, &clear);
                running.draw.draw_band(pass, area);
            },
        );
        running.band_submitted(&self.queue);
        let bands = &self.frame_stats.effect_bands;
        bands.set(bands.get() + 1);
    }

    fn finish_painting(&mut self, Job { ask, running }: Job) {
        let Some(mut running) = running else {
            return;
        };
        let draws = &self.effect_renderer.shader_cache.heavy_draws;
        draws.painted(&mut *running.bands);
        let retained = Retained::surface(running.target, RetainedPixels::Final);
        self.layer_cache.commit_insert(ask.key, retained, None);
        if ask.key.stable_id().is_none() {
            self.layer_cache
                .disk
                .drew((&self.device, &self.queue), ask.key);
        }
        let before = self.layer_cache.paintings.keep(Painted {
            node: ask.node,
            key: ask.key,
            rect: ask.rect,
        });
        if let Some(before) = before {
            self.layer_cache.commit_remove(&before);
        }
        self.ask_again();
    }
}

// What a frame of `outcome` did, or `None` for one that drew nothing it owed.
fn motion_of(outcome: PresentOutcome) -> Option<PageMotion> {
    match outcome {
        PresentOutcome::Presented => Some(PageMotion::Moves),
        PresentOutcome::Unchanged => Some(PageMotion::Rests),
        PresentOutcome::NotRun | PresentOutcome::Cancelled(_) => None,
    }
}
