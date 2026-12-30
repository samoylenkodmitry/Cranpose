// Gives the GPU the bands of one painting: some after each frame, and more
// between two frames while the page rests.
//
// The thread that ends the frames runs the turns after them. Between two frames
// a look at the GPU runs a turn as soon as a band may be done: on the thread of
// the timers, on the only thread of a page or of a host without threads.

use std::{
    mem,
    pin::Pin,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
    task::{Context, Wake, Waker},
};

use cranpose_shader_passes::{BandTurn, DrawBands, PageMotion};
use web_time::{Duration, Instant};

use crate::{
    anv_fast_clear::AnvFastClear,
    device_error_sentry::DeviceErrorSentry,
    effect_renderer::PaintingDraw,
    frame_graph::{color_attachment, submit_nothing::submit_pass},
    render::TargetRect,
};

// A host may end a frame twice. The second time finds the bands just sent.
const SAME_FRAME: Duration = Duration::from_millis(1);

// How the end of a band shows between two frames.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BandEnd {
    // By a poll of the device after a while.
    Polled,
    // By a promise of the browser's WebGPU.
    Told,
}

// What each band of a painting takes.
pub(crate) struct BandDraw {
    pub(crate) device: Arc<wgpu::Device>,
    pub(crate) queue: Arc<wgpu::Queue>,
    pub(crate) errors: Arc<DeviceErrorSentry>,
    pub(crate) fast_clear: AnvFastClear,
    pub(crate) view: wgpu::TextureView,
    pub(crate) draw: PaintingDraw,
    pub(crate) end: BandEnd,
}

struct Turns {
    draw: BandDraw,
    bands: Box<dyn DrawBands>,
    // How many bands the GPU got. Then how many it began and is done with, as far
    // as the last poll found.
    given: u32,
    begun: Arc<AtomicU32>,
    done: Arc<AtomicU32>,
    turned: Instant,
    framed: Instant,
    // Whether a timer is about to run a look.
    looks: bool,
}

// `None` once the painting ended.
struct Look(Mutex<Option<Turns>>);

// The painting's side of its bands. No look outlives it.
pub(crate) struct BandPainter(Arc<Look>);

impl BandPainter {
    pub(crate) fn new(draw: BandDraw, bands: Box<dyn DrawBands>) -> Self {
        let now = Instant::now();
        Self(Arc::new(Look(Mutex::new(Some(Turns {
            draw,
            bands,
            given: 0,
            begun: Arc::default(),
            done: Arc::default(),
            turned: now,
            framed: now,
            looks: false,
        })))))
    }

    // Gives the GPU the bands that the page has room for after a frame that did
    // `page`.
    pub(crate) fn frame_ended(&self, page: PageMotion) {
        let Some(turns) = &mut *self.0.turns() else {
            return;
        };
        if turns.given > 0 && turns.framed.elapsed() < SAME_FRAME {
            return;
        }
        turns.framed = Instant::now();
        // The submit of a frame looks for what the GPU is done with. A band
        // done by then took nothing from the frame.
        if page == PageMotion::Rests {
            turns.draw.poll();
        }
        turns.turn(Some(page), &self.0);
    }

    // Looks whether the GPU is done as the next frame starts. A look of the timer
    // may be about to give the GPU a band. The frame does not wait for it, and
    // `false` tells that.
    pub(crate) fn frame_starts(&self) -> bool {
        let Ok(mut turns) = self.0.0.try_lock() else {
            return false;
        };
        if let Some(turns) = &mut *turns {
            turns.look(&self.0);
        }
        true
    }

    // How many bands the GPU got, and whether it painted the whole picture.
    pub(crate) fn progress(&self) -> (u32, bool) {
        let turns = self.0.turns();
        let progress = turns
            .as_ref()
            .map_or((0, false), |turns| (turns.given, turns.bands.is_whole()));
        drop(turns);
        progress
    }

    // Ends the painting. Returns what its bands told.
    pub(crate) fn end(&self) -> Option<Box<dyn DrawBands>> {
        self.0.turns().take().map(|turns| turns.bands)
    }
}

impl Drop for BandPainter {
    // Waits for the turn of a look that runs, so that the handles of a device
    // go on the thread that drops the painting.
    fn drop(&mut self) {
        drop(self.end());
    }
}

impl Look {
    fn turns(&self) -> MutexGuard<'_, Option<Turns>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Wake for Look {
    // The GPU may be done with a band.
    fn wake(self: Arc<Self>) {
        crate::apple_pool::drain_after(|| {
            if let Some(turns) = &mut *self.turns() {
                turns.looks = false;
                turns.look(&self);
            }
        });
    }
}

impl Turns {
    // Takes a turn between two frames. A page that moves gets its bands after
    // its frames.
    fn look(&mut self, look: &Arc<Look>) {
        if self.bands.look_after().is_some() && !self.draw.errors.lost() {
            self.draw.poll();
            self.turn(None, look);
        }
    }

    fn turn(&mut self, frame: Option<PageMotion>, look: &Arc<Look>) {
        let now = Instant::now();
        let left = |of: &AtomicU32| (self.given - of.load(Ordering::Acquire)) as usize;
        self.bands.turn(BandTurn {
            frame,
            at_work: left(&self.done),
            waiting: left(&self.begun),
            since: now - mem::replace(&mut self.turned, now),
        });
        while let Some(area) = self.bands.next() {
            self.paint(area, look);
        }
        self.look_again(look);
    }

    // Gives the GPU a band. It begins once it is done with what came before.
    fn paint(&mut self, area: TargetRect, look: &Arc<Look>) {
        let queue = &self.draw.queue;
        let told = (self.draw.end == BandEnd::Told).then(|| Waker::from(Arc::clone(look)));
        let (begun, begins) = (Arc::clone(&self.begun), told.clone());
        queue.on_submitted_work_done(move || {
            // The time until now is that of the work before.
            if let Some(look) = begins {
                look.wake();
            }
            begun.fetch_add(1, Ordering::Release);
        });
        self.draw.paint(area, self.given == 0);
        self.given += 1;
        let done = Arc::clone(&self.done);
        queue.on_submitted_work_done(move || {
            done.fetch_add(1, Ordering::Release);
            if let Some(look) = told {
                look.wake();
            }
        });
    }

    fn look_again(&mut self, look: &Arc<Look>) {
        if self.looks || self.draw.end == BandEnd::Told {
            return;
        }
        if let Some(wait) = self.bands.look_after() {
            let look = Waker::from(Arc::clone(look));
            let mut wait = cranpose_core::delay(wait);
            let wait = Pin::new(&mut wait).poll(&mut Context::from_waker(&look));
            self.looks = wait.is_pending();
        }
    }
}

impl BandDraw {
    fn poll(&self) {
        drop(self.device.poll(wgpu::PollType::Poll));
    }

    fn paint(&self, area: TargetRect, first: bool) {
        let load = if first {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };
        // The next bands blend over the clear in other submits.
        let texture = self.view.texture();
        let clear = self.fast_clear.prepare_whole(&self.device, texture, load);
        submit_pass(
            (&self.device, &self.queue),
            &wgpu::RenderPassDescriptor {
                label: Some("Painting Band"),
                color_attachments: &[Some(color_attachment(&self.view, load))],
                ..Default::default()
            },
            |pass| {
                self.fast_clear.draw_whole(pass, &clear);
                self.draw.draw_band(pass, area);
            },
        );
    }
}
