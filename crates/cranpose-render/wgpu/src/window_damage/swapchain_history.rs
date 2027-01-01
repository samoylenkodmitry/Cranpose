use super::{
    Capture, Damage, DamageRects, DamageRectsPool, FrameDamages, FrameWindow, HISTORY, Held,
    PacketDamage, SharedRects, Since,
    captures::{collect, widen},
};
use crate::frame_packet::HeldWindow;

/// The images of a swapchain the history follows.
const IMAGES: usize = 8;

/// The frames a swapchain's images hold: a frame drawn into an image that
/// holds an older frame draws the union of the damages since that frame.
#[derive(Default)]
pub(crate) struct SwapchainHistory {
    surface_epoch: u64,
    /// By image index, the frame the image holds.
    held: [Option<Held>; IMAGES],
    // By image index, the damages of the packets after the frame the image
    // holds, as rects of a frame's damage: taken from the kept damages once
    // that frame is about to leave them, then packet by packet. A Metal layer
    // cycles two of its three drawables while frames keep up and hands out
    // the third once the window server holds both: back after more packets
    // than the damages kept, the third draws these rects, as the kept
    // damages would have drawn them. `None` while the kept damages reach the
    // image's frame, which then costs a frame nothing.
    changed: [Option<Damage>; IMAGES],
    // The packet whose damage `changed` took last, and the first packet of
    // the run up to it that changed nothing: a packet after any of those
    // follows, as one after a still packet the surface showed does.
    last_folded: Option<u64>,
    still_from: u64,
    // By image index, a bit for each image the surface handed out.
    seen: u8,
    // How many images the surface hands out, and whether it handed one out
    // a second time: until it handed out that many, or one twice, the next
    // image may be one it never handed out, which holds no frame.
    images: u32,
    // Whether the surface copies the picture it presented last into an image
    // that holds none: every image but the first then comes with a picture.
    copies: bool,
    cycled: bool,
    // The frames since the surface handed an image out a second time.
    reused: u32,
    /// The frame presented last, when it went into an image the history
    /// follows and holds.
    presented: Option<Held>,
    // What the backdrops of the frame in progress read and write.
    captures: Vec<Capture>,
}

impl SwapchainHistory {
    /// Starts a frame into `image` of the surface of `surface_epoch`: a new
    /// surface's images hold none of the frames before, and an image that
    /// took a copy holds the frame of the image it was copied from.
    pub(crate) fn begin(
        &mut self,
        (surface_epoch, image): (u64, wgpu::SurfaceImage),
        pool: &mut DamageRectsPool,
    ) {
        if surface_epoch != self.surface_epoch {
            self.surface_epoch = surface_epoch;
            self.forget(pool);
        }
        self.copies = image.copies;
        if image.copies && !image.holds_picture() {
            // The surface forgot what its images hold. The window still
            // shows the frame presented last.
            self.forget_images(pool);
        }
        let from = image.copy_of.unwrap_or(image.index) as usize;
        let to = image.index as usize;
        if from == to || from.max(to) >= IMAGES {
            return;
        }
        let held = self.held[from].clone();
        pool.give_held(std::mem::replace(&mut self.held[to], held));
        let changed = self.changed[from].clone();
        if let Some(old) = std::mem::replace(&mut self.changed[to], changed) {
            pool.give_damage(old);
        }
    }

    // Forgets what the images hold and what the window shows, returning
    // render-owned buffers to `pool`.
    pub(crate) fn forget(&mut self, pool: &mut DamageRectsPool) {
        self.forget_images(pool);
        self.last_folded = None;
        pool.give_held(self.presented.take());
    }

    fn forget_images(&mut self, pool: &mut DamageRectsPool) {
        for slot in &mut self.held {
            pool.give_held(slot.take());
        }
        for slot in &mut self.changed {
            if let Some(damage) = slot.take() {
                pool.give_damage(damage);
            }
        }
        self.seen = 0;
        self.cycled = false;
        self.reused = 0;
    }

    // Whether the surface may still hand out an image that holds no frame
    // the history follows: one it never handed out, or one that holds none.
    // A surface may hand an image out again before it handed out all of its
    // images, as a Metal layer that makes its drawables as frames need them
    // does: the history waits for the rest for as many frames as the
    // surface holds images. A surface that copies its last picture into an
    // image without one leaves none for the renderer to fill.
    pub(crate) fn may_hand_out_unknown(&self) -> bool {
        if self.copies {
            return false;
        }
        let images = self.images.min(u8::BITS);
        let unseen = images == 0 || self.seen.count_ones() < images;
        let unknown = self
            .held
            .iter()
            .enumerate()
            .any(|(index, held)| self.seen & (1 << index) != 0 && held.is_none());
        (unseen || unknown) && self.reused < images.max(1)
    }

