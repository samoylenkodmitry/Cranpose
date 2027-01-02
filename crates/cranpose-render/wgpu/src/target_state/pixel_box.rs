// Pixel grid and discrete pixel box used by `TargetState` to clamp logical
// record areas to whole target pixels.

use cranpose_render_common::scene_store::BLUR_PIXEL_SLACK;
use cranpose_ui_graphics::{Point, Rect, Size};

use super::TargetSetting;
use crate::frame::{DamageRects, DeviceRect, MAX_DAMAGE_RECTS};

// Maximum device-pixel shift `snap_delta_for_anchor` can apply to a clip
// (`SNAP_UP_WITHIN = 0.53125` px plus float rounding slack).
pub(crate) const SNAP_CLIP_MARGIN: f32 = 0.5625;

const _: () = assert!(
    MAX_DAMAGE_RECTS <= 32,
    "a bit of `NearParts` names each part"
);
// The pixels a record's area takes in a target, whole pixels from the
// first to past the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PixelBox {
    pub(super) x0: u16,
    pub(super) y0: u16,
    pub(super) x1: u16,
    pub(super) y1: u16,
}

// The pixels of a target that logical rects take: `scale` pixels a unit, a
// `margin` of pixels past a rect all around, in a window `width` by `height`
// pixels, clamped to 65,535.
#[derive(Clone, Copy)]
pub(crate) struct PixelGrid {
    scale: f32,
    margin: f32,
    width: f32,
    height: f32,
    width_u16: u16,
    height_u16: u16,
}

impl PixelGrid {
    const DEVICE: Self = Self {
        scale: 1.0,
        margin: 0.0,
        width: 65_535.0,
        height: 65_535.0,
        width_u16: u16::MAX,
        height_u16: u16::MAX,
    };

    // The grid of `setting`: a pixel past a rect for filtering and
    // snapping, and under a scale of one the blur pixels a reach leaves out.
    pub(super) fn of(setting: TargetSetting) -> Self {
        let scale = setting.root_scale;
        let (width, height) = setting.viewport;
        let most = |pixels: u32| u16::try_from(pixels).unwrap_or(u16::MAX);
        let width_u16 = most(width);
        let height_u16 = most(height);
        Self {
            scale,
            margin: 2.0 + BLUR_PIXEL_SLACK * (1.0 - scale).max(0.0),
            width: f32::from(width_u16),
            height: f32::from(height_u16),
            width_u16,
            height_u16,
        }
    }

    // The edges around the rects that may have a box in `area` once `slack`
    // widens them, in a space whose origin is at `place` in the root's space.
    // A pixel more on each side takes the rounding of the numbers.
    pub(super) fn edges_around(self, area: PixelBox, slack: f32, place: Point) -> Edges {
        let past = self.margin + 1.0;
        let low = |pixel: u16| (f32::from(pixel) - past) / self.scale - slack;
        let high = |pixel: u16| (f32::from(pixel) + past) / self.scale + slack;
        Edges {
            left: low(area.x0) - place.x,
            top: low(area.y0) - place.y,
            right: high(area.x1) - place.x,
            bottom: high(area.y1) - place.y,
        }
    }
}

// The edges of an area in logical units.
#[derive(Clone, Copy)]
pub(super) struct Edges {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl Edges {
    // Whether the rect of `size` at `origin` lies outside. One branch takes the
    // four comparisons, which no branch predictor tells apart.
    #[inline]
    pub(super) fn leave_out(self, origin: Point, size: Size) -> bool {
        (origin.x + size.width < self.left)
            | (origin.y + size.height < self.top)
            | (origin.x > self.right)
            | (origin.y > self.bottom)
    }
}

impl PixelBox {
    pub(crate) const EMPTY: Self = Self {
        x0: u16::MAX,
        y0: u16::MAX,
        x1: 0,
        y1: 0,
    };

    pub(crate) const ALL: Self = Self {
        x0: 0,
        y0: 0,
        x1: u16::MAX,
        y1: u16::MAX,
    };

    // The box of what the target drew nothing of: it overlaps no part of a region.
    pub(super) const HIDDEN: Self = Self {
        x0: MOST_PIXEL,
        y0: MOST_PIXEL,
        x1: 0,
        y1: 0,
    };

