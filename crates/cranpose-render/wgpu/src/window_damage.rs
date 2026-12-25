//! The window pixels a frame changes against the frame a target holds. A
//! packet carries the pixels its frame changes against the packet before
//! it; the renderer keeps the damages of the packets it took last, and a
//! target that holds an older frame draws their union since.

use super::DeviceRect;
use crate::{
    frame_packet::{FramePacket, HeldWindow},
    geometry::snap_delta_for_anchor,
    gpu_stats::{FrameDamage, WindowRects},
    scene::SnapAnchor,
};

#[path = "window_damage/captures.rs"]
mod captures;
pub(crate) use captures::{Capture, collect as collect_captures, widen};
#[path = "window_damage/cleared_images.rs"]
mod cleared_images;
pub(crate) use cleared_images::{ClearedImages, keeps_copy, whole_when_lighter};
#[path = "window_damage/damage_rects.rs"]
mod damage_rects;
pub(crate) use damage_rects::{
    DamageRects, DamageRectsPool, DamageRun, MAX_DAMAGE_RECTS, OwnedRects, PoolOwner, SharedRects,
};
#[path = "window_damage/swapchain_history.rs"]
mod swapchain_history;
pub(crate) use swapchain_history::SwapchainHistory;

// The share of the window past which a frame draws all of it. A part
// costs more a pixel than the whole: its walk tests each record against
// the parts, its draws break into batches at them, and an image that comes
// cleared takes a copy of the kept frame. Measured on an Apple M3: the
// patchwork's frames at tier 17 that change 29 to 49% of the window draw
// in 8.5 ms in parts and in 12.7 ms whole. The gauntlet's frames at tier
// 16 that change 87 to 93% cost 1.1 to 1.7 ms more CPU and 1.5 ms more
// wait in a part than whole.
pub(crate) const FULL_SHARE: f32 = 0.5;
// What a frame draws, at either limit of which a composition copy of it is
// kept for the images that do not hold it.
#[derive(Clone, Copy)]
struct CopyLimit {
    // Shape records, texts, images, shadows and composited children.
    items: usize,
    // The windows of pixels the draws cover.
    windows: f32,
}

// Past it a frame costs more drawn whole into an unseen or cleared image
// than copied there: the copy reads one window and writes one.
const COPY_LIMIT: CopyLimit = CopyLimit {
    items: 128,
    windows: 2.0,
};
// Past it a frame drawn whole for the sake of its swapchain image is copied
// for the other images, a window of memory more. Below it each of them draws
// the page whole. On the Mi TV Stick that costs a page of 432 items over 4.4
// windows no frame and one of 805 items over 4.5 windows two.
const SWAPCHAIN_COPY_LIMIT: CopyLimit = CopyLimit {
    items: 512,
    windows: 5.0,
};
// Past it a start keeps a copy of its first frame for images that come
// cleared, for which the first picture waits. Below it the second frame that
// changes a part of the page draws it whole again. In Chrome on a Mate 20 X the
// copy takes 17 ms, as long as the page's thread takes for 6,000 items.
const FIRST_COPY_LIMIT: CopyLimit = CopyLimit {
    items: 6000,
    windows: f32::INFINITY,
};
/// The packets back whose damages the renderer keeps.
const HISTORY: usize = 8;

/// What a frame changes against the frame before.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Damage {
    /// Only the window pixels of these rects; none when no pixel changes.
    Part(SharedRects),
    /// Recent frames changed most of the window, so this one skipped working
    /// out what it changes.
    Skipped,
    /// The whole window: the frame before is not known, or the frame changes
    /// most of it.
    Full,
}

impl Damage {
    // No pixel.
    pub(crate) const NONE: Self = Self::Part(SharedRects::EMPTY);

    // Whether the damage holds no pixel.
    pub(crate) fn is_none(&self) -> bool {
        matches!(self, Self::Part(rects) if rects.is_empty())
    }

