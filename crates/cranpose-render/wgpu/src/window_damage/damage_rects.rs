//! Window pixels as a few rects that share no pixel.

use std::sync::Arc;

use super::{Damage, DeviceRect, Held, PacketDamage, Repaint};

// The most rects a frame's damage keeps apart: changes far apart, such as
// a clock at the top, counters over a dashboard and a caret at the bottom,
// each draw their own part of the window, not a part spanning them. The
// patchwork at tier 17 holds up to 21 rects while its frame adds them; the
// ticker's 72 changing rows hold 32, and a bound of 16 takes the
// patchwork's pixels up by 39%.
pub(crate) const MAX_DAMAGE_RECTS: usize = 32;
const _: () = assert!(MAX_DAMAGE_RECTS < 256, "a u8 counts the rects");
// The pixels two rects of a frame's damage may add to theirs to draw as
// one. One more rect costs its scissor, the batches that break at it and a
// test of each of its pass's draws. Measured on an Apple M3 with the
// patchwork at tier 17: 33 to 43 microseconds a rect and 2.8 to 4.1 ms a
// million pixels. A merge that takes the damage past FULL_SHARE draws the
// whole window, so rects merge only where they almost touch. At 4096
// pixels some patchwork frames drew whole and the steady frame rate fell
// from 60 to 58.7. At 16384 every frame drew whole and it fell to 50.
const RECT_COST: f32 = 1024.0;
// Two overlapping rects whose bounding union leaves less than this share
// uncovered merge into one rect instead of splitting the pass across a tiny
// margin strip.
const OVERLAP_MERGE_SHARE: f32 = 0.02;
// The widest gap on either axis across which two rects may merge below
// `MAX_DAMAGE_RECTS`: `sqrt(RECT_COST)`, so a thin rect cannot bridge a wide
// strip of untouched content just because `gap * height` stays below
// `RECT_COST`.
const MAX_MERGE_GAP: f32 = 32.0;

/// Window pixels as up to [`MAX_DAMAGE_RECTS`] rects of whole pixels that
/// share no pixel. Two are equal when they hold the same rects.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DamageRects {
    rects: [DeviceRect; MAX_DAMAGE_RECTS],
    len: u8,
}

impl Default for DamageRects {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl PartialEq for DamageRects {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl DamageRects {
    pub(crate) const EMPTY: Self = Self {
        rects: [DeviceRect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        }; MAX_DAMAGE_RECTS],
        len: 0,
    };

    pub(crate) fn as_slice(&self) -> &[DeviceRect] {
        &self.rects[..usize::from(self.len)]
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The pixels of every rect.
    pub(crate) fn pixels(&self) -> f32 {
        self.as_slice()
            .iter()
            .map(|rect| rect.width * rect.height)
            .sum()
    }

    /// The rect holding every rect; `None` when there is none.
    pub(crate) fn bounds(&self) -> Option<DeviceRect> {
        self.as_slice().iter().copied().reduce(DeviceRect::union)
    }

    /// Whether `rect` shares a pixel with a rect.
    pub(crate) fn meets(&self, rect: DeviceRect) -> bool {
        self.as_slice()
            .iter()
            .any(|part| part.intersect(rect).is_some())
    }

    /// Whether one rect holds all of `rect`.
    pub(crate) fn holds(&self, rect: DeviceRect) -> bool {
        self.as_slice().iter().any(|part| holds(*part, rect))
    }

    // Whether the disjoint rects together cover every pixel of `rect`.
    pub(crate) fn covers_rect(&self, rect: DeviceRect) -> bool {
        self.holds(rect) || self.covers_rect_split(rect)
    }

    #[inline(never)]
    fn covers_rect_split(&self, rect: DeviceRect) -> bool {
        let mut covered = 0.0f64;
        for part in self.as_slice() {
            if let Some(hit) = part.intersect(rect) {
                covered += f64::from(hit.width) * f64::from(hit.height);
            }
        }
        covered >= f64::from(rect.width) * f64::from(rect.height)
    }

    // Whether the rects together hold every pixel of `rects`: the rects
    // share no pixel, so their parts of a rect add up to all of it only
    // when they cover it.
    pub(crate) fn covers(&self, rects: &Self) -> bool {
        rects.as_slice().iter().all(|rect| self.covers_rect(*rect))
    }

    // Adds `rect`, grown out to whole pixels, as `Merge::add` merges it.
    pub(crate) fn add(&mut self, rect: DeviceRect) {
        self.run().add(rect);
    }

    // Adds every rect of `rects`. A list that holds none takes each as it
    // is: they share no pixel already.
    pub(crate) fn add_all(&mut self, rects: &Self) {
        if self.is_empty() {
            for rect in rects.as_slice() {
                self.push(*rect);
            }
            return;
        }
        let mut run = self.run();
        for rect in rects.as_slice() {
            run.add(*rect);
        }
    }

    // Starts a run of adds into the rects.
    pub(crate) fn run(&mut self) -> DamageRun<'_> {
        DamageRun {
            held: self,
            partners: None,
        }
    }

