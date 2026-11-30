// Integer pixel-box damage culling and lazy sibling AABB chunks for unchanged
// wide containers.

use std::ops::Range;

use cranpose_core::{RecordId, RecordRef, collections::growth_slack::GrowthSlack};
use cranpose_render_common::scene_store::{BLUR_PIXEL_SLACK, ItemRef, LayerRef};
use cranpose_ui_graphics::{Point, Rect};

use super::{Area, Shown, TargetSetting};
use crate::frame::{DamageRects, DeviceRect};

pub(crate) const CHUNK_ITEMS: usize = 16;
const CHUNK_MIN_ITEMS: usize = 32;
const NO_CHUNK: u32 = u32::MAX;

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
    // The pixels of `grid` that `rect`, in logical units, may touch; `None`
    // when it touches none.
    pub(super) fn of(rect: Rect, grid: PixelGrid) -> Option<Self> {
        let PixelGrid {
            scale,
            margin,
            width,
            height,
        } = grid;
        let x0 = pixel((rect.x * scale - margin).floor(), width);
        let y0 = pixel((rect.y * scale - margin).floor(), height);
        let x1 = pixel(((rect.x + rect.width) * scale + margin).ceil(), width);
        let y1 = pixel(((rect.y + rect.height) * scale + margin).ceil(), height);
        (x0 < x1 && y0 < y1).then_some(Self { x0, y0, x1, y1 })
    }

    // The integer bounds equivalent to `DeviceRect::intersect` against any
    // `PixelBox` in `0..=65_535`.
    fn from_device_rect(rect: DeviceRect) -> Option<Self> {
        if !(rect.width > 0.0
            && rect.height > 0.0
            && rect.x.is_finite()
            && rect.y.is_finite()
            && rect.width.is_finite()
            && rect.height.is_finite())
        {
            return None;
        }
        let max = f32::from(u16::MAX);
        let x0 = pixel(rect.x.floor(), max);
        let y0 = pixel(rect.y.floor(), max);
        let x1 = pixel((rect.x + rect.width).ceil(), max);
        let y1 = pixel((rect.y + rect.height).ceil(), max);
        (x0 < x1 && y0 < y1).then_some(Self { x0, y0, x1, y1 })
    }

    pub(super) fn intersect(self, other: Self) -> Option<Self> {
        let x0 = self.x0.max(other.x0);
        let y0 = self.y0.max(other.y0);
        let x1 = self.x1.min(other.x1);
        let y1 = self.y1.min(other.y1);
        (x0 < x1 && y0 < y1).then_some(Self { x0, y0, x1, y1 })
    }

    #[inline]
    fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    #[inline]
    fn meets(self, other: Self) -> bool {
        self.x0 < other.x1 && self.x1 > other.x0 && self.y0 < other.y1 && self.y1 > other.y0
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

// The area `rect` takes in the pixels of `grid`, placed at `origin`.
pub(super) fn area_at(rect: Rect, origin: Point, grid: PixelGrid) -> Area {
    PixelBox::of(rect.translate(origin.x, origin.y), grid).map_or(Area::Hidden, Area::Drawn)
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

// How a culled walk takes a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Visit {
    // It leaves the record out: it lies outside the region, as it did.
    Skip,
    // It walks the record, culling beneath it.
    Walk,
    // It walks all the record's subtree: the subtree moved or is new.
    WalkAll,
}

#[derive(Default)]
pub(super) struct CullRegion {
    boxes: Vec<PixelBox>,
    union: Option<PixelBox>,
}

impl CullRegion {
    pub(super) fn fill(&mut self, region: &DamageRects) {
        self.boxes.clear();
        self.union = None;
        for &rect in region.as_slice() {
            if let Some(pixels) = PixelBox::from_device_rect(rect) {
                self.union = Some(match self.union {
                    Some(union) => union.union(pixels),
                    None => pixels,
                });
                self.boxes.push(pixels);
            }
        }
    }

    #[inline]
    fn meets(&self, pixels: PixelBox) -> bool {
        let Some(union) = self.union else {
            return false;
        };
        if !union.meets(pixels) {
            return false;
        }
        self.boxes.len() == 1 || self.boxes.iter().any(|part| part.meets(pixels))
    }
}

#[derive(Clone, Copy)]
enum ChunkArea {
    Hidden,
    Box(PixelBox),
    Always,
}

impl ChunkArea {
    fn include(&mut self, area: Area) {
        match (*self, area) {
            (Self::Always, _) | (_, Area::Hidden) => {}
            (_, Area::Unknown) => *self = Self::Always,
            (Self::Hidden, Area::Drawn(pixels) | Area::Composite(pixels)) => {
                *self = Self::Box(pixels);
            }
            (Self::Box(current), Area::Drawn(pixels) | Area::Composite(pixels)) => {
                *self = Self::Box(current.union(pixels));
            }
        }
    }
}

struct ChildChunks {
    generation: u32,
    item_count: usize,
    range: Range<usize>,
}

#[derive(Default)]
pub(super) struct ChunkCache {
    slots: Vec<u32>,
    entries: Vec<ChildChunks>,
    areas: Vec<ChunkArea>,
    live_areas: usize,
}

impl ChunkCache {
    pub(super) fn clear(&mut self) {
        self.slots.clear();
        self.entries.clear();
        self.areas.clear();
        self.live_areas = 0;
    }

    pub(super) fn release(&mut self) {
        self.slots = Vec::new();
        self.entries = Vec::new();
        self.areas = Vec::new();
        self.live_areas = 0;
    }

    pub(super) fn invalidate(&mut self, row: usize) {
        let Some(slot) = self.slots.get_mut(row) else {
            return;
        };
        let index = *slot;
        if index == NO_CHUNK {
            return;
        }
        *slot = NO_CHUNK;
        let len = self.entries[index as usize].range.len();
        self.live_areas = self.live_areas.saturating_sub(len);
    }

    pub(super) fn compact_if_needed(&mut self) {
        if self.areas.len() > self.live_areas.saturating_mul(2).max(256) {
            self.clear();
        }
    }

    pub(super) fn trim_growth_slack(&mut self) {
        self.slots.trim_growth_slack();
    }

    fn prepare(&mut self, layer: LayerRef<'_>, shown: &[Shown]) -> Range<usize> {
        let store = layer.store();
        let record = store.record_ref(layer.id());
        let row = record.id.index();
        let item_count = layer.item_count();
        if let Some(&slot) = self.slots.get(row)
            && slot != NO_CHUNK
        {
            let entry = &self.entries[slot as usize];
            if entry.generation == record.generation && entry.item_count == item_count {
                return entry.range.clone();
            }
            self.invalidate(row);
        }
        let start = self.areas.len();
        let mut from = 0;
        while from < item_count {
            let to = (from + CHUNK_ITEMS).min(item_count);
            let mut chunk = ChunkArea::Hidden;
            for index in from..to {
                let Some(item) = layer.item(index) else {
                    chunk = ChunkArea::Always;
                    break;
                };
                match item {
                    ItemRef::Layer(child) | ItemRef::Leaf(child) => {
                        let child_ref = store.record_ref(child.id());
                        match shown
                            .get(child_ref.id.index())
                            .filter(|entry| entry.generation == child_ref.generation)
                        {
                            Some(entry) => chunk.include(entry.area),
                            None => {
                                chunk = ChunkArea::Always;
                                break;
                            }
                        }
                    }
                    ItemRef::Draw(_) | ItemRef::Text(_) | ItemRef::Run(_) | ItemRef::Shape(_) => {
                        chunk = ChunkArea::Always;
                        break;
                    }
                }
                if matches!(chunk, ChunkArea::Always) {
                    break;
                }
            }
            self.areas.push(chunk);
            from = to;
        }
        let range = start..self.areas.len();
        self.live_areas += range.len();
        if row >= self.slots.len() {
            self.slots.resize(row + 1, NO_CHUNK);
        }
        let entry_index =
            u32::try_from(self.entries.len()).expect("chunk cache entries fit in u32");
        self.entries.push(ChildChunks {
            generation: record.generation,
            item_count,
            range: range.clone(),
        });
        self.slots[row] = entry_index;
        range
    }
}

// What a window's walk leaves out: the records that did not change and lie
// outside a region, as the target last drew them.
pub(crate) struct Cull<'a> {
    region: &'a CullRegion,
    shown: &'a [Shown],
    marks: &'a [(u32, Visit)],
    chunks: &'a mut ChunkCache,
    stamp: u32,
}

