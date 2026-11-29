// The window packets a producer built last: what each changed, the one the
// next changes against, and the oldest one the window's targets hold, which
// a window walk culls against with the parts they draw again.

use cranpose_render_common::scene_store::SceneVersion;

use crate::{
    frame::{Damage, DamageRects, DamageRectsPool, FrameDamages, HeadDamage, PacketDamage},
    frame_packet::HeldWindow,
};

// What a packet draws: two packets of the same draw the same frame.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct PacketDraws {
    pub(crate) scene: SceneVersion,
    pub(crate) overlay: SceneVersion,
    pub(crate) viewport: (u32, u32),
    pub(crate) root_scale: u32,
    pub(crate) transparent: bool,
}

#[derive(Default)]
pub(crate) struct WindowPackets {
    damages: FrameDamages,
    // The window packet built last, which the next one changes against, and
    // what it drew: a capture of the same draws the same frame.
    last: Option<(u64, PacketDraws)>,
    // The damage of the window packet built last when it went back unshown:
    // the next window packet changes against what it changed against.
    carried: Option<PacketDamage>,
    held: Option<HeldWindow>,
}

impl WindowPackets {
    pub(crate) fn last(&self) -> Option<u64> {
        self.last.map(|(frame, _)| frame)
    }

    // Writes into `region` the damages since the oldest packet the window's
    // targets hold, the parts they draw again at `landings` and the rects of
    // `begun`: a region a window walk may cull to. `false` when one of the
    // damages is not a part of the window.
    pub(crate) fn cull_region(
        &self,
        begun: [&DamageRects; 2],
        landings: Option<u64>,
        region: &mut DamageRects,
    ) -> bool {
        let Some(last) = self.last() else {
            return false;
        };
        if !self.held_since(last, landings, region) {
            return false;
        }
        for rects in begun {
            region.add_all(rects);
        }
        true
    }

    // Writes into `region` the damages from `at` back to the oldest packet
    // the window's targets hold and, once the count of landings moved past
    // `landings`, the parts they drew with stand-ins, which a frame draws
    // again then; `false` when one of those is not a part of the window. The
    // renderer refuses a culled packet when a landing it counted first makes
    // it draw more.
    fn held_since(&self, at: u64, landings: Option<u64>, region: &mut DamageRects) -> bool {
        self.held_since_with(at, None, landings, region)
    }

    fn held_since_with(
        &self,
        at: u64,
        head: Option<&HeadDamage<'_>>,
        landings: Option<u64>,
        region: &mut DamageRects,
    ) -> bool {
        let Some(held) = &self.held else {
            return false;
        };
        if self
            .damages
            .union_back_with(at, head, held.oldest, region)
            .is_err()
        {
            return false;
        }
        if held.landings.is_none() || held.landings != landings {
            let Damage::Part(stand_ins) = &held.stand_ins else {
                return false;
            };
            if let Some(stand_ins) = stand_ins.as_rects() {
                region.add_all(stand_ins);
            }
        }
        true
    }

    // Makes `packet`, the damage of the next window packet against the one
    // before it in a window of `viewport`, change against what an unshown
    // packet changed against, when one went back.
    pub(crate) fn carry(
        &self,
        packet: &mut PacketDamage,
        viewport: (u32, u32),
        pool: &mut DamageRectsPool,
    ) {
        let Some(carried) = &self.carried else {
            return;
        };
        // The carried damage takes the new one in, in the order the merge
        // of rects always took them.
        let mut damage = carried.damage.clone();
        damage.add(&packet.damage, viewport, pool);
        packet.since = carried.since;
        pool.give_damage(std::mem::replace(&mut packet.damage, damage));
    }

    // Writes into `region` what an image that holds the oldest frame the
    // window's targets hold repaints for `packet`, the damage of the next
    // window packet `next` in a window of `viewport` before any carried one
    // joins it, at `landings`, merged as the present side merges it: an
    // image that holds a later frame repaints a part of it. `false` when it
    // is not a part of the window. Does not mutate `self.damages`.
    pub(crate) fn repaint(
        &self,
        next: u64,
        packet: &PacketDamage,
        viewport: (u32, u32),
        landings: Option<u64>,
        region: &mut DamageRects,
        pool: &mut DamageRectsPool,
    ) -> bool {
        if self.carried.is_some() {
            let mut carried = packet.clone();
            self.carry(&mut carried, viewport, pool);
            let ok = self.repaint_part(next, &carried, landings, region);
            pool.give_packet(carried);
            ok
        } else {
            self.repaint_part(next, packet, landings, region)
        }
    }

    // `repaint` for a candidate `head` (`&DamageRects`) with base frame `since`,
    // avoiding wrapping `part` in a `PacketDamage`.
    pub(crate) fn repaint_rects(
        &self,
        head: &HeadDamage<'_>,
        viewport: (u32, u32),
        landings: Option<u64>,
        region: &mut DamageRects,
        pool: &mut DamageRectsPool,
    ) -> bool {
        if self.carried.is_some() {
            let mut carried = PacketDamage {
                since: head.since,
                damage: Damage::Part(crate::frame::SharedRects::from_rects(head.part, pool)),
            };
            self.carry(&mut carried, viewport, pool);
            let ok = self.repaint_part(head.frame, &carried, landings, region);
            pool.give_packet(carried);
            ok
        } else {
            self.held_since_with(head.frame, Some(head), landings, region)
        }
    }

    fn repaint_part(
        &self,
        next: u64,
        packet: &PacketDamage,
        landings: Option<u64>,
        region: &mut DamageRects,
    ) -> bool {
        let Damage::Part(part) = &packet.damage else {
            return false;
        };
        let empty = DamageRects::default();
        let part = part.as_rects().unwrap_or(&empty);
        let head = HeadDamage {
            frame: next,
            since: packet.since,
            part,
        };
        self.held_since_with(next, Some(&head), landings, region)
    }

    // Notes the window packet `frame` built with `damage`, drawing `draws`.
    pub(crate) fn built(
        &mut self,
        frame: u64,
        damage: &PacketDamage,
        draws: PacketDraws,
        pool: &mut DamageRectsPool,
    ) {
        if let Some(carried) = self.carried.take() {
            pool.give_packet(carried);
        }
        if let Some(displaced) = self.damages.note(frame, damage) {
            pool.give_packet(displaced);
        }
        self.last = Some((frame, draws));
    }

    // The damage of a capture that draws `draws`: none when the window
    // packet built last draws the same.
    pub(crate) fn capture_damage(&self, draws: PacketDraws) -> PacketDamage {
        match self.last {
            Some((frame, last)) if last == draws => PacketDamage {
                since: Some(frame),
                damage: Damage::NONE,
            },
            _ => PacketDamage::WHOLE,
        }
    }

    // Notes that the packet `frame`, which changed `damage`, went back
    // unshown.
    pub(crate) fn went_back(
        &mut self,
        frame: u64,
        damage: PacketDamage,
        pool: &mut DamageRectsPool,
    ) {
        if self.last() == Some(frame) {
            if let Some(old) = self.carried.replace(damage) {
                pool.give_packet(old);
            }
        } else {
            pool.give_packet(damage);
        }
    }

    // Notes the oldest window packet the window's targets hold, and the
    // parts they draw again; `None` when one holds none known.
    pub(crate) fn hold(&mut self, held: Option<HeldWindow>, pool: &mut DamageRectsPool) {
        if let Some(old) = std::mem::replace(&mut self.held, held) {
            pool.give_damage(old.stand_ins);
        }
    }
}
