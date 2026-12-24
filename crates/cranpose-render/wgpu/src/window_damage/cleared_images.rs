use super::{
    COPY_LIMIT, CopyLimit, Damage, DamageRectsPool, DeviceRect, FIRST_COPY_LIMIT, FrameDamages,
    FrameWindow, Held, OwnSake, SWAPCHAIN_COPY_LIMIT, Since,
};
use crate::{draw_pass::op_draw_bounds, scene::DrawOpKind, scenes::SceneView};

// The frames drawn into presentable images whose pixels the renderer does
// not know: images that come cleared, and the images a swapchain hands out
// while one may come holding no frame. From the first frame that changes a
// small part of a page past `COPY_LIMIT`, the composition target keeps the
// frame, draws only what changes, and is copied whole into each image. It
// keeps the first frame of a page past `FIRST_COPY_LIMIT` too, and on a
// swapchain that of a page past `SWAPCHAIN_COPY_LIMIT`, for the images that
// hold none. The first frame that changes most of the window draws straight
// into its image again and lets the target go.
#[derive(Default)]
pub(crate) struct ClearedImages {
    /// The frame drawn straight into an image last.
    pub(crate) kept: Option<Held>,
    /// Whether the composition target keeps the frame for these images.
    pub(crate) copied: bool,
    // The frame that `catches_up`, while the composition target keeps it for
    // the swapchain images that hold a frame from before it: each such image
    // takes the copy instead of drawing the window again.
    pub(crate) catch_up_from: Option<u64>,
}

impl ClearedImages {
    /// What `frame`, drawn straight into an image, changes against the frame
    /// before; and whether the composition target is to keep a copy of it.
    pub(crate) fn damage(
        &mut self,
        damages: &FrameDamages,
        frame: &FrameWindow<'_>,
        pool: &mut DamageRectsPool,
    ) -> (Since, bool) {
        let since = self.copied_damage(damages, self.kept.as_ref(), frame, pool);
        // The first picture of a start waits for no copy, which a page that
        // then holds still never reads. The next frame takes one if it needs
        // it, unless the page is too heavy to draw whole a second time.
        let first = since.own_sake == Some(OwnSake::NoFrame);
        let keeping = keeps_copy(&since, frame) && !(first && FIRST_COPY_LIMIT.exceeds(frame));
        (since, keeping)
    }

    /// What `frame`, drawn into the composition target that keeps the frame
    /// before for these images, changes there; a frame below [`COPY_LIMIT`]
    /// costs less drawn whole, unless its packet holds the draws of a part of
    /// the window only.
    pub(crate) fn copied_damage(
        &self,
        damages: &FrameDamages,
        kept: Option<&Held>,
        frame: &FrameWindow<'_>,
        pool: &mut DamageRectsPool,
    ) -> Since {
        whole_when_lighter(damages.since(kept, frame, pool), frame, pool)
    }

    // Whether the composition target is to keep a copy of `frame`, which
    // changes `since` against the frame before, for the other images of its
    // swapchain. The copy of a frame drawn whole for its image's sake, the
    // first one or one over stand-ins after a landing, pays only when the next
    // frames change a part of the window, which that frame cannot tell.
    pub(crate) fn swapchain_keeps_copy(since: &Since, frame: &FrameWindow<'_>) -> bool {
        if since.own_sake.is_some() {
            !SWAPCHAIN_COPY_LIMIT.exceeds(frame)
        } else {
            keeps_copy(since, frame)
        }
    }

    // Whether it is to keep one of `frame` because that draws over stand-ins
    // once a pipeline landed: the images that hold a frame from before the
    // landing would each draw the window again.
    pub(crate) fn catches_up(since: &Since, frame: &FrameWindow<'_>) -> bool {
        since.own_sake == Some(OwnSake::StandIns) && Self::swapchain_keeps_copy(since, frame)
    }

    /// Hands the frame just copied into the composition target to the
    /// target's `kept`. Over a frame drawn whole with a stand-in, the frame
    /// after the next landing draws whole into the target.
    pub(crate) fn hand_over(&mut self, target: &mut Option<Held>, pool: &mut DamageRectsPool) {
        pool.give_held(std::mem::replace(target, self.kept.take()));
        self.copied = true;
    }

    /// Takes back the frame the composition target kept, which goes: frames
    /// draw straight into their images again.
    pub(crate) fn take_back(&mut self, target: &mut Option<Held>, pool: &mut DamageRectsPool) {
        pool.give_held(std::mem::replace(&mut self.kept, target.take()));
        self.let_go();
    }

