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
        atomic::{AtomicUsize, Ordering},
    },
};

use cranpose_core::NodeId;
use cranpose_render_common::raster_cache::LayerRasterCacheKey;
use cranpose_shader_passes::DrawBands;
use cranpose_ui_graphics::RuntimeShader;
use web_time::Instant;

use crate::{effect_renderer::PaintingDraw, frame::DeviceRect, offscreen::OffscreenTarget};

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
    pub(crate) bands: Box<dyn DrawBands>,
    // How many bands the GPU got.
    pub(crate) given: usize,
    // The end of the last frame that sized them.
    pub(crate) turned: Instant,
    done: Arc<AtomicUsize>,
}

impl Running {
    pub(crate) fn new(
        target: Rc<OffscreenTarget>,
        draw: PaintingDraw,
        bands: Box<dyn DrawBands>,
    ) -> Self {
        Self {
            target,
            draw,
            bands,
            given: 0,
            turned: Instant::now(),
            done: Arc::default(),
        }
    }

    pub(crate) fn band_submitted(&mut self, queue: &wgpu::Queue) {
        self.given += 1;
        let done = Arc::clone(&self.done);
        queue.on_submitted_work_done(move || {
            done.fetch_add(1, Ordering::Release);
        });
    }

    // How many bands the GPU is not done with, as far as the last poll found.
    pub(crate) fn at_work(&self) -> usize {
        self.given - self.done.load(Ordering::Acquire)
    }
}

#[derive(Default)]
pub(crate) struct Paintings {
    job: Option<Box<Job>>,
    // The last picture of each layer. The one painted last comes last.
    painted: Vec<Painted>,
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