    // Whether an image the surface handed out holds no frame, or a frame
    // drawn before `frame`.
    pub(crate) fn holds_frame_before(&self, frame: u64) -> bool {
        self.held.iter().enumerate().any(|(index, held)| {
            self.seen & (1 << index) != 0 && held.as_ref().is_none_or(|held| held.frame < frame)
        })
    }

    // Whether `image` comes holding no frame the history follows.
    pub(crate) fn holds_none(&self, image: wgpu::SurfaceImage) -> bool {
        !image.holds_picture()
            || self
                .held
                .get(image.index as usize)
                .and_then(Option::as_ref)
                .is_none()
    }

    // The oldest frame the images the surface handed out hold, and the
    // parts of their frames drawn with stand-ins; `None` while one of them
    // holds none known, or while the next image may be one the surface never
    // handed out.
    pub(crate) fn held(&self, pool: &mut DamageRectsPool) -> Option<HeldWindow> {
        if !self.copies && !self.cycled && self.seen.count_ones() < self.images.min(u8::BITS) {
            return None;
        }
        self.held_images(pool)
    }

    // The next packet can finish the last copy while its successor is
    // already in flight. That successor must cover every older image.
    pub(crate) fn after_copy(
        &self,
        image: Option<wgpu::SurfaceImage>,
        copy: Option<&Held>,
        pool: &mut DamageRectsPool,
    ) -> Option<HeldWindow> {
        if image.is_none() {
            return copy.map(Held::window);
        }
        if self.may_hand_out_unknown() {
            let copy = copy?;
            let images = self.images.min(u8::BITS);
            if self.seen.count_ones() + 1 < images && self.reused + 1 < images {
                return Some(copy.window());
            }
        }
        self.held_images(pool)
    }

    fn held_images(&self, pool: &mut DamageRectsPool) -> Option<HeldWindow> {
        let mut window: Option<HeldWindow> = None;
        for (index, held) in self.held.iter().enumerate() {
            if self.seen & (1 << index) == 0 {
                continue;
            }
            let image = held.as_ref()?.window();
            match &mut window {
                Some(window) => {
                    window.oldest = window.oldest.min(image.oldest);
                    if !image.stand_ins.is_none() {
                        if window.stand_ins.is_none() {
                            window.landings = image.landings;
                        } else if window.landings != image.landings {
                            window.landings = None;
                        }
                    }
                    match (&mut window.stand_ins, image.stand_ins) {
                        (Damage::Part(_), Damage::Part(more)) if more.is_empty() => {}
                        (Damage::Part(parts), Damage::Part(more)) if parts.is_empty() => {
                            *parts = more;
                        }
                        (Damage::Part(parts), Damage::Part(more)) => {
                            if let Some(more) = more.as_rects() {
                                parts.make_mut(pool).add_all(more);
                            }
                        }
                        (stand_ins, _) => {
                            pool.give_damage(std::mem::replace(stand_ins, Damage::Full));
                        }
                    }
                }
                None => window = Some(image),
            }
        }
        window
    }

    fn see(&mut self, image: wgpu::SurfaceImage) {
        self.images = image.images;
        if let Some(bit) = 1u8.checked_shl(image.index) {
            self.cycled |= self.seen & bit != 0;
            self.seen |= bit;
        }
        if self.cycled {
            self.reused = self.reused.saturating_add(1);
        }
    }

    // Whether `frame` draws what the surface shows: the frame presented last
    // on the frame's surface, into an image the history follows, with
    // nothing changed since. Such a frame needs no image and no present. It
    // counts as the one presented last from then on: the damages kept reach
    // back to it, however many still frames follow.
    pub(crate) fn shows(
        &mut self,
        frame: &FrameWindow<'_>,
        damages: &FrameDamages,
        scratch: &mut DamageRects,
    ) -> bool {
        let shows = frame.packet.surface_epoch == self.surface_epoch
            && damages.is_unchanged(self.presented.as_ref(), frame, scratch);
        if shows && let Some(presented) = &mut self.presented {
            presented.frame = frame.packet.frame_id;
        }
        shows
    }