    // Ends the composition target's copy for these images.
    pub(crate) fn let_go(&mut self) {
        self.copied = false;
        self.catch_up_from = None;
    }
}

// `since`, or the whole window for a frame below COPY_LIMIT: it costs less
// drawn whole than copied, unless its packet holds the draws of a part of
// the window only.
pub(crate) fn whole_when_lighter(
    mut since: Since,
    frame: &FrameWindow<'_>,
    pool: &mut DamageRectsPool,
) -> Since {
    if matches!(since.damage, Damage::Part(_))
        && frame.packet.culled.is_none()
        && COPY_LIMIT.exceeds(frame)
    {
        pool.give_damage(std::mem::replace(&mut since.damage, Damage::Full));
    }
    since
}

// Whether the composition target keeps a copy of `frame` for images whose
// pixels the renderer does not know, the frame changing `since` against the
// frame before, as `whole_when_lighter` has it: it changes a small part of
// a page that costs more drawn whole than copied, or it draws such a page
// whole for its target's sake, over stand-ins once a pipeline landed: each
// image that follows would otherwise take the whole window again.
pub(crate) fn keeps_copy(since: &Since, frame: &FrameWindow<'_>) -> bool {
    match &since.damage {
        Damage::Part(_) => true,
        Damage::Full => since.own_sake.is_some() && !COPY_LIMIT.exceeds(frame),
        Damage::Skipped => false,
    }
}

impl CopyLimit {
    // Whether `frame` has fewer draw items and covers fewer pixels.
    fn exceeds(self, frame: &FrameWindow<'_>) -> bool {
        let (width, height) = frame.viewport;
        let window = DeviceRect {
            x: 0.0,
            y: 0.0,
            width: width as f32,
            height: height as f32,
        };
        let mut budget = WholeBudget {
            window,
            scale: frame.packet.root_scale,
            item_limit: self.items,
            area_limit: self.windows * window.width * window.height,
            covered: 0.0,
            items: 0,
        };
        budget.layer_fits(frame.packet.root())
            && frame
                .packet
                .overlay()
                .is_none_or(|overlay| budget.layer_fits(overlay))
    }
}

struct WholeBudget {
    window: DeviceRect,
    scale: f32,
    item_limit: usize,
    area_limit: f32,
    covered: f32,
    items: usize,
}

impl WholeBudget {
    fn area(&self, rect: cranpose_ui_graphics::Rect) -> f32 {
        DeviceRect::from_logical(rect, self.scale)
            .intersect(self.window)
            .map_or(0.0, |rect| rect.width * rect.height)
    }

    fn layer_fits(&mut self, layer: SceneView<'_>) -> bool {
        self.items = self
            .items
            .saturating_add(layer.draw_ops().len())
            .saturating_add(layer.children().len());
        if self.items >= self.item_limit {
            return false;
        }
        for op in layer.draw_ops() {
            let extra = match op.kind() {
                DrawOpKind::Run(index) => {
                    (layer.run(index).record_count() as usize).saturating_sub(1)
                }
                DrawOpKind::RetainedChunk(index) => {
                    (layer.retained_chunk(index).item_count as usize).saturating_sub(1)
                }
                _ => 0,
            };
            if extra > 0 {
                self.items = self.items.saturating_add(extra);
                if self.items >= self.item_limit {
                    return false;
                }
            }
            if let Some(rect) = op_draw_bounds(layer, *op, self.scale) {
                self.covered += self.area(rect);
                if self.covered >= self.area_limit {
                    return false;
                }
            }
        }
        for child in layer.children() {
            self.covered += self.area(child.transform.bounds_for_rect(child.local_bounds));
            if self.covered >= self.area_limit || !self.count_items(layer.content(child)) {
                return false;
            }
        }
        true
    }

    fn count_items(&mut self, layer: SceneView<'_>) -> bool {
        self.items = self
            .items
            .saturating_add(layer.draw_ops().len())
            .saturating_add(layer.children().len());
        if self.items >= self.item_limit {
            return false;
        }
        for run in layer.runs() {
            let extra = (run.record_count() as usize).saturating_sub(1);
            self.items = self.items.saturating_add(extra);
            if self.items >= self.item_limit {
                return false;
            }
        }
        for child in layer.children() {
            if !self.count_items(layer.content(child)) {
                return false;
            }
        }
        true
    }
}
