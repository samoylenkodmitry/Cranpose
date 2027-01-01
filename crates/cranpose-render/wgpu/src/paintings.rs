// The outputs of heavy shaders, which the GPU draws in bands between the frames
// while the page goes on.
//
// A layer asks for its picture in a frame. After that frame its painting
// starts, and the layer shows its last picture until the new one is whole. One
// painting runs at a time and always ends. The next one starts from what the
// page shows by then.

use std::{rc::Rc, sync::Arc};

use cranpose_core::NodeId;
use cranpose_render_common::raster_cache::LayerRasterCacheKey;
use cranpose_ui_graphics::RuntimeShader;
use web_time::Duration;

use crate::{band_painter::BandPainter, frame::DeviceRect, offscreen::OffscreenTarget};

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
    pub(crate) painter: BandPainter,
    // How many of its bands the statistics of the frames hold.
    pub(crate) counted: u32,
}

#[derive(Default)]
pub(crate) struct Paintings {
    job: Option<Box<Job>>,
    // The last picture of each layer. The one painted last comes last.
    painted: Vec<Painted>,
    // Whether the frame drew the scene update that the page showed before.
    pub(crate) same_scene: bool,
    // Whether a capture is drawn, which has no later frame to wait for.
    pub(crate) capturing: bool,
    // For how long the heavy effects that the frame draws whole keep the GPU.
    pub(crate) drawn_whole: Duration,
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

    // Notes the new picture of a layer, which leaves one at work without a use.
    // Returns the key of the one before if no layer shows that one again. A key
    // without a node stands for content that may come back.
    pub(crate) fn keep(&mut self, painted: Painted) -> Option<LayerRasterCacheKey> {
        self.job.take_if(|job| job.ask.node == painted.node);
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
        let removed = |node: NodeId| nodes.binary_search(&node).is_ok();
        self.job.take_if(|job| removed(job.ask.node));
        self.painted.retain(|painted| !removed(painted.node));
    }

    // The keys of the last pictures.
    pub(crate) fn pictures(&self) -> impl Iterator<Item = &LayerRasterCacheKey> {
        self.painted.iter().map(|painted| &painted.key)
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
