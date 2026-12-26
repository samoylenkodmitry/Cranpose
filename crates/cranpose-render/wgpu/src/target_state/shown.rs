// Compact per-record shown state kept by `TargetState`.

use cranpose_core::{RecordRef, collections::growth_slack::GrowthSlack};
use cranpose_render_common::scene_store::Reach;
use cranpose_ui_graphics::{FxHashMap, Point, Rect};

use super::pixel_box::{PixelBox, PixelGrid};
use crate::{
    collect::{ShownArea, ShownRecord},
    retained_pass::{ShownChunkMask, ShownChunks},
};

// Which `Area` variant a non-hidden finite reach lowers into.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AreaKind {
    Drawn,
    Composite,
}

// How a record's own-draw area relates to its subtree area.
#[derive(Clone, Copy)]
pub(crate) enum ShownOwn<T> {
    Empty,
    SameAsArea,
    Distinct(T),
}

// How a frame's collect walk wrote into a `TargetState`.
#[derive(Clone, Copy)]
pub(crate) enum ShownWrite<'a> {
    None,
    Direct,
    Buffered(&'a [ShownRecord]),
}

// The area `rect` takes in the pixels of `grid`, placed at `origin`.
pub(super) fn area_at(rect: Rect, origin: Point, grid: PixelGrid) -> Area {
    PixelBox::of(rect.translate(origin.x, origin.y), grid).map_or(Area::Hidden, Area::Drawn)
}

// How the target drew a record's subtree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Area {
    // In place, within bounds the walk did not know.
    #[default]
    Unknown,
    Hidden,
    Drawn(PixelBox),
    // Through the record's own surface, with no areas of what lies beneath
    // it: a change there changes all of it.
    Composite(PixelBox),
}

impl Area {
    pub(super) fn of(shown: ShownArea, grid: PixelGrid) -> Self {
        let pixels = |rect| PixelBox::of(rect, grid);
        match shown {
            ShownArea::Drawn(rect) => pixels(rect).map_or(Self::Hidden, Self::Drawn),
            ShownArea::Composite(rect) => pixels(rect).map_or(Self::Hidden, Self::Composite),
            ShownArea::Hidden => Self::Hidden,
            ShownArea::Unknown => Self::Unknown,
        }
    }

    #[inline]
    pub(super) fn from_reach(reach: Reach, kind: AreaKind, grid: PixelGrid) -> Self {
        match reach {
            Reach::Empty => Self::Hidden,
            Reach::Finite(rect) => match (PixelBox::of(rect, grid), kind) {
                (Some(pixels), AreaKind::Drawn) => Self::Drawn(pixels),
                (Some(pixels), AreaKind::Composite) => Self::Composite(pixels),
                (None, _) => Self::Hidden,
            },
            Reach::Unknown => Self::Unknown,
        }
    }

    fn split(self) -> (u8, PixelBox) {
        match self {
            Self::Unknown => (KIND_UNKNOWN, PixelBox::EMPTY),
            Self::Hidden => (KIND_HIDDEN, PixelBox::EMPTY),
            Self::Drawn(pixels) => (KIND_DRAWN, pixels),
            Self::Composite(pixels) => (KIND_COMPOSITE, pixels),
        }
    }

    fn join(kind: u8, pixels: PixelBox) -> Self {
        match kind {
            KIND_HIDDEN => Self::Hidden,
            KIND_DRAWN => Self::Drawn(pixels),
            KIND_COMPOSITE => Self::Composite(pixels),
            _ => Self::Unknown,
        }
    }
}

const KIND_UNKNOWN: u8 = 0;
const KIND_HIDDEN: u8 = 1;
const KIND_DRAWN: u8 = 2;
const KIND_COMPOSITE: u8 = 3;

const OWN_SHIFT: u8 = 2;
const OWN_MASK: u8 = 0b111;
const OWN_UNKNOWN: u8 = 0;
const OWN_HIDDEN: u8 = 1;
const OWN_SAME_AS_AREA: u8 = 2;
const OWN_DRAWN_RARE: u8 = 3;
const OWN_COMPOSITE_RARE: u8 = 4;

const HAS_ORIGIN_BIT: u8 = 1 << 5;