    // Takes in the pixels `other` changes too, in a window of `viewport`.
    pub(crate) fn add(&mut self, other: &Self, viewport: (u32, u32), pool: &mut DamageRectsPool) {
        match (&mut *self, other) {
            (Self::Part(_), Self::Part(more)) if more.is_empty() => {}
            (Self::Part(rects), Self::Part(more)) if rects.is_empty() => {
                *rects = more.clone_for_owner(pool);
                self.settle(viewport, pool);
            }
            (Self::Part(rects), Self::Part(more)) => {
                if let Some(more) = more.as_rects() {
                    rects.make_mut(pool).add_all(more);
                }
                self.settle(viewport, pool);
            }
            (Self::Full, _) | (_, Self::Full) => {
                pool.give_damage(std::mem::replace(self, Self::Full));
            }
            (Self::Skipped, _) | (_, Self::Skipped) => {
                pool.give_damage(std::mem::replace(self, Self::Skipped));
            }
        }
    }

    // Cuts a part to a window of `viewport`, or takes the whole window for
    // a part past [`FULL_SHARE`] of it.
    pub(crate) fn settle(&mut self, viewport: (u32, u32), pool: &mut DamageRectsPool) {
        let Self::Part(rects) = self else {
            return;
        };
        if rects.is_empty() {
            return;
        }
        let window = window_rect(viewport);
        if rects
            .as_slice()
            .iter()
            .any(|rect| rect.intersect(window) != Some(*rect))
        {
            rects.make_mut(pool).keep_within(window);
            if rects.is_empty() {
                pool.give_shared(std::mem::replace(rects, SharedRects::EMPTY));
                return;
            }
        }
        if self.takes_most_of(viewport) {
            pool.give_damage(std::mem::replace(self, Self::Full));
        }
    }

    // Whether the damage takes more than [`FULL_SHARE`] of a window of
    // `viewport`: a part past it, or a damage that is no part.
    pub(crate) fn takes_most_of(&self, viewport: (u32, u32)) -> bool {
        let Self::Part(rects) = self else {
            return true;
        };
        let window = window_rect(viewport);
        rects.pixels() > FULL_SHARE * window.width * window.height
    }

    /// What of the page a frame with this damage draws.
    pub(crate) fn repaint(&self) -> Repaint {
        match self {
            Self::Skipped | Self::Full => Repaint::Whole,
            Self::Part(rects) if rects.is_empty() => Repaint::Nothing,
            Self::Part(rects) => Repaint::Window(rects.clone()),
        }
    }

    // Moves this damage into a `Repaint` without bumping refcounts.
    pub(crate) fn into_repaint(self) -> Repaint {
        match self {
            Self::Skipped | Self::Full => Repaint::Whole,
            Self::Part(rects) if rects.is_empty() => Repaint::Nothing,
            Self::Part(rects) => Repaint::Window(rects),
        }
    }

    pub(crate) fn into_unique_producer_arc(self) -> Option<std::sync::Arc<OwnedRects>> {
        match self {
            Self::Part(rects) => rects.into_unique_arc(PoolOwner::Producer),
            Self::Skipped | Self::Full => None,
        }
    }

    // The damage as a frame's statistics report it.
    pub(crate) fn stats(&self) -> FrameDamage {
        match self {
            Self::Skipped => FrameDamage::Skipped,
            Self::Full => FrameDamage::Full,
            Self::Part(rects) => {
                let mut window = WindowRects::default();
                let px = |value: f32| value as u32;
                for rect in rects.as_slice() {
                    window.push([px(rect.x), px(rect.y), px(rect.width), px(rect.height)]);
                }
                FrameDamage::Part(window)
            }
        }
    }
}

/// What of the page a frame draws.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Repaint {
    Whole,
    /// Only these rects inside the page; the rest keeps the frame before's
    /// pixels.
    Window(SharedRects),
    /// Nothing: the page holds the frame already.
    Nothing,
}

