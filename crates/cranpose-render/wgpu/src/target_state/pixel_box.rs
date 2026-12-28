// Pixel grid and discrete pixel box used by `TargetState` to clamp logical
// record areas to whole target pixels.

use cranpose_render_common::scene_store::BLUR_PIXEL_SLACK;
use cranpose_ui_graphics::Rect;

use super::TargetSetting;
use crate::frame::{DamageRects, DeviceRect, MAX_DAMAGE_RECTS};

// Maximum device-pixel shift `snap_delta_for_anchor` can apply to a clip
// (`SNAP_UP_WITHIN = 0.53125` px plus float rounding slack).
pub(crate) const SNAP_CLIP_MARGIN: f32 = 0.5625;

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
    pub(super) fn overlaps(self, other: Self) -> bool {
        self.x0 < other.x1 && self.x1 > other.x0 && self.y0 < other.y1 && self.y1 > other.y0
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

// A damage region snapped to whole pixels for `Cull::visit`.
pub(super) struct PixelRegion {
    boxes: [PixelBox; MAX_DAMAGE_RECTS],
    len: usize,
    union: PixelBox,
}

impl Default for PixelRegion {
    fn default() -> Self {
        Self {
            boxes: [PixelBox::EMPTY; MAX_DAMAGE_RECTS],
            len: 0,
            union: PixelBox::EMPTY,
        }
    }
}

impl PixelRegion {
    pub(super) fn fill_from_damage(&mut self, region: &DamageRects) {
        let mut len = 0;
        let mut union = PixelBox::EMPTY;
        for &part in region.as_slice() {
            if let Some(area) = PixelBox::covering_device(part)
                && let Some(slot) = self.boxes.get_mut(len)
            {
                *slot = area;
                len += 1;
                union = union.union(area);
            }
        }
        self.len = len;
        self.union = union;
    }

    #[inline]
    pub(super) fn meets(&self, pixels: PixelBox) -> bool {
        if !self.union.overlaps(pixels) {
            return false;
        }
        self.len <= 1
            || self.boxes[..self.len]
                .iter()
                .any(|part| part.overlaps(pixels))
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