// What a record's own change takes of the target's areas: the part of the
// record's own area it covers, and where it lands when it reaches past
// that area, which the prediction of the frame's damage places anew.
#[derive(Clone, Copy)]
pub(super) struct OwnPart {
    pub(super) area: Area,
    pub(super) past: Option<PixelBox>,
}

// Tags for area, own area, and origin sit in one byte so `Shown` fits in 24 bytes.
// Records whose own area differs from `area` (neither equal nor hidden/unknown)
// spill their own `PixelBox` to `ShownTable::rare_own`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Shown {
    pub(super) generation: u32,
    origin: Point,
    area: PixelBox,
    flags: u8,
}

const _: () = assert!(size_of::<Shown>() == 24, "Shown stays 24 B");

impl Default for Shown {
    fn default() -> Self {
        Self {
            generation: 0,
            origin: Point { x: 0.0, y: 0.0 },
            area: PixelBox::EMPTY,
            flags: 0,
        }
    }
}

impl Shown {
    #[inline]
    fn same_area(generation: u32, area: Area, origin: Option<Point>) -> Self {
        let (area_kind, area_box) = area.split();
        let (origin_point, origin_bit) = match origin {
            Some(point) => (point, HAS_ORIGIN_BIT),
            None => (Point { x: 0.0, y: 0.0 }, 0),
        };
        Self {
            generation,
            origin: origin_point,
            area: area_box,
            flags: area_kind | (OWN_SAME_AS_AREA << OWN_SHIFT) | origin_bit,
        }
    }

    fn new(
        row: usize,
        generation: u32,
        area: Area,
        own: Area,
        origin: Option<Point>,
        prev_was_rare: bool,
        rare_own: &mut FxHashMap<u32, PixelBox>,
    ) -> Self {
        let (area_kind, area_box) = area.split();
        let (own_kind, own_box) = own.split();
        let (own_tag, rare_box) = match own_kind {
            KIND_UNKNOWN => (OWN_UNKNOWN, None),
            KIND_HIDDEN => (OWN_HIDDEN, None),
            kind if kind == area_kind && own_box == area_box => (OWN_SAME_AS_AREA, None),
            KIND_DRAWN => (OWN_DRAWN_RARE, Some(own_box)),
            _ => (OWN_COMPOSITE_RARE, Some(own_box)),
        };
        if let Some(pixels) = rare_box {
            insert_rare_own(row, pixels, rare_own);
        } else if prev_was_rare {
            remove_rare_own(row, rare_own);
        }
        let (origin_point, origin_bit) = match origin {
            Some(point) => (point, HAS_ORIGIN_BIT),
            None => (Point { x: 0.0, y: 0.0 }, 0),
        };
        Self {
            generation,
            origin: origin_point,
            area: area_box,
            flags: area_kind | (own_tag << OWN_SHIFT) | origin_bit,
        }
    }

    #[inline]
    fn is_rare_own(self) -> bool {
        matches!(
            (self.flags >> OWN_SHIFT) & OWN_MASK,
            OWN_DRAWN_RARE | OWN_COMPOSITE_RARE
        )
    }

    pub(super) fn area(self) -> Area {
        Area::join(self.flags & 3, self.area)
    }

    pub(super) fn own(self, row: usize, rare_own: &FxHashMap<u32, PixelBox>) -> Area {
        match (self.flags >> OWN_SHIFT) & OWN_MASK {
            OWN_HIDDEN => Area::Hidden,
            OWN_SAME_AS_AREA => self.area(),
            OWN_DRAWN_RARE => u32::try_from(row)
                .ok()
                .and_then(|key| rare_own.get(&key).copied())
                .map_or(Area::Unknown, Area::Drawn),
            OWN_COMPOSITE_RARE => u32::try_from(row)
                .ok()
                .and_then(|key| rare_own.get(&key).copied())
                .map_or(Area::Unknown, Area::Composite),
            _ => Area::Unknown,
        }
    }

    pub(super) fn origin(self) -> Option<Point> {
        ((self.flags & HAS_ORIGIN_BIT) != 0).then_some(self.origin)
    }