    // Takes out the rect at `at`; the last rect moves into its place.
    fn swap_remove(&mut self, at: u8) -> DeviceRect {
        let at = usize::from(at);
        let rect = self.rects[at];
        self.len -= 1;
        self.rects[at] = self.rects[usize::from(self.len)];
        rect
    }

    fn push(&mut self, rect: DeviceRect) {
        self.rects[usize::from(self.len)] = rect;
        self.len += 1;
    }

    // Keeps of each rect the part inside `window`.
    pub(crate) fn keep_within(&mut self, window: DeviceRect) {
        let mut kept = 0;
        for at in 0..usize::from(self.len) {
            if let Some(part) = self.rects[at].intersect(window) {
                self.rects[usize::from(kept)] = part;
                kept += 1;
            }
        }
        self.len = kept;
    }

    // Takes the rects of `other` in place of its own.
    pub(crate) fn assign(&mut self, other: &Self) {
        self.rects[..usize::from(other.len)].copy_from_slice(other.as_slice());
        self.len = other.len;
    }

    // Holds no rect.
    pub(crate) fn clear(&mut self) {
        self.len = 0;
    }
}

// Maximum number of spare `Arc<OwnedRects>` buffers kept between frames.
const MAX_POOLED_RECTS: usize = 16;

// Which thread owns a pooled `DamageRects` buffer. Producer buffers always
// return to the producer pool via `RenderReturns`; render buffers stay in the
// render pool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PoolOwner {
    Producer,
    Render,
}

// `DamageRects` paired with the pool that owns its heap slot. The 1-byte
// owner fits inside `DamageRects`'s tail padding (516 B total).
#[derive(Debug)]
pub(crate) struct OwnedRects {
    owner: PoolOwner,
    rects: DamageRects,
}

impl OwnedRects {
    fn empty(owner: PoolOwner) -> Self {
        Self {
            owner,
            rects: DamageRects::EMPTY,
        }
    }

    pub(crate) fn owner(&self) -> PoolOwner {
        self.owner
    }

    pub(crate) fn rects(&self) -> &DamageRects {
        &self.rects
    }

    pub(crate) fn rects_mut(&mut self) -> &mut DamageRects {
        &mut self.rects
    }
}

impl std::ops::Deref for OwnedRects {
    type Target = DamageRects;

    fn deref(&self) -> &Self::Target {
        &self.rects
    }
}

// Bounded pool of `Arc<OwnedRects>` buffers recycled on the thread that
// created them so sharing immutable damage across producer and present
// histories allocates only during warmup. Buffers whose handles temporarily
// cross to a reader (such as `HeldWindow::stand_ins`) stay in `retained` until
// their readers drop them and `Arc::strong_count` returns to 1.
pub(crate) struct DamageRectsPool {
    owner: PoolOwner,
    spare: Vec<Arc<OwnedRects>>,
    retained: Vec<Arc<OwnedRects>>,
    allocations: u64,
}

impl DamageRectsPool {
    pub(crate) fn producer() -> Self {
        Self {
            owner: PoolOwner::Producer,
            spare: Vec::new(),
            retained: Vec::new(),
            allocations: 0,
        }
    }

    pub(crate) fn render() -> Self {
        Self {
            owner: PoolOwner::Render,
            spare: Vec::new(),
            retained: Vec::new(),
            allocations: 0,
        }
    }

    pub(crate) fn owner(&self) -> PoolOwner {
        self.owner
    }

    pub(crate) fn allocations(&self) -> u64 {
        self.allocations
    }