    // The box of what may lie anywhere: it overlaps every region.
    pub(super) const ANYWHERE: Self = Self {
        x0: 0,
        y0: 0,
        x1: MOST_PIXEL,
        y1: MOST_PIXEL,
    };
    // The pixels of `grid` that `rect`, in logical units, may touch; `None`
    // when it touches none.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn of(rect: Rect, grid: PixelGrid) -> Option<Self> {
        let PixelGrid {
            scale,
            margin,
            width,
            height,
            width_u16,
            height_u16,
        } = grid;
        let x0 = bound_pixel(rect.x * scale - margin, width, width_u16, PixelRound::Floor);
        let x1 = bound_pixel(
            (rect.x + rect.width) * scale + margin,
            width,
            width_u16,
            PixelRound::Ceil,
        );
        if x0 >= x1 {
            return None;
        }
        let y0 = bound_pixel(
            rect.y * scale - margin,
            height,
            height_u16,
            PixelRound::Floor,
        );
        let y1 = bound_pixel(
            (rect.y + rect.height) * scale + margin,
            height,
            height_u16,
            PixelRound::Ceil,
        );
        (y0 < y1).then_some(Self { x0, y0, x1, y1 })
    }

    // The pixels of `grid` inside a hard rectangular clip `rect` widened by
    // `margin` device pixels on each side (0.0 for direct clips; rigid-snap
    // margin for isolated surfaces and backdrops whose clip shifts on snap).
    pub(crate) fn of_clip(rect: Rect, margin: f32, grid: PixelGrid) -> Option<Self> {
        if !(rect.width > 0.0 && rect.height > 0.0) {
            return None;
        }
        Self::of(rect, PixelGrid { margin, ..grid })
    }

    // Whole pixel range covering `rect` so integer overlap matches
    // `rect.intersect(box.rect()).is_some()` for every valid `PixelBox`.
    pub(super) fn covering_device(rect: DeviceRect) -> Option<Self> {
        if !(rect.width > 0.0 && rect.height > 0.0) {
            return None;
        }
        Self::of(
            Rect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            },
            PixelGrid::DEVICE,
        )
    }

    #[inline]
    pub(super) fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    #[inline]
    pub(super) fn widen_one(self, grid: PixelGrid) -> Self {
        if self.x0 >= self.x1 || self.y0 >= self.y1 {
            return self;
        }
        Self {
            x0: self.x0.saturating_sub(1),
            y0: self.y0.saturating_sub(1),
            x1: self.x1.saturating_add(1).min(grid.width_u16),
            y1: self.y1.saturating_add(1).min(grid.height_u16),
        }
    }

    #[inline]
    pub(crate) fn intersect(self, other: Self) -> Option<Self> {
        let x0 = self.x0.max(other.x0);
        let y0 = self.y0.max(other.y0);
        let x1 = self.x1.min(other.x1);
        let y1 = self.y1.min(other.y1);
        (x0 < x1 && y0 < y1).then_some(Self { x0, y0, x1, y1 })
    }

    pub(super) fn rect(self) -> DeviceRect {
        DeviceRect {
            x: f32::from(self.x0),
            y: f32::from(self.y0),
            width: f32::from(self.x1 - self.x0),
            height: f32::from(self.y1 - self.y0),
        }
    }
}

// The last pixel of a target whose frames cull: a lane of 16 bits keeps its top
// bit for the borrow.
const MOST_PIXEL: u16 = 0x7fff;
const TOP_BITS: u64 = 0x8000_8000_8000_8000;

// Whether a culled walk can compare the boxes of a target of `viewport`.
pub(super) fn culls((width, height): (u32, u32)) -> bool {
    width.max(height) <= u32::from(MOST_PIXEL)
}

// The lanes of a box that others are compared with, four at once: a box
// overlaps it when each of its own lanes is less.
#[derive(Clone, Copy)]
struct LaneLimits(u64);

impl LaneLimits {
    // Only a box of the whole target is less.
    const NOTHING: Self = Self(0x0001_0001_0001_0001);

    fn of(area: PixelBox) -> Self {
        let [x0, y0, x1, y1] =
            [area.x0, area.y0, area.x1, area.y1].map(|edge| edge.min(MOST_PIXEL));
        Self(lanes(x1, y1, MOST_PIXEL - x0, MOST_PIXEL - y0))
    }

    // The box that the limits are of.
    fn area(self) -> PixelBox {
        let [x1, y1, x0, y0] = [0, 16, 32, 48]
            .map(|shift| u16::try_from(self.0 >> shift & 0xffff).expect("a lane has sixteen bits"));
        PixelBox {
            x0: MOST_PIXEL - x0,
            y0: MOST_PIXEL - y0,
            x1,
            y1,
        }
    }

    #[inline]
    fn overlaps(self, topped: ToppedLanes) -> bool {
        topped.0.wrapping_sub(self.0) & TOP_BITS == 0
    }
}

// The lanes of a box, each with its top bit set, so that taking a limit from
// it clears that bit when the lane is less.
#[derive(Clone, Copy)]
struct ToppedLanes(u64);

impl ToppedLanes {
    #[inline]
    fn of(area: PixelBox) -> Self {
        Self(lanes(area.x0, area.y0, area.x1, area.y1) ^ 0xffff_ffff_8000_8000)
    }
}