impl Repaint {
    // Whether every pixel the frame draws lies in one of the rects of
    // `region`.
    pub(crate) fn within(&self, region: &SharedRects) -> bool {
        match self {
            Self::Whole => false,
            Self::Window(rects) => rects.as_rects().is_none_or(|rects| region.covers(rects)),
            Self::Nothing => true,
        }
    }

    /// The pixels the frame draws of a page of `viewport`.
    pub(crate) fn pixels(&self, (width, height): (u32, u32)) -> u64 {
        match self {
            Self::Whole => u64::from(width) * u64::from(height),
            Self::Window(rects) => rects.pixels() as u64,
            Self::Nothing => 0,
        }
    }
}

/// A swapchain image a frame draws into, as the surface handed it out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PresentedImage {
    pub(crate) index: u32,
    /// Whether it holds what it last presented.
    pub(crate) kept: bool,
    // How many images the surface hands out.
    pub(crate) images: u32,
}

/// What the renderer knows of the pixels a presentable image holds when a
/// frame draws into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImageContent {
    /// A texture the caller hands in, drawn whole.
    Untracked,
    /// A swapchain image its surface tells apart from the others.
    Numbered(PresentedImage),
    /// An image of a surface that hands every image out cleared, as a
    /// WebGPU canvas does.
    Cleared,
}

impl ImageContent {
    /// What `frame` holds: a surface that does not tell its images apart
    /// hands them out cleared.
    pub(crate) fn of(frame: &wgpu::SurfaceTexture) -> Self {
        frame.image().map_or(Self::Cleared, |image| {
            Self::Numbered(PresentedImage {
                index: image.index,
                kept: image.kept,
                images: image.images,
            })
        })
    }
}

/// What a frame draws into the window.
pub(crate) struct FrameWindow<'a> {
    pub(crate) packet: &'a FramePacket,
    pub(crate) viewport: (u32, u32),
    /// What every pixel depends on besides the scene, hashed: the clear
    /// colour, the glyph atlas and the debug switches.
    pub(crate) setting: u64,
    // How many times pipelines a draw may stand in for landed: a stand-in
    // drawn at the same count draws the same pixels.
    pub(crate) landings: u64,
}

impl Held {
    // The frame held with `stand_ins` drawn with stand-ins besides the parts
    // it holds already, which a frame drawn over it after a landing draws
    // again: the whole window when it may show one anywhere.
    pub(crate) fn with_stand_ins(mut self, stand_ins: &Damage, pool: &mut DamageRectsPool) -> Self {
        self.stand_ins.add(stand_ins, self.viewport, pool);
        self
    }

    // The frame held with its stand-ins drawing `pixels`.
    pub(crate) fn with_stand_in_pixels(self, pixels: StandInPixels) -> Self {
        Self {
            stand_in_pixels: pixels,
            ..self
        }
    }

    pub(crate) fn into_stand_ins(self) -> Damage {
        self.stand_ins
    }

    // What a window whose one target holds this frame holds: with the parts
    // a frame after a landing draws again.
    pub(crate) fn window(&self) -> HeldWindow {
        HeldWindow {
            oldest: self.frame,
            stand_ins: match self.stand_in_pixels {
                StandInPixels::Final => Damage::NONE,
                StandInPixels::Interim => self.stand_ins.clone(),
            },
            landings: Some(self.landings),
        }
    }
    pub(crate) fn keeps_stand_ins(&self) -> bool {
        self.stand_in_pixels != StandInPixels::Final || !self.stand_ins.is_none()
    }
}

// What the parts of a held frame drawn in place of their pipelines show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StandInPixels {
    // The pipelines' own pixels: a general or universal pipeline draws the
    // bytes of the specialization it stands in for, and a landing leaves
    // them as they are.
    Final,
    // Other pixels, a placeholder's, fallback triangles' or an instant
    // draw's, or kept layers that may hold them: a frame after a landing
    // draws them again.
    Interim,
}