    // Where `within`, in the record's space, lies in the target at the
    // record's origin: drawn or hidden; `None` when the reach is not known
    // or the target did not draw the record in place.
    fn landing(self, within: Reach, grid: PixelGrid) -> Option<Area> {
        match (within, self.origin()) {
            (Reach::Empty, _) => Some(Area::Hidden),
            (Reach::Finite(rect), Some(origin)) => Some(area_at(rect, origin, grid)),
            _ => None,
        }
    }

    // The part of the record's own area that `within`, in the record's
    // space, covers, and where `within` lands when it reaches past the own
    // area, as a record whose own draws grow does.
    pub(super) fn own_part(
        self,
        row: usize,
        rare_own: &FxHashMap<u32, PixelBox>,
        within: Reach,
        grid: PixelGrid,
    ) -> OwnPart {
        let held = |area| OwnPart { area, past: None };
        match (self.landing(within, grid), self.own(row, rare_own)) {
            (None, own) => held(own),
            (Some(Area::Drawn(part)), Area::Hidden) => OwnPart {
                area: Area::Hidden,
                past: Some(part),
            },
            (Some(Area::Drawn(part)), Area::Drawn(own)) => {
                let kept = part.intersect(own);
                OwnPart {
                    area: kept.map_or(Area::Hidden, Area::Drawn),
                    past: (kept != Some(part)).then_some(part),
                }
            }
            (Some(Area::Drawn(part)), Area::Unknown) => held(Area::Drawn(part)),
            (Some(Area::Drawn(_)), own @ Area::Composite(_)) => held(own),
            (Some(_), _) => held(Area::Hidden),
        }
    }
}

#[derive(Default)]
pub(super) struct ShownTable {
    // By record row, how the target last drew the record.
    pub(super) rows: Vec<Shown>,
    // Sparse own-area boxes for records whose own area differs from `area`.
    pub(super) rare_own: FxHashMap<u32, PixelBox>,
    // Chunk-head candidates touched during a direct walk whose `ShownChunks`
    // entries may need invalidation at frame end.
    written_chunk_heads: Vec<RecordRef>,
    wrote_any: bool,
}

impl ShownTable {
    pub(super) fn get(&self, record: RecordRef) -> Option<Shown> {
        self.rows
            .get(record.id.index())
            .filter(|shown| shown.generation == record.generation)
            .copied()
    }

    pub(super) fn reserve_rows(&mut self, needed: usize) {
        if needed > self.rows.len() {
            if self.rows.capacity() == 0 {
                self.rows.reserve_exact(needed);
            }
            self.rows.resize(needed, Shown::default());
        }
    }

    pub(super) fn begin_direct(&mut self, slots: usize) {
        self.wrote_any = false;
        self.written_chunk_heads.clear();
        self.reserve_rows(slots);
    }

    pub(super) fn take_wrote_any(&mut self) -> bool {
        std::mem::take(&mut self.wrote_any)
    }

    pub(super) fn drain_written_chunk_heads(&mut self) -> std::vec::Drain<'_, RecordRef> {
        self.written_chunk_heads.drain(..)
    }

    pub(super) fn clear_written_chunk_heads(&mut self) {
        self.written_chunk_heads.clear();
    }

    pub(super) fn clear_rare_own(&mut self) {
        self.rare_own.clear();
    }

    pub(super) fn clear(&mut self) {
        self.rows = Vec::new();
        self.rare_own.clear();
        self.written_chunk_heads.clear();
        self.wrote_any = false;
    }

    pub(super) fn trim_growth_slack(&mut self) {
        self.rows.trim_growth_slack();
    }

    #[cold]
    #[inline(never)]
    fn grow_to_row(&mut self, needed: usize) {
        self.reserve_rows(needed);
    }

    #[cold]
    #[inline(never)]
    fn push_written_chunk_head(&mut self, record: RecordRef) {
        self.written_chunk_heads.push(record);
    }

    #[inline]
    fn write_areas(
        &mut self,
        record: RecordRef,
        area: Area,
        own: ShownOwn<Area>,
        origin: Option<Point>,
    ) {
        self.wrote_any = true;
        let row = record.id.index();
        if row >= self.rows.len() {
            self.grow_to_row(row + 1);
        }
        let slot = &mut self.rows[row];
        let prev_was_rare = slot.is_rare_own();
        *slot = match own {
            // Most records draw all they draw themselves: a leaf, and a
            // record drawn through its own surface.
            ShownOwn::SameAsArea => {
                if prev_was_rare {
                    remove_rare_own(row, &mut self.rare_own);
                }
                Shown::same_area(record.generation, area, origin)
            }
            ShownOwn::Empty => Shown::new(
                row,
                record.generation,
                area,
                Area::Hidden,
                origin,
                prev_was_rare,
                &mut self.rare_own,
            ),
            ShownOwn::Distinct(own_area) => Shown::new(
                row,
                record.generation,
                area,
                own_area,
                origin,
                prev_was_rare,
                &mut self.rare_own,
            ),
        };
    }
}