#[inline]
fn lanes(a: u16, b: u16, c: u16, d: u16) -> u64 {
    u64::from(a) | u64::from(b) << 16 | u64::from(c) << 32 | u64::from(d) << 48
}

// A damage region snapped to whole pixels for a culled walk.
pub(super) struct PixelRegion {
    parts: [LaneLimits; MAX_DAMAGE_RECTS],
    len: usize,
    // A bit for each part.
    all: u32,
    // What a box overlaps when it overlaps a part.
    union: LaneLimits,
}

impl Default for PixelRegion {
    fn default() -> Self {
        Self {
            parts: [LaneLimits::NOTHING; MAX_DAMAGE_RECTS],
            len: 0,
            all: 0,
            union: LaneLimits::NOTHING,
        }
    }
}

impl PixelRegion {
    pub(super) fn fill_from_damage(&mut self, region: &DamageRects) {
        let mut len = 0;
        let mut all = 0;
        let mut union = PixelBox::EMPTY;
        for &part in region.as_slice() {
            if let Some(area) = PixelBox::covering_device(part)
                && let Some(slot) = self.parts.get_mut(len)
            {
                *slot = LaneLimits::of(area);
                len += 1;
                all = (all << 1) | 1;
                union = union.union(area);
            }
        }
        self.len = len;
        self.all = all;
        self.union = if len == 0 {
            LaneLimits::NOTHING
        } else {
            LaneLimits::of(union)
        };
    }

    // All its parts.
    pub(super) fn all(&self) -> NearParts<'_> {
        NearParts {
            parts: &self.parts,
            near: self.all,
            union: self.union,
        }
    }

    // The parts that `pixels` overlaps.
    pub(super) fn near(&self, pixels: PixelBox) -> NearParts<'_> {
        let lanes = ToppedLanes::of(pixels);
        let near = self.parts[..self.len]
            .iter()
            .zip(0..)
            .filter(|(part, _)| part.overlaps(lanes))
            .fold(0, |near, (_, at)| near | 1u32 << at);
        NearParts {
            parts: &self.parts,
            near,
            union: match near.count_ones() {
                0 => LaneLimits::NOTHING,
                1 => self.parts[near.trailing_zeros() as usize],
                _ => self.union,
            },
        }
    }
}

// Parts of a region, those of the set bits of `near`.
#[derive(Clone, Copy)]
pub(super) struct NearParts<'a> {
    parts: &'a [LaneLimits; MAX_DAMAGE_RECTS],
    near: u32,
    union: LaneLimits,
}

impl NearParts<'_> {
    // The box around the parts, or around the whole region's.
    pub(super) fn union(&self) -> PixelBox {
        self.union.area()
    }

    #[inline]
    pub(super) fn meet(&self, pixels: PixelBox) -> bool {
        let lanes = ToppedLanes::of(pixels);
        if !self.union.overlaps(lanes) {
            return false;
        }
        let mut left = self.near;
        let mut meets = left.count_ones() <= 1;
        while !meets && left != 0 {
            meets = self.parts[left.trailing_zeros() as usize].overlaps(lanes);
            left &= left - 1;
        }
        meets
    }
}

#[derive(Clone, Copy)]
enum PixelRound {
    Floor,
    Ceil,
}

// `whole::floor`/`whole::ceil` of `value`, clamped to `0..=most`, without
// hardware or software rounding: `limit == f32::from(most)` is a non-negative
// integer <= 65,535.
fn bound_pixel(value: f32, limit: f32, most: u16, round: PixelRound) -> u16 {
    if value > 0.0 {
        if value >= limit {
            most
        } else {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "0.0 < value < limit <= 65,535, so trunc fits in 0..=most"
            )]
            let trunc = value as u16;
            match round {
                PixelRound::Floor => trunc,
                PixelRound::Ceil => trunc + u16::from(value > f32::from(trunc)),
            }
        }
    } else {
        0
    }
}

pub(super) const MARK_STAMP_MASK: u32 = (1 << 30) - 1;

#[inline]
pub(super) fn pack_mark(stamp: u32, visit: super::Visit) -> u32 {
    (stamp << 2) | (visit as u32)
}

#[inline]
pub(super) fn unpack_mark(packed: u32) -> (u32, super::Visit) {
    let visit = match packed & 3 {
        1 => super::Visit::Walk,
        2 => super::Visit::WalkAll,
        _ => super::Visit::Skip,
    };
    (packed >> 2, visit)
}

// How the frame of `stamp` marked a record to be taken, if it did.
#[inline]
pub(super) fn marked(packed: u32, stamp: u32) -> Option<super::Visit> {
    #[cold]
    fn visit(packed: u32) -> super::Visit {
        unpack_mark(packed).1
    }
    (packed >> 2 == stamp).then(|| visit(packed))
}