// How many stand-ins the frames drew so far, and where this frame's log of
// pending pipelines stood at that point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StandInMark {
    pub(crate) count: u64,
    pub(crate) pipelines_len: usize,
    pub(crate) skipped_len: usize,
}

impl FrameWindow<'_> {
    /// The frame as a target holds it once drawn.
    pub(crate) fn held(&self) -> Held {
        Held {
            frame: self.packet.frame_id,
            setting: self.setting,
            viewport: self.viewport,
            landings: self.landings,
            stand_ins: Damage::NONE,
            stand_in_pixels: StandInPixels::Interim,
        }
    }
}

/// What a packet's frame changes against the packet before it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PacketDamage {
    /// The packet the damage is against; `None` when the frame changes
    /// against no packet a target may hold.
    pub(crate) since: Option<u64>,
    pub(crate) damage: Damage,
}

impl PacketDamage {
    /// A frame that changes the whole window.
    pub(crate) const WHOLE: Self = Self {
        since: None,
        damage: Damage::Full,
    };
}

/// The frame a target's pixels hold, drawn whole of the scene.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Held {
    frame: u64,
    setting: u64,
    viewport: (u32, u32),
    // The landings counted when the frame was drawn.
    landings: u64,
    // The parts drawn with stand-ins while pipelines compiled, or over kept
    // layers that may hold them; the whole window for a frame drawn whole.
    stand_ins: Damage,
    stand_in_pixels: StandInPixels,
}

/// What a frame changes in a target, and whether a frame between, which
/// knew no frame before it, drew whole: such a frame is the one later frames
/// compare with, not a change of most of the window.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Since {
    pub(crate) damage: Damage,
    pub(crate) baseline: bool,
    // Why the frame draws whole for the target's sake, whatever it changes.
    pub(crate) own_sake: Option<OwnSake>,
    // The parts of the target's frame drawn with stand-ins that the frame
    // leaves as they are: no pipeline landed since that frame.
    pub(crate) stand_ins: Damage,
}

// Why a frame draws the whole window for its target's sake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OwnSake {
    // The target holds no frame.
    NoFrame,
    // The frame the target holds may show a stand-in anywhere.
    StandIns,
}

// A candidate packet at the head of a history walk, passed by reference so
// callers inspect its repaint without mutating `FrameDamages`.
pub(crate) struct HeadDamage<'a> {
    pub(crate) frame: u64,
    pub(crate) since: Option<u64>,
    pub(crate) part: &'a DamageRects,
}

/// The damages of the packets the renderer took last, by frame.
#[derive(Default)]
pub(crate) struct FrameDamages {
    entries: [Option<(u64, PacketDamage)>; HISTORY],
}

impl FrameDamages {
    // The entry that holds the damage of `frame`, or of a frame `HISTORY`
    // frames apart.
    fn slot(frame: u64) -> usize {
        (frame % HISTORY as u64) as usize
    }

    fn noted(&self, frame: u64) -> Option<&PacketDamage> {
        self.entries[Self::slot(frame)]
            .as_ref()
            .filter(|(noted, _)| *noted == frame)
            .map(|(_, damage)| damage)
    }

    // Keeps the damage of the packet of `frame`, returning any displaced entry
    // so its damage buffer can be recycled. Noting the same `frame` again is a
    // no-op so an early `shows` check followed by `render` does not lose the
    // displaced buffer.
    pub(crate) fn note(&mut self, frame: u64, damage: &PacketDamage) -> Option<PacketDamage> {
        let slot = &mut self.entries[Self::slot(frame)];
        if slot.as_ref().is_some_and(|(noted, _)| *noted == frame) {
            return None;
        }
        slot.replace((frame, damage.clone()))
            .map(|(_, displaced)| displaced)
    }

