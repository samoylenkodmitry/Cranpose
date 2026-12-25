use std::rc::Rc;

use web_time::{Duration, Instant};

use super::GpuRenderer;
use crate::{
    fill_budget::Deferral,
    frame_graph::color_attachment,
    layer_cache::Retained,
    paintings::{Ask, Band, BandPlace, Job, PageMotion, Painted, Running},
    pending_pipelines::RetainedPixels,
};

// A host may end a frame twice. The second time finds the band just sent.
const SAME_FRAME: Duration = Duration::from_millis(1);

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the steps of a painting in their file"
)]
impl GpuRenderer {
    // Gives the GPU the next band of the painting, if there is one. It runs
    // after the present of the frame: some GPUs show a frame once they are
    // done with all that came before. `motion` tells what the frame did, or is
    // `None` for a cancelled one.
    #[inline]
    pub(crate) fn advance_painting(&mut self, motion: Option<PageMotion>) {
        if self.layer_cache.paintings.at_work() {
            crate::apple_pool::drain_after(|| self.advance_job(motion));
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
            ask,
            running: Some(running),
        } = &mut *job
        else {
            self.ask_again();
            return;
        };
        if self.device_errors.lost() {
            return;
        }
        if self.band_works_on(ask, running) {
            self.layer_cache.paintings.put_back(job);
            return;
        }
        if running.place.is_done() {
            self.finish_painting(*job);
            return;
        }
        if let Some(motion) = motion {
            self.paint_band(running, motion);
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
            (&self.device, &self.queue),
            (&ask.source, ask.layer_pixel_rect),
            &ask.shader,
        )?;
        let size = ask.rect.pixel_size();
        let source = ask.shader.source_hash();
        let draws = &self.effect_renderer.shader_cache.heavy_draws;
        let share = self.layer_cache.paintings.share(source);
        Some(Running {
            share: share.unwrap_or_else(|| draws.first_share(source, size)),
            target: Rc::new(self.acquire_retained_surface(size.0, size.1)),
            draw,
            place: BandPlace::new(size),
            band: None,
            bands: 0,
            started: Instant::now(),
        })
    }

    // Whether the GPU still works on the last band. The time of a band that
    // is done sets the size of the next one.
    fn band_works_on(&self, ask: &Ask, running: &mut Running) -> bool {
        let Some(band) = running.band.as_mut() else {
            return false;
        };
        let elapsed = band.submitted.elapsed();
        if elapsed < SAME_FRAME {
            return true;
        }
        // The submit of each frame looks for what the GPU is done with. A band
        // done by then took nothing from the frame.
        if !band.is_done() {
            band.late += 1;
            drop(self.device.poll(wgpu::PollType::Poll));
            if !band.is_done() {
                band.at_work = elapsed;
                return true;
            }
        }
        running.share.learn(band);
        let draws = &self.effect_renderer.shader_cache.heavy_draws;
        draws.band_done(ask.shader.source_hash(), band);
        running.band = None;
        false
    }

    fn paint_band(&self, running: &mut Running, motion: PageMotion) {
        let area = running.place.next(running.share.next(motion));
        let load = if running.bands == 0 {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };
        let mut encoder =
            (self.device).create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Painting Band"),
            color_attachments: &[Some(color_attachment(&running.target.view, load))],
            ..Default::default()
        });
        running.draw.draw_band(&mut pass, area);
        drop(pass);
        self.queue.submit([encoder.finish()]);
        running.bands += 1;
        running.band = Some(Band::submitted(
            &self.queue,
            u64::from(area.2) * u64::from(area.3),
        ));
        let bands = &self.frame_stats.effect_bands;
        bands.set(bands.get() + 1);
    }

    fn finish_painting(&mut self, Job { ask, running }: Job) {
        let Some(running) = running else {
            return;
        };
        let source = ask.shader.source_hash();
        if self.layer_cache.paintings.keep_share(source, running.share) {
            log::info!(
                "[heavy draw] shader {source:x} painted in {} bands over {:.0} ms",
                running.bands,
                running.started.elapsed().as_secs_f64() * 1000.0,
            );
        }
        let retained = Retained::surface(Rc::clone(&running.target), RetainedPixels::Final);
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
