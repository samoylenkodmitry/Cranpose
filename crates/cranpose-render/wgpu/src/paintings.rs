// The outputs of heavy shaders, which the GPU draws in bands after the frames
// while the page goes on.
//
// A layer asks for its picture in a frame. After that frame its painting
// starts, one band for each frame, and the layer shows its last picture until
// the new one is whole. One painting runs at a time and always ends. The next
// one starts from what the page shows by then.

use std::{
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use cranpose_core::NodeId;
use cranpose_render_common::raster_cache::LayerRasterCacheKey;
use cranpose_ui_graphics::RuntimeShader;
use web_time::{Duration, Instant};

use crate::{
    effect_renderer::PaintingDraw, frame::DeviceRect, frame_packet::PresentOutcome,
    offscreen::OffscreenTarget, render::TargetRect,
};

// How many rows a band takes that is less wide than the picture: a tile of
// the GPUs that draw in tiles.
const STRIP_ROWS: u32 = 16;
// The fewest pixels of a band: two columns of a strip.
const LEAST_PIXELS: u64 = 2 * STRIP_ROWS as u64;
// The layers whose last picture is known.
const MOST_PAINTED: usize = 32;

// What a layer asks for: the picture of `shader` over `source`.
pub(crate) struct Ask {
    pub(crate) node: NodeId,
    pub(crate) key: LayerRasterCacheKey,
    pub(crate) source: Rc<OffscreenTarget>,
    pub(crate) shader: Arc<RuntimeShader>,
    pub(crate) layer_pixel_rect: [f32; 4],
    // The place of the picture in the layer's surface.
    pub(crate) rect: DeviceRect,
}

// The picture that a layer showed last. The layer cache holds it under `key`.
#[derive(Clone, Copy)]
pub(crate) struct Painted {
    pub(crate) node: NodeId,
    pub(crate) key: LayerRasterCacheKey,
    pub(crate) rect: DeviceRect,
}

pub(crate) struct Job {
    pub(crate) ask: Ask,
    // `None` until the frame that asked is with the GPU.
    pub(crate) running: Option<Running>,
}

pub(crate) struct Running {
    pub(crate) target: Rc<OffscreenTarget>,
    pub(crate) draw: PaintingDraw,
    pub(crate) place: BandPlace,
    pub(crate) share: Share,
    pub(crate) band: Option<Band>,
    pub(crate) bands: u32,
    pub(crate) started: Instant,
}

// A band that the GPU has.
pub(crate) struct Band {
    pub(crate) pixels: u64,
    pub(crate) submitted: Instant,
    done: Arc<AtomicBool>,
    // How many frames found it at work, and the time of the last one.
    pub(crate) late: u32,
    pub(crate) at_work: Duration,
}

impl Band {
    pub(crate) fn submitted(queue: &wgpu::Queue, pixels: u64) -> Self {
        let done = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&done);
        queue.on_submitted_work_done(move || flag.store(true, Ordering::Release));
        Self {
            pixels,
            submitted: Instant::now(),
            done,
            late: 0,
            at_work: Duration::ZERO,
        }
    }

    pub(crate) fn is_done(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }
}

// Whether the frame before a band drew the page or left it as it was.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PageMotion {
    Moves,
    Rests,
}

impl PageMotion {
    // What a frame of `outcome` did, or `None` for one that drew nothing it
    // owed.
    pub(crate) fn of(outcome: PresentOutcome) -> Option<Self> {
        match outcome {
            PresentOutcome::Presented => Some(Self::Moves),
            PresentOutcome::Unchanged => Some(Self::Rests),
            PresentOutcome::NotRun | PresentOutcome::Cancelled(_) => None,
        }
    }
}

// How many pixels one band draws, so that the GPU is done with it when the
// next frame comes.
#[derive(Clone, Copy)]
pub(crate) struct Share {
    pixels: u64,
    motion: PageMotion,
    // A band was late, so the share is near what the GPU can do.
    settled: bool,
}

impl Share {
    pub(crate) fn of(pixels: u64) -> Self {
        Self {
            pixels: pixels.max(LEAST_PIXELS),
            motion: PageMotion::Moves,
            settled: false,
        }
    }

    // A band of `pixels` was done when the next frame reached the GPU.
    fn grow(&mut self, pixels: u64) {
        let more = match (self.settled, self.motion) {
            (true, _) => self.pixels / 4,
            (false, PageMotion::Moves) => self.pixels / 2,
            (false, PageMotion::Rests) => self.pixels,
        };
        // The last band of a strip says nothing of a larger one.
        let most = pixels.saturating_mul(2);
        self.pixels = self.pixels.max((self.pixels + more).min(most));
    }

    // A band of `pixels` was at work for `late` frames after its own.
    fn shrink(&mut self, pixels: u64, late: u32) {
        self.settled = true;
        self.pixels = (pixels * 3 / 4 / u64::from(late.max(1))).max(LEAST_PIXELS);
    }

    pub(crate) fn learn(&mut self, band: &Band) {
        if band.late == 0 {
            self.grow(band.pixels);
        } else {
            self.shrink(band.pixels, band.late);
        }
    }