    // Whether `frame` changes nothing against `held`, using `scratch` with no
    // pool allocations.
    pub(crate) fn is_unchanged(
        &self,
        held: Option<&Held>,
        frame: &FrameWindow<'_>,
        scratch: &mut DamageRects,
    ) -> bool {
        if self
            .noted(frame.packet.frame_id)
            .is_some_and(|packet| packet.damage == Damage::Skipped)
        {
            return false;
        }
        let Some(held) = held else {
            return false;
        };
        let stand_ins_redraw = held.landings != frame.landings
            && held.stand_in_pixels != StandInPixels::Final
            && !held.stand_ins.is_none();
        if stand_ins_redraw || (held.setting, held.viewport) != (frame.setting, frame.viewport) {
            return false;
        }
        let frame_id = frame.packet.frame_id;
        if let Some(packet) = self.noted(frame_id)
            && packet.since == Some(held.frame)
        {
            return packet.damage.is_none();
        }
        self.union_back(frame_id, held.frame, scratch).is_ok() && scratch.is_empty()
    }

    /// What `frame` changes in a target that holds `held`: the damages since
    /// the held one and, after a landing, its parts drawn with stand-ins; the
    /// whole window when the target holds none, one of another setting, one
    /// that may show a stand-in anywhere after a landing, or no known damage.
    pub(crate) fn since(
        &self,
        held: Option<&Held>,
        frame: &FrameWindow<'_>,
        pool: &mut DamageRectsPool,
    ) -> Since {
        self.since_over(held, frame, &Damage::Full, pool)
    }

    // `since` for a target that knows what changed since the frame it holds,
    // `folded` packet by packet: it takes that when the packets back to its
    // frame are no longer kept.
    pub(crate) fn since_over(
        &self,
        held: Option<&Held>,
        frame: &FrameWindow<'_>,
        folded: &Damage,
        pool: &mut DamageRectsPool,
    ) -> Since {
        let changed = |damage| Since {
            damage,
            baseline: false,
            own_sake: None,
            stand_ins: Damage::NONE,
        };
        if self
            .noted(frame.packet.frame_id)
            .is_some_and(|packet| packet.damage == Damage::Skipped)
        {
            return changed(Damage::Skipped);
        }
        // A target that holds no frame, or one that may show a stand-in
        // anywhere, takes the frame whole for its own sake.
        let own_sake = |own_sake| Since {
            own_sake: Some(own_sake),
            ..changed(Damage::Full)
        };
        let Some(held) = held else {
            return own_sake(OwnSake::NoFrame);
        };
        // A stand-in drawn again before a landing draws the same pixels: the
        // frame keeps the held frame's stand-ins until one.
        let (redrawn, kept) = match &held.stand_ins {
            _ if held.stand_in_pixels == StandInPixels::Final => (SharedRects::EMPTY, Damage::NONE),
            _ if held.landings == frame.landings => (SharedRects::EMPTY, held.stand_ins.clone()),
            Damage::Part(stand_ins) => (stand_ins.clone(), Damage::NONE),
            _ => return own_sake(OwnSake::StandIns),
        };
        if (held.setting, held.viewport) != (frame.setting, frame.viewport) {
            return changed(Damage::Full);
        }
        match self.collect_since_rects(frame.packet.frame_id, held.frame, folded, &redrawn, pool) {
            Ok(part) => Since {
                stand_ins: kept,
                ..changed(Damage::Part(part))
            },
            Err(no_part) => Since {
                baseline: no_part == NoPart::Baseline,
                ..changed(Damage::Full)
            },
        }
    }

