// Pixel grid and discrete pixel box used by `TargetState` to clamp logical
// record areas to whole target pixels.

use cranpose_render_common::scene_store::BLUR_PIXEL_SLACK;
use cranpose_ui_graphics::{Rect, whole};

use super::TargetSetting;
use crate::frame::{DamageRects, DeviceRect, MAX_DAMAGE_RECTS};

// The pixels a record's area takes in a target, whole pixels from the
// first to past the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PixelBox {
    x0: u16,
    y0: u16,
    x1: u16,
    y1: u16,
}

// The pixels of a target that logical rects take: `scale` pixels a unit, a
// `margin` of pixels past a rect all around, in a window `width` by `height`
// pixels, clamped to 65,535.
#[derive(Clone, Copy)]
pub(super) struct PixelGrid {
    scale: f32,
    margin: f32,
    width: f32,
    height: f32,
}

impl PixelGrid {
    // The grid of `setting`: a pixel past a rect for filtering and
    // snapping, and under a scale of one the blur pixels a reach leaves out.
    pub(super) fn of(setting: TargetSetting) -> Self {
        let scale = setting.root_scale;
        let (width, height) = setting.viewport;
        let most = |pixels: u32| pixels.min(u32::from(u16::MAX)) as f32;
        Self {
            scale,
            margin: 2.0 + BLUR_PIXEL_SLACK * (1.0 - scale).max(0.0),
            width: most(width),
            height: most(height),
        }
    }
}

impl PixelBox {
    pub(super) const EMPTY: Self = Self {
        x0: u16::MAX,
        y0: u16::MAX,
        x1: 0,
        y1: 0,
    };

    // The pixels of `grid` that `rect`, in logical units, may touch; `None`
    // when it touches none.
    pub(super) fn of(rect: Rect, grid: PixelGrid) -> Option<Self> {
        let PixelGrid {
            scale,
            margin,
            width,
            height,
        } = grid;
        let x0 = pixel(whole::floor(rect.x * scale - margin), width);
        let y0 = pixel(whole::floor(rect.y * scale - margin), height);
        let x1 = pixel(whole::ceil((rect.x + rect.width) * scale + margin), width);
        let y1 = pixel(whole::ceil((rect.y + rect.height) * scale + margin), height);
        (x0 < x1 && y0 < y1).then_some(Self { x0, y0, x1, y1 })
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
            PixelGrid {
                scale: 1.0,
                margin: 0.0,
                width: f32::from(u16::MAX),
                height: f32::from(u16::MAX),
            },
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

    pub(super) fn intersect(self, other: Self) -> Option<Self> {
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
        self.union.overlaps(pixels)
            && self
                .boxes
                .iter()
                .take(self.len)
                .any(|part| part.overlaps(pixels))
    }
}

// The pixel `value` lies at in a window `most` pixels long, clamped to it.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is clamped to 0..=most, and most is at most 65,535"
)]
fn pixel(value: f32, most: f32) -> u16 {
    value.clamp(0.0, most) as u16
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