    pub(crate) fn take(&mut self) -> Arc<OwnedRects> {
        if let Some(buf) = self.pop_spare() {
            return buf;
        }
        self.reclaim_retained();
        if let Some(buf) = self.pop_spare() {
            return buf;
        }
        self.allocations += 1;
        Arc::new(OwnedRects::empty(self.owner))
    }

    fn pop_spare(&mut self) -> Option<Arc<OwnedRects>> {
        while let Some(mut buf) = self.spare.pop() {
            if let Some(owned) = Arc::get_mut(&mut buf) {
                owned.rects.clear();
                return Some(buf);
            }
        }
        None
    }

    fn reclaim_retained(&mut self) {
        let mut index = 0;
        while index < self.retained.len() {
            if Arc::strong_count(&self.retained[index]) == 1 {
                let buf = self.retained.swap_remove(index);
                if self.spare.len() < MAX_POOLED_RECTS {
                    self.spare.push(buf);
                }
            } else {
                index += 1;
            }
        }
    }

    pub(crate) fn give(&mut self, buf: Arc<OwnedRects>) {
        if buf.owner != self.owner {
            return;
        }
        if Arc::strong_count(&buf) == 1 {
            if self.spare.len() < MAX_POOLED_RECTS {
                self.spare.push(buf);
            }
            return;
        }
        if let Some(index) = self
            .retained
            .iter()
            .position(|held| Arc::ptr_eq(held, &buf))
        {
            drop(buf);
            if Arc::strong_count(&self.retained[index]) == 1 {
                let reclaimed = self.retained.swap_remove(index);
                if self.spare.len() < MAX_POOLED_RECTS {
                    self.spare.push(reclaimed);
                }
            }
            return;
        }
        self.retain(buf);
    }

    // Keeps a render-owned handle in bounded storage until every cross-thread
    // reader drops its clone so the next `take` reclaims it without allocating.
    pub(crate) fn retain(&mut self, buf: Arc<OwnedRects>) {
        if buf.owner != self.owner || self.retained.iter().any(|held| Arc::ptr_eq(held, &buf)) {
            return;
        }
        self.reclaim_retained();
        if self.retained.len() < MAX_POOLED_RECTS {
            self.retained.push(buf);
        }
    }

    pub(crate) fn retain_damage(&mut self, damage: &Damage) {
        if let Damage::Part(rects) = damage
            && let Some(buf) = rects.arc()
        {
            self.retain(Arc::clone(buf));
        }
    }

    pub(crate) fn give_shared(&mut self, rects: SharedRects) {
        if let Some(buf) = rects.into_arc() {
            self.give(buf);
        }
    }

    pub(crate) fn give_damage(&mut self, damage: Damage) {
        if let Damage::Part(rects) = damage {
            self.give_shared(rects);
        }
    }

    pub(crate) fn give_repaint(&mut self, repaint: Repaint) {
        if let Repaint::Window(rects) = repaint {
            self.give_shared(rects);
        }
    }

    pub(crate) fn give_held(&mut self, held: Option<Held>) {
        if let Some(held) = held {
            self.give_damage(held.into_stand_ins());
        }
    }

    pub(crate) fn give_packet(&mut self, packet: PacketDamage) {
        self.give_damage(packet.damage);
    }
}

// Shared, immutable `DamageRects` with an inline empty state (`None`) so an
// empty part allocates nothing and cloning a non-empty part copies only an
// 8-byte pointer instead of 512 bytes.
#[derive(Clone, Debug, Default)]
pub(crate) struct SharedRects(Option<Arc<OwnedRects>>);

impl PartialEq for SharedRects {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl SharedRects {
    pub(crate) const EMPTY: Self = Self(None);

    pub(crate) fn from_arc(rects: Arc<OwnedRects>) -> Self {
        if rects.is_empty() {
            Self(None)
        } else {
            Self(Some(rects))
        }
    }

    pub(crate) fn from_rects(rects: &DamageRects, pool: &mut DamageRectsPool) -> Self {
        if rects.is_empty() {
            return Self::EMPTY;
        }
        let mut buf = pool.take();
        Arc::get_mut(&mut buf)
            .expect("pooled rects buffer is uniquely owned")
            .rects_mut()
            .assign(rects);
        Self(Some(buf))
    }

