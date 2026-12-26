// Compact per-record shown state kept by `TargetState`.

use cranpose_render_common::scene_store::Reach;
use cranpose_ui_graphics::{FxHashMap, Point, Rect};

use super::pixel_box::{PixelBox, PixelGrid};
use crate::collect::{ShownArea, ShownRecord};

// The area `rect` takes in the pixels of `grid`, placed at `origin`.
pub(super) fn area_at(rect: Rect, origin: Point, grid: PixelGrid) -> Area {
    PixelBox::of(rect.translate(origin.x, origin.y), grid).map_or(Area::Hidden, Area::Drawn)
}

// How the target drew a record's subtree.
#[derive(Clone, Copy, Debug, Default)]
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
// spill their own `PixelBox` to `TargetState::rare_own`.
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
            let key = u32::try_from(row).expect("shown row index fits in u32");
            rare_own.insert(key, pixels);
        } else if prev_was_rare {
            let key = u32::try_from(row).expect("shown row index fits in u32");
            rare_own.remove(&key);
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

#[cold]
#[inline(never)]
fn grow_rows_for(rows: &mut Vec<Shown>, remaining: &[ShownRecord]) {
    let max_row = remaining
        .iter()
        .map(|entry| entry.record.id.index())
        .max()
        .unwrap_or(0);
    let needed = max_row + 1;
    if needed > rows.len() {
        if rows.capacity() == 0 {
            rows.reserve_exact(needed);
        }
        rows.resize(needed, Shown::default());
    }
}

#[cold]
#[inline(never)]
fn remove_rare_own(row: usize, rare_own: &mut FxHashMap<u32, PixelBox>) {
    let key = u32::try_from(row).expect("shown row index fits in u32");
    rare_own.remove(&key);
}

// Writes into `rows`, at each record's row, the areas that `shown` took on
// `grid`; the rows grow to take a record. The loop is a function of its own
// so that its registers do not depend on its caller's.
#[inline(never)]
pub(super) fn record_shown(
    rows: &mut Vec<Shown>,
    rare_own: &mut FxHashMap<u32, PixelBox>,
    shown: &[ShownRecord],
    grid: PixelGrid,
) {
    for (idx, entry) in shown.iter().enumerate() {
        let row = entry.record.id.index();
        if row >= rows.len() {
            grow_rows_for(rows, &shown[idx..]);
        }
        let slot = &mut rows[row];
        let prev_was_rare = slot.is_rare_own();
        let area = Area::of(entry.area(), grid);
        // Most records draw all they draw themselves: a leaf, and a
        // record drawn through its own surface.
        *slot = if entry.own_equals_area() {
            if prev_was_rare {
                remove_rare_own(row, rare_own);
            }
            Shown::same_area(entry.record.generation, area, entry.origin())
        } else {
            let own = Area::of(entry.own(), grid);
            Shown::new(
                row,
                entry.record.generation,
                area,
                own,
                entry.origin(),
                prev_was_rare,
                rare_own,
            )
        };
    }
}