    fn collect_since_rects(
        &self,
        frame_id: u64,
        held_frame: u64,
        folded: &Damage,
        redrawn: &SharedRects,
        pool: &mut DamageRectsPool,
    ) -> Result<SharedRects, NoPart> {
        // Single-frame fast path: when `frame_id` follows `held_frame` directly
        // (or across unchanged empty frames) and no stand-ins redraw, share the
        // noted `SharedRects` without copying or taking a render buffer.
        if redrawn.is_empty()
            && let Some(packet) = self.noted(frame_id)
            && let Damage::Part(part) = &packet.damage
        {
            let mut cursor = packet.since;
            for _ in 0..HISTORY {
                if cursor == Some(held_frame) {
                    return Ok(part.clone());
                }
                match cursor.and_then(|id| self.noted(id)) {
                    Some(PacketDamage {
                        since,
                        damage: Damage::Part(changed),
                    }) if changed.is_empty() => cursor = *since,
                    _ => break,
                }
            }
        }
        let mut buf = pool.take();
        let union = std::sync::Arc::get_mut(&mut buf)
            .expect("pooled rects buffer is uniquely owned")
            .rects_mut();
        match (self.union_back(frame_id, held_frame, union), folded) {
            (Ok(()), _) => {}
            (Err(NoPart::Unknown), Damage::Part(rects)) => {
                if let Some(rects) = rects.as_rects() {
                    union.assign(rects);
                }
            }
            (Err(no_part), _) => {
                pool.give(buf);
                return Err(no_part);
            }
        }
        if let Some(redrawn) = redrawn.as_rects() {
            union.add_all(redrawn);
        }
        if union.is_empty() {
            pool.give(buf);
            Ok(SharedRects::EMPTY)
        } else {
            Ok(SharedRects::from_arc(buf))
        }
    }

    // Writes into `union` the union of the damages of the packets from `at`
    // back to the one after `held`; why they make no part of the window when
    // one of them is not a part.
    pub(crate) fn union_back(
        &self,
        at: u64,
        held: u64,
        union: &mut DamageRects,
    ) -> Result<(), NoPart> {
        self.union_back_with(at, None, held, union)
    }

    // `union_back`, optionally overriding the head frame with `head` so callers
    // can inspect a candidate packet's repaint without mutating `self`.
    pub(crate) fn union_back_with(
        &self,
        at: u64,
        head: Option<&HeadDamage<'_>>,
        held: u64,
        union: &mut DamageRects,
    ) -> Result<(), NoPart> {
        // A frame that changed nothing against the one before is that one.
        let mut held_frame = held;
        for _ in 0..HISTORY {
            match self.noted(held_frame) {
                Some(PacketDamage {
                    since: Some(since),
                    damage: Damage::Part(changed),
                }) if changed.is_empty() => held_frame = *since,
                _ => break,
            }
        }
        union.clear();
        let mut at = at;
        for _ in 0..=HISTORY {
            if at == held_frame || at == held {
                return Ok(());
            }
            if let Some(head) = head.filter(|head| head.frame == at) {
                let Some(since) = head.since else {
                    return Err(NoPart::Baseline);
                };
                union.add_all(head.part);
                at = since;
                continue;
            }
            let Some(packet) = self.noted(at) else {
                return Err(NoPart::Unknown);
            };
            let Some(since) = packet.since else {
                return Err(NoPart::Baseline);
            };
            let Damage::Part(part) = &packet.damage else {
                return Err(NoPart::Unknown);
            };
            if let Some(part) = part.as_rects() {
                union.add_all(part);
            }
            at = since;
        }
        Err(NoPart::Unknown)
    }
}

// Why the damages back to a held frame make no part of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoPart {
    // A frame between knew no frame before it and drew whole: the frames
    // after it compare with it.
    Baseline,
    // A damage is not known, or it is not a part of the window.
    Unknown,
}

pub(crate) fn snap_delta(anchor: Option<SnapAnchor>, scale: f32) -> cranpose_ui_graphics::Point {
    anchor.map_or_default(|anchor| snap_delta_for_anchor(anchor, scale))
}

pub(crate) fn window_rect((width, height): (u32, u32)) -> DeviceRect {
    DeviceRect {
        x: 0.0,
        y: 0.0,
        width: width as f32,
        height: height as f32,
    }
}