    // Shares `self` directly when it already belongs to `pool`'s owner; else
    // copies its rects into a buffer owned by `pool` so long-lived render
    // state never retains a producer buffer past `FrameDamages`.
    pub(crate) fn clone_for_owner(&self, pool: &mut DamageRectsPool) -> Self {
        let Some(arc) = self.0.as_ref() else {
            return Self::EMPTY;
        };
        if arc.owner == pool.owner() {
            Self(Some(Arc::clone(arc)))
        } else {
            Self::from_rects(arc.rects(), pool)
        }
    }

    pub(crate) fn as_slice(&self) -> &[DeviceRect] {
        self.0
            .as_deref()
            .map_or(&[], |owned| owned.rects.as_slice())
    }

    pub(crate) fn as_rects(&self) -> Option<&DamageRects> {
        self.0.as_deref().map(OwnedRects::rects)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.as_deref().is_none_or(|owned| owned.rects.is_empty())
    }

    pub(crate) fn pixels(&self) -> f32 {
        self.0.as_deref().map_or(0.0, |owned| owned.rects.pixels())
    }

    pub(crate) fn bounds(&self) -> Option<DeviceRect> {
        self.0.as_deref().and_then(|owned| owned.rects.bounds())
    }

    pub(crate) fn covers(&self, rects: &DamageRects) -> bool {
        self.0
            .as_deref()
            .map_or_else(|| rects.is_empty(), |owned| owned.rects.covers(rects))
    }

    pub(crate) fn arc(&self) -> Option<&Arc<OwnedRects>> {
        self.0.as_ref()
    }

    pub(crate) fn into_arc(self) -> Option<Arc<OwnedRects>> {
        self.0
    }

    pub(crate) fn into_unique_arc(self, owner: PoolOwner) -> Option<Arc<OwnedRects>> {
        self.0
            .filter(|buf| buf.owner() == owner && Arc::strong_count(buf) == 1)
    }

    pub(crate) fn make_mut(&mut self, pool: &mut DamageRectsPool) -> &mut DamageRects {
        let needs_copy = self
            .0
            .as_ref()
            .is_some_and(|arc| arc.owner != pool.owner() || Arc::strong_count(arc) > 1);
        if needs_copy {
            let mut fresh = pool.take();
            if let Some(old) = self.0.as_deref() {
                Arc::get_mut(&mut fresh)
                    .expect("pooled rects buffer is uniquely owned")
                    .rects_mut()
                    .assign(old.rects());
            }
            self.0 = Some(fresh);
        } else if self.0.is_none() {
            self.0 = Some(pool.take());
        }
        Arc::get_mut(self.0.as_mut().expect("shared rects slot populated"))
            .expect("shared rects slot is uniquely owned")
            .rects_mut()
    }
}

// A run of adds into a list of rects: it keeps between its adds what their
// merges need while the run lasts, so a full damage finds its cheapest pair
// without testing every pair again.
pub(crate) struct DamageRun<'a> {
    held: &'a mut DamageRects,
    partners: Option<Partners>,
}

impl DamageRun<'_> {
    // Adds `rect`, grown out to whole pixels, as `Merge::add` merges it.
    pub(crate) fn add(&mut self, rect: DeviceRect) {
        Merge {
            held: self.held,
            partners: &mut self.partners,
        }
        .add(rect);
    }
}

// A held rect's cheapest partner: the partner's index and the pixels the
// bounds of the two add to theirs.
#[derive(Clone, Copy)]
struct Partner {
    at: u8,
    added: f32,
}

// Each held rect's cheapest partner; `None` for a rect whose partner left,
// which searches again when a pair must merge.
#[derive(Clone, Copy)]
struct Partners([Option<Partner>; MAX_DAMAGE_RECTS]);

impl Partners {
    // Finds every held rect's cheapest partner, each pair tested once, for
    // partners that hold none.
    fn pair(&mut self, held: &DamageRects) {
        let rects = held.as_slice();
        for (first, a) in (0u8..).zip(rects) {
            for (second, b) in (0u8..).zip(rects).skip(usize::from(first) + 1) {
                let added = added_pixels(*a, *b);
                self.offer(first, second, added);
                self.offer(second, first, added);
            }
        }
    }

    // Takes `partner` as the partner of the rect at `at` when the two add
    // fewer pixels than the rect and its partner do.
    fn offer(&mut self, at: u8, partner: u8, added: f32) {
        let slot = &mut self.0[usize::from(at)];
        if slot.is_none_or(|held| added < held.added) {
            *slot = Some(Partner { at: partner, added });
        }
    }
}