    // The pixels of the next band. A page that starts to move needs the GPU
    // itself.
    pub(crate) fn next(&mut self, motion: PageMotion) -> u64 {
        if (self.motion, motion) == (PageMotion::Rests, PageMotion::Moves) {
            self.pixels = (self.pixels / 2).max(LEAST_PIXELS);
        }
        self.motion = motion;
        self.pixels
    }
}

// Where the next band of a picture of `size` starts.
pub(crate) struct BandPlace {
    size: (u32, u32),
    at: (u32, u32),
}

impl BandPlace {
    pub(crate) fn new(size: (u32, u32)) -> Self {
        Self { size, at: (0, 0) }
    }

    pub(crate) fn is_done(&self) -> bool {
        self.at.1 >= self.size.1
    }

    // The next band of about `pixels`: whole rows, or a part of a strip.
    pub(crate) fn next(&mut self, pixels: u64) -> TargetRect {
        let ((width, height), (x, y)) = (self.size, self.at);
        let left = height - y;
        let strip = left.min(STRIP_ROWS);
        let rows = u32::try_from(pixels / u64::from(width)).unwrap_or(u32::MAX);
        if x == 0 && rows >= strip {
            // The GPU shades two rows at a time.
            let rows = if rows >= left { left } else { rows & !1 };
            self.at = (0, y + rows);
            return (0, y, width, rows);
        }
        let columns = u32::try_from(pixels / u64::from(strip)).unwrap_or(u32::MAX);
        let columns = (columns.max(2) & !1).min(width - x);
        self.at = if x + columns == width {
            (0, y + strip)
        } else {
            (x + columns, y)
        };
        (x, y, columns, strip)
    }
}

#[derive(Default)]
pub(crate) struct Paintings {
    job: Option<Box<Job>>,
    // The last picture of each layer. The one painted last comes last.
    painted: Vec<Painted>,
    // The share of each shader painted so far, by the hash of its source.
    shares: Vec<(u64, Share)>,
    // Whether a capture is drawn, which has no later frame to wait for.
    pub(crate) capturing: bool,
}

impl Paintings {
    #[inline]
    pub(crate) fn at_work(&self) -> bool {
        self.job.is_some()
    }

    pub(crate) fn take_job(&mut self) -> Option<Box<Job>> {
        self.job.take()
    }

    pub(crate) fn put_back(&mut self, job: Box<Job>) {
        self.job = Some(job);
    }

    // Asks for a picture. A running painting ends first. Of the layers that
    // ask in one frame the one painted longest ago comes first.
    pub(crate) fn ask(&mut self, ask: Ask) {
        let goes_on = self.job.as_deref().is_some_and(|job| {
            job.running.is_some() || self.rank(job.ask.node) < self.rank(ask.node)
        });
        if !goes_on {
            self.job = Some(Box::new(Job { ask, running: None }));
        }
    }

    fn rank(&self, node: NodeId) -> Option<usize> {
        self.painted.iter().position(|painted| painted.node == node)
    }

    // The picture that `node` showed last.
    pub(crate) fn painted(&self, node: NodeId) -> Option<Painted> {
        self.rank(node).map(|at| self.painted[at])
    }

    // Notes the new picture of a layer. Returns the key of the one before if
    // no layer shows that one again. A key without a node stands for content
    // that may come back.
    pub(crate) fn keep(&mut self, painted: Painted) -> Option<LayerRasterCacheKey> {
        self.job.take_if(|job| job.ask.key == painted.key);
        let before = self.rank(painted.node).map(|at| self.painted.remove(at));
        if self.painted.len() == MOST_PAINTED {
            self.painted.remove(0);
        }
        self.painted.push(painted);
        before
            .map(|before| before.key)
            .filter(|key| *key != painted.key && key.stable_id().is_some())
    }

    // The share of `source` after its last painting.
    pub(crate) fn share(&self, source: u64) -> Option<Share> {
        let mut shares = self.shares.iter();
        shares
            .find(|(of, _)| *of == source)
            .map(|(_, share)| *share)
    }

    // Keeps the share of `source` for its next painting. Returns whether this
    // was its first one.
    pub(crate) fn keep_share(&mut self, source: u64, share: Share) -> bool {
        let known = self.shares.iter_mut().find(|(of, _)| *of == source);
        if let Some((_, known)) = known {
            *known = share;
            return false;
        }
        self.shares.push((source, share));
        true
    }

    // Drops what a frame asked for that never reached the GPU.
    pub(crate) fn forget_ask(&mut self) {
        self.job.take_if(|job| job.running.is_none());
    }

    pub(crate) fn remove_nodes(&mut self, nodes: &[NodeId]) {
        self.job
            .take_if(|job| nodes.binary_search(&job.ask.node).is_ok());
    }

    // The bytes of the picture at work. The layer cache counts its source.
    pub(crate) fn bytes(&self) -> u64 {
        let running = self.job.as_deref().and_then(|job| job.running.as_ref());
        running.map_or(0, |running| {
            let target = &running.target;
            crate::geometry::offscreen_byte_size(target.width, target.height)
        })
    }
}