impl<'a> Cull<'a> {
    pub(super) fn new(
        region: &'a CullRegion,
        shown: &'a [Shown],
        marks: &'a [(u32, Visit)],
        chunks: &'a mut ChunkCache,
        stamp: u32,
    ) -> Self {
        Self {
            region,
            shown,
            marks,
            chunks,
            stamp,
        }
    }

    #[inline]
    fn is_marked(&self, id: RecordId) -> bool {
        self.marks
            .get(id.index())
            .is_some_and(|&(stamp, _)| stamp == self.stamp)
    }

    // How the walk takes `record`.
    pub(crate) fn visit(&self, record: RecordRef) -> Visit {
        let row = record.id.index();
        if let Some(&(stamp, visit)) = self.marks.get(row)
            && stamp == self.stamp
        {
            return visit;
        }
        let Some(shown) = self
            .shown
            .get(row)
            .filter(|shown| shown.generation == record.generation)
        else {
            return Visit::Walk;
        };
        match shown.area {
            Area::Drawn(pixels) | Area::Composite(pixels) if !self.region.meets(pixels) => {
                Visit::Skip
            }
            Area::Hidden => Visit::Skip,
            Area::Drawn(_) | Area::Composite(_) | Area::Unknown => Visit::Walk,
        }
    }

    // Returns the cached chunk-area range for an unmarked wide container,
    // building it once on first use.
    pub(crate) fn prepare_chunks(&mut self, layer: LayerRef<'_>) -> Option<Range<usize>> {
        if layer.item_count() < CHUNK_MIN_ITEMS || self.is_marked(layer.id()) {
            return None;
        }
        Some(self.chunks.prepare(layer, self.shown))
    }

    #[inline]
    pub(crate) fn chunk_hits(&self, chunk_index: usize) -> bool {
        match self.chunks.areas[chunk_index] {
            ChunkArea::Hidden => false,
            ChunkArea::Box(pixels) => self.region.meets(pixels),
            ChunkArea::Always => true,
        }
    }
}