// A run of adds into `held`. An add tests each held rect once a merge step,
// and once the rects reach their bound, it searches again only for the rects
// whose partner left.
struct Merge<'a> {
    held: &'a mut DamageRects,
    // Kept from the first add that finds the rects full.
    partners: &'a mut Option<Partners>,
}

// Upper bound on overlap trims during a single `Merge::add` so stepped overlaps
// fall back to merging without unbounded work.
const MAX_OVERLAP_SPLITS: u8 = 32;

struct PendingRects {
    rects: [DeviceRect; MAX_DAMAGE_RECTS],
    len: usize,
    splits: u8,
}

impl PendingRects {
    fn new() -> Self {
        Self {
            rects: DamageRects::EMPTY.rects,
            len: 0,
            splits: 0,
        }
    }

    fn push(&mut self, rect: DeviceRect) {
        if let Some(slot) = self.rects.get_mut(self.len) {
            *slot = rect;
            self.len += 1;
        }
    }

    fn pop(&mut self) -> Option<DeviceRect> {
        self.len = self.len.checked_sub(1)?;
        self.rects.get(self.len).copied()
    }
}

struct RectPieces {
    rects: [DeviceRect; 4],
    len: usize,
}

impl RectPieces {
    fn push(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        if x1 > x0
            && y1 > y0
            && let Some(slot) = self.rects.get_mut(self.len)
        {
            *slot = DeviceRect {
                x: x0,
                y: y0,
                width: x1 - x0,
                height: y1 - y0,
            };
            self.len += 1;
        }
    }
    fn tail_area(&self) -> f32 {
        self.rects[1..self.len]
            .iter()
            .map(|r| r.width * r.height)
            .sum()
    }
}

enum OverlapStep {
    Covered,
    Continue(DeviceRect),
}

