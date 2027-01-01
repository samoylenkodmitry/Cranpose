use std::{rc::Rc, sync::Arc};

use cranpose_shader_passes::PageMotion;
use web_time::Duration;

use super::GpuRenderer;
use crate::{
    band_painter::{BandDraw, BandEnd, BandPainter},
    fill_budget::Deferral,
    frame_packet::PresentOutcome,
    layer_cache::Retained,
    paintings::{Ask, Job, Painted, Running},
    pending_pipelines::RetainedPixels,
};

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
            let motion = outcome.and_then(|outcome| self.motion_of(outcome));
            crate::apple_pool::drain_after(|| self.advance_job(motion));
        }
    }

    // What a frame of `outcome` did, or `None` for one that drew nothing it owed.
    fn motion_of(&self, outcome: PresentOutcome) -> Option<PageMotion> {
        match outcome {
            PresentOutcome::Presented if self.layer_cache.paintings.same_scene => {
                Some(PageMotion::Repeats)
            }
            PresentOutcome::Presented => Some(PageMotion::Moves),
            PresentOutcome::Unchanged => Some(PageMotion::Rests),
            PresentOutcome::NotRun | PresentOutcome::Cancelled(_) => None,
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
        let Some(running) = &job.running else {
            self.ask_again();
            return;
        };
        if self.device_errors.lost() {
            return;
        }
        if let Some(page) = motion {
            running.painter.frame_ended(page);
        }
        self.end_whole(job);
    }

    // Lets a frame that starts show the painting that became whole after the
    // frame before.
    #[inline]
    pub(super) fn collect_painting(&mut self) {
        self.layer_cache.paintings.drawn_whole = Duration::ZERO;
        if self.layer_cache.paintings.at_work() {
            self.collect_job();
        }
    }

    #[cold]
    #[inline(never)]
    fn collect_job(&mut self) {
        let Some(job) = self.layer_cache.paintings.take_job() else {
            return;
        };
        let looked = job.running.as_ref().is_none_or(|running| {
            crate::apple_pool::drain_after(|| running.painter.frame_starts())
        });
        if looked {
            self.end_whole(job);
        } else {
            self.layer_cache.paintings.put_back(job);
        }
    }

    // Ends the painting of `job` if it is whole.
    fn end_whole(&mut self, mut job: Box<Job>) {
        if let Some(running) = &mut job.running {
            let (given, whole) = running.painter.progress();
            let counted = std::mem::replace(&mut running.counted, given);
            let bands = &self.frame_stats.effect_bands;
            bands.set(bands.get() + (given - counted));
            if whole {
                self.finish_painting(*job);
                return;
            }
        }
        self.layer_cache.paintings.put_back(job);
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
        let draw = BandDraw {
            device: Arc::clone(&self.device),
            queue: Arc::clone(&self.queue),
            errors: Arc::clone(&self.device_errors),
            fast_clear: self.effect_renderer.anv_fast_clear.clone(),
            view: target.view.clone(),
            draw,
            end: match self.pipelines.adapter_backend {
                wgpu::Backend::BrowserWebGpu => BandEnd::Told,
                _ => BandEnd::Polled,
            },
        };
        Some(Running {
            target,
            painter: BandPainter::new(draw, bands),
            counted: 0,
        })
    }

    fn finish_painting(&mut self, Job { ask, running }: Job) {
        let Some(running) = running else {
            return;
        };
        if let Some(mut bands) = running.painter.end() {
            let draws = &self.effect_renderer.shader_cache.heavy_draws;
            draws.painted(&mut *bands);
        }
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