// Writes per-record shown areas straight into a `TargetState`'s table during an
// uncullled walk of the whole scene without allocating an intermediate list.
pub(crate) struct ShownDirectWriter<'a> {
    table: &'a mut ShownTable,
    grid: PixelGrid,
    chunk_mask: Option<&'a ShownChunkMask>,
}

impl<'a> ShownDirectWriter<'a> {
    pub(super) fn new(
        table: &'a mut ShownTable,
        grid: PixelGrid,
        chunk_mask: Option<&'a ShownChunkMask>,
    ) -> Self {
        Self {
            table,
            grid,
            chunk_mask,
        }
    }

    #[inline]
    pub(crate) fn reborrow(&mut self) -> ShownDirectWriter<'_> {
        ShownDirectWriter {
            table: self.table,
            grid: self.grid,
            chunk_mask: self.chunk_mask,
        }
    }

    #[inline]
    fn note_chunk_head(&mut self, record: RecordRef) {
        if let Some(mask) = self.chunk_mask
            && ShownChunks::mask_may_hold(mask, record)
        {
            self.table.push_written_chunk_head(record);
        }
    }

    pub(crate) fn write_hidden(&mut self, record: RecordRef) {
        self.note_chunk_head(record);
        self.table
            .write_areas(record, Area::Hidden, ShownOwn::SameAsArea, None);
    }

    #[inline]
    pub(crate) fn write_reach(
        &mut self,
        record: RecordRef,
        kind: AreaKind,
        reach: Reach,
        own: ShownOwn<Reach>,
        origin: Option<Point>,
    ) {
        self.note_chunk_head(record);
        let area = Area::from_reach(reach, kind, self.grid);
        let own = match own {
            ShownOwn::Empty => ShownOwn::Empty,
            ShownOwn::SameAsArea => ShownOwn::SameAsArea,
            ShownOwn::Distinct(own_reach) => {
                ShownOwn::Distinct(Area::from_reach(own_reach, AreaKind::Drawn, self.grid))
            }
        };
        self.table.write_areas(record, area, own, origin);
    }
}

#[cold]
#[inline(never)]
fn insert_rare_own(row: usize, pixels: PixelBox, rare_own: &mut FxHashMap<u32, PixelBox>) {
    let key = u32::try_from(row).expect("shown row index fits in u32");
    rare_own.insert(key, pixels);
}

#[cold]
#[inline(never)]
fn remove_rare_own(row: usize, rare_own: &mut FxHashMap<u32, PixelBox>) {
    let key = u32::try_from(row).expect("shown row index fits in u32");
    rare_own.remove(&key);
}

// Writes into `table`, at each record's row, the areas that `shown` took on
// `grid`; the rows grow to take a record. Kept out of line so its registers do
// not depend on its caller's.
#[inline(never)]
pub(super) fn record_shown(table: &mut ShownTable, shown: &[ShownRecord], grid: PixelGrid) {
    let max_needed = shown
        .iter()
        .map(|entry| entry.record.id.index() + 1)
        .max()
        .unwrap_or(0);
    table.reserve_rows(max_needed);
    for entry in shown {
        let area = Area::of(entry.area(), grid);
        let own = if entry.own_equals_area() {
            ShownOwn::SameAsArea
        } else {
            ShownOwn::Distinct(Area::of(entry.own(), grid))
        };
        table.write_areas(entry.record, area, own, entry.origin());
    }
}