impl Merge<'_> {
    // Adds `rect`, grown out to whole pixels. A rect that one held rect
    // holds changes nothing. Overlapping rects merge when their union adds
    // fewer than `RECT_COST` untouched pixels; otherwise the overlap is trimmed
    // into one or two disjoint pieces so grazing margins on neighbouring panes
    // do not turn an L-shape into its bounding box. Past `MAX_DAMAGE_RECTS`,
    // the pair that adds the fewest pixels merges: the new rect and its
    // nearest, or two held rects.
    #[inline(never)]
    fn add(&mut self, rect: DeviceRect) {
        let rect = rect.snap_out();
        if self.held.holds(rect) {
            return;
        }
        let mut pending = PendingRects::new();
        self.place(rect, &mut pending);
        while let Some(piece) = pending.pop() {
            if !self.held.holds(piece) {
                self.place(piece, &mut pending);
            }
        }
    }

    // Merges `rect`, which no held rect holds, into the held rects. The pieces
    // an overlap cuts off wait in `pending`.
    fn place(&mut self, mut rect: DeviceRect, pending: &mut PendingRects) {
        // The pixels `rect` adds to the bounds of each held rect, by index.
        let mut added = [0.0; MAX_DAMAGE_RECTS];
        loop {
            // A list with room takes a rect that is close to none of its
            // rects as it is. Only a full one needs the pixels that the
            // rect adds to each of them.
            let full = self.partners.is_some() || usize::from(self.held.len) == MAX_DAMAGE_RECTS;
            let reach = MergeReach::of(rect);
            let mut nearest: Option<(u8, f32)> = None;
            let mut close: Option<(u8, f32)> = None;
            let mut shared = None;
            for (at, part) in (0u8..).zip(self.held.as_slice()) {
                if !full && !reach.meets(*part) {
                    continue;
                }
                if shares_pixels(*part, rect) {
                    shared = Some(at);
                    break;
                }
                let more = added_pixels(*part, rect);
                added[usize::from(at)] = more;
                if nearest.is_none_or(|(_, least)| more < least) {
                    nearest = Some((at, more));
                }
                if more < RECT_COST
                    && reach.meets(*part)
                    && close.is_none_or(|(_, least)| more < least)
                    && !self.union_overlaps_other(at, part.union(rect))
                {
                    close = Some((at, more));
                }
            }
            if let Some(at) = shared {
                match self.resolve_overlap(at, rect, &mut added, pending) {
                    OverlapStep::Covered => return,
                    OverlapStep::Continue(next) => {
                        rect = next;
                        continue;
                    }
                }
            }
            if let Some((near, _)) = close {
                rect = rect.union(self.take(near, &mut added));
                continue;
            }
            let Some((near, near_added)) = nearest else {
                self.push(rect, &added);
                return;
            };
            if usize::from(self.held.len) < MAX_DAMAGE_RECTS {
                self.push(rect, &added);
                return;
            }
            let (first, second, pair_added) = self.cheapest_pair();
            if near_added <= pair_added {
                rect = rect.union(self.take(near, &mut added));
                continue;
            }
            let merged =
                self.held.rects[usize::from(first)].union(self.held.rects[usize::from(second)]);
            self.take(first.max(second), &mut added);
            self.take(first.min(second), &mut added);
            self.push(rect, &added);
            rect = merged;
        }
    }

    fn union_overlaps_other(&self, skip: u8, union: DeviceRect) -> bool {
        self.held
            .as_slice()
            .iter()
            .enumerate()
            .any(|(index, other)| index != usize::from(skip) && shares_pixels(*other, union))
    }

    #[cold]
    #[inline(never)]
    fn resolve_overlap(
        &mut self,
        at: u8,
        rect: DeviceRect,
        added: &mut [f32; MAX_DAMAGE_RECTS],
        pending: &mut PendingRects,
    ) -> OverlapStep {
        let part = self.held.rects[usize::from(at)];
        let overlap = overlap_box(part, rect);
        let union = rect.union(part);
        let uncovered =
            added_pixels(part, rect) + (overlap.2 - overlap.0) * (overlap.3 - overlap.1);
        if uncovered < RECT_COST.max(union.width * union.height * OVERLAP_MERGE_SHARE)
            || pending.splits >= MAX_OVERLAP_SPLITS
        {
            return OverlapStep::Continue(rect.union(self.take(at, added)));
        }
        let from_rect = subtract_rect(rect, overlap);
        if from_rect.len == 0 {
            return OverlapStep::Covered;
        }
        let from_part = subtract_rect(part, overlap);
        if from_part.len == 0 {
            self.take(at, added);
            return OverlapStep::Continue(rect);
        }
        let (trim_rect, pieces) = if from_part.len < from_rect.len
            || (from_part.len == from_rect.len && from_part.tail_area() < from_rect.tail_area())
        {
            (false, from_part)
        } else {
            (true, from_rect)
        };
        let extra = pieces.len - usize::from(trim_rect);
        let max_pieces = 1 + usize::from(usize::from(self.held.len) + 1 < MAX_DAMAGE_RECTS);
        if pieces.len <= max_pieces && pending.len + extra <= MAX_DAMAGE_RECTS {
            pending.splits += 1;
            let mut start = if trim_rect {
                1
            } else {
                self.take(at, added);
                0
            };
            while start < pieces.len {
                if let Some(&piece) = pieces.rects.get(start) {
                    pending.push(piece);
                }
                start += 1;
            }
            return OverlapStep::Continue(if trim_rect { pieces.rects[0] } else { rect });
        }
        OverlapStep::Continue(rect.union(self.take(at, added)))
    }

    // The two held rects whose bounds add the fewest pixels to theirs, and
    // those pixels.
    fn cheapest_pair(&mut self) -> (u8, u8, f32) {
        let held = &*self.held;
        let partners = match &mut *self.partners {
            Some(partners) => partners,
            none => {
                let partners = none.insert(Partners([None; MAX_DAMAGE_RECTS]));
                partners.pair(held);
                partners
            }
        };
        let mut cheapest = (0, 0, f32::INFINITY);
        for at in 0..held.len {
            if partners.0[usize::from(at)].is_none() {
                for other in (0..held.len).filter(|&other| other != at) {
                    let added =
                        added_pixels(held.rects[usize::from(at)], held.rects[usize::from(other)]);
                    partners.offer(at, other, added);
                }
            }
            if let Some(partner) = partners.0[usize::from(at)]
                && partner.added < cheapest.2
            {
                cheapest = (at, partner.at, partner.added);
            }
        }
        cheapest
    }

    // Takes out the held rect at `at`, which the last one replaces, with the
    // pixels `added` by it.
    fn take(&mut self, at: u8, added: &mut [f32; MAX_DAMAGE_RECTS]) -> DeviceRect {
        let last = self.held.len - 1;
        let rect = self.held.swap_remove(at);
        added[usize::from(at)] = added[usize::from(last)];
        if let Some(partners) = self.partners {
            partners.0[usize::from(at)] = partners.0[usize::from(last)];
            for slot in &mut partners.0[..usize::from(last)] {
                *slot = slot.and_then(|partner| match partner.at {
                    gone if gone == at => None,
                    moved if moved == last => Some(Partner { at, ..partner }),
                    _ => Some(partner),
                });
            }
        }
        rect
    }

    // Holds `rect`, whose bounds with each held rect add `added` pixels.
    fn push(&mut self, rect: DeviceRect, added: &[f32; MAX_DAMAGE_RECTS]) {
        let at = self.held.len;
        self.held.push(rect);
        if let Some(partners) = self.partners {
            partners.0[usize::from(at)] = None;
            for (other, &more) in (0u8..).zip(&added[..usize::from(at)]) {
                partners.offer(at, other, more);
                // A rect that searches again finds `rect` in its search.
                if partners.0[usize::from(other)].is_some() {
                    partners.offer(other, at, more);
                }
            }
        }
    }
}