    pub(crate) fn presented_keeps_stand_ins(&self) -> bool {
        self.presented.as_ref().is_some_and(Held::keeps_stand_ins)
    }

    /// What `frame` changes against the frame presented last.
    pub(crate) fn presented_damage(
        &self,
        frame: &FrameWindow<'_>,
        damages: &FrameDamages,
        pool: &mut DamageRectsPool,
    ) -> Since {
        damages.since(self.presented.as_ref(), frame, pool)
    }

    /// What `frame` changes in `image`: the union of the damages since the
    /// frame the image holds, grown by what the frame's backdrops read and
    /// write, as a backdrop over a pixel an earlier frame changed changes
    /// what it writes; with the parts of that frame whose stand-ins it keeps.
    pub(crate) fn changed_since(
        &mut self,
        image: wgpu::SurfaceImage,
        frame: &FrameWindow<'_>,
        damages: &FrameDamages,
        pool: &mut DamageRectsPool,
    ) -> Since {
        let index = image.index as usize;
        let held = self.held.get(index).and_then(Option::as_ref);
        let changed = self
            .changed
            .get(index)
            .and_then(Option::as_ref)
            .unwrap_or(&Damage::Full);
        let mut since =
            damages.since_over(held.filter(|_| image.holds_picture()), frame, changed, pool);
        let Damage::Part(ref mut rects) = since.damage else {
            return since;
        };
        if rects.is_empty() || !frame.packet.root().contains_backdrop() {
            return since;
        }
        self.captures.clear();
        let place = (frame.packet.root_scale, frame.viewport);
        if collect(frame.packet.root(), place, &mut self.captures) {
            widen(&self.captures, rects.make_mut(pool));
            since.damage.settle(frame.viewport, pool);
        } else {
            pool.give_damage(std::mem::replace(&mut since.damage, Damage::Full));
        }
        since
    }

    /// Ends the frame drawn into `image`, which holds `held`: none when the
    /// frame did not draw there whole.
    pub(crate) fn record(
        &mut self,
        image: wgpu::SurfaceImage,
        held: Option<Held>,
        pool: &mut DamageRectsPool,
    ) {
        self.see(image);
        let index = image.index as usize;
        if let (Some(slot), Some(changed)) = (self.held.get_mut(index), self.changed.get_mut(index))
        {
            pool.give_held(std::mem::replace(slot, held.clone()));
            if let Some(old) = changed.take() {
                pool.give_damage(old);
            }
        }
        pool.give_held(std::mem::replace(&mut self.presented, held));
    }

    // Takes the damage of the packet of `frame`, in a window of `viewport`,
    // into what the frame of each image misses, once for each packet: of an
    // image whose frame is about to leave the kept `damages`, the damages
    // since that frame. A packet that does not follow the ones taken leaves
    // them the whole window.
    pub(crate) fn fold(
        &mut self,
        frame: u64,
        damage: &PacketDamage,
        viewport: (u32, u32),
        damages: &FrameDamages,
        pool: &mut DamageRectsPool,
    ) {
        if self.last_folded == Some(frame) {
            return;
        }
        let follows = damage
            .since
            .zip(self.last_folded)
            .is_some_and(|(since, last)| (self.still_from..=last).contains(&since));
        if !follows || !damage.damage.is_none() {
            self.still_from = frame;
        }
        self.last_folded = Some(frame);
        for (changed, held) in self.changed.iter_mut().zip(&self.held) {
            let Some(held) = held else {
                continue;
            };
            match changed {
                Some(changed) if follows => changed.add(&damage.damage, viewport, pool),
                Some(changed) => pool.give_damage(std::mem::replace(changed, Damage::Full)),
                None if frame.saturating_sub(held.frame) + 1 >= HISTORY as u64 => {
                    let mut buf = pool.take();
                    *changed = Some(
                        match damages.union_back(
                            frame,
                            held.frame,
                            std::sync::Arc::get_mut(&mut buf)
                                .expect("pooled rects buffer is uniquely owned")
                                .rects_mut(),
                        ) {
                            Ok(()) => {
                                let part = if buf.is_empty() {
                                    pool.give(buf);
                                    SharedRects::EMPTY
                                } else {
                                    SharedRects::from_arc(buf)
                                };
                                let mut kept = Damage::Part(part);
                                kept.settle(viewport, pool);
                                kept
                            }
                            Err(_) => {
                                pool.give(buf);
                                Damage::Full
                            }
                        },
                    );
                }
                None => {}
            }
        }
    }
}