// The pixels the bounds of `a` and `b` add to theirs.
// The edges compare as plain numbers: the rects of a damage are finite,
// and `f32::min` and `f32::max` cost more for their NaN rule.
fn lower(p: f32, q: f32) -> f32 {
    if p < q { p } else { q }
}

fn higher(p: f32, q: f32) -> f32 {
    if p > q { p } else { q }
}

fn added_pixels(a: DeviceRect, b: DeviceRect) -> f32 {
    let width = higher(a.x + a.width, b.x + b.width) - lower(a.x, b.x);
    let height = higher(a.y + a.height, b.y + b.height) - lower(a.y, b.y);
    width * height - a.width * a.height - b.width * b.height
}

fn overlap_box(a: DeviceRect, b: DeviceRect) -> (f32, f32, f32, f32) {
    (
        higher(a.x, b.x),
        higher(a.y, b.y),
        lower(a.x + a.width, b.x + b.width),
        lower(a.y + a.height, b.y + b.height),
    )
}

// Disjoint pieces covering `subject` outside `overlap`, sliced along the
// longer overlap edge so grazing margins yield one full strip plus a small
// corner cap.
#[cold]
#[inline(never)]
fn subtract_rect(subject: DeviceRect, (ix0, iy0, ix1, iy1): (f32, f32, f32, f32)) -> RectPieces {
    let (sx0, sy0) = (subject.x, subject.y);
    let (sx1, sy1) = (subject.x + subject.width, subject.y + subject.height);
    let mut out = RectPieces {
        rects: [DamageRects::EMPTY.rects[0]; 4],
        len: 0,
    };
    if ix1 - ix0 <= iy1 - iy0 {
        out.push(sx0, sy0, ix0, sy1);
        out.push(ix1, sy0, sx1, sy1);
        out.push(ix0, sy0, ix1, iy0);
        out.push(ix0, iy1, ix1, sy1);
    } else {
        out.push(sx0, sy0, sx1, iy0);
        out.push(sx0, iy1, sx1, sy1);
        out.push(sx0, iy0, ix0, iy1);
        out.push(ix1, iy0, sx1, iy1);
    }
    out
}

// The pixels up to `MAX_MERGE_GAP` around a rect: a rect that meets them is
// close enough to merge.
struct MergeReach {
    min: [f32; 2],
    max: [f32; 2],
}

impl MergeReach {
    fn of(rect: DeviceRect) -> Self {
        Self {
            min: [rect.x - MAX_MERGE_GAP, rect.y - MAX_MERGE_GAP],
            max: [
                rect.x + rect.width + MAX_MERGE_GAP,
                rect.y + rect.height + MAX_MERGE_GAP,
            ],
        }
    }

    fn meets(&self, rect: DeviceRect) -> bool {
        rect.x <= self.max[0]
            && rect.y <= self.max[1]
            && self.min[0] <= rect.x + rect.width
            && self.min[1] <= rect.y + rect.height
    }
}

// Whether `a` and `b` share a pixel: both hold one at least, as whole
// pixels grown out or kept within a window.
fn shares_pixels(a: DeviceRect, b: DeviceRect) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

fn holds(outer: DeviceRect, inner: DeviceRect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x + inner.width <= outer.x + outer.width
        && inner.y + inner.height <= outer.y + outer.height
}
