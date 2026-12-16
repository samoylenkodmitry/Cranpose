// Compact per-record shown state kept by `TargetState`.

use cranpose_render_common::scene_store::Reach;
use cranpose_ui_graphics::{Point, Rect};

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
const HAS_ORIGIN_BIT: u8 = 1 << 4;

// What a record's own change takes of the target's areas: the part of the
// record's own area it covers, and where it lands when it reaches past
// that area, which the prediction of the frame's damage places anew.
#[derive(Clone, Copy)]
pub(super) struct OwnPart {
    pub(super) area: Area,
    pub(super) past: Option<PixelBox>,
}

// Tags for area, own area, and origin sit in one byte so `Shown` fits in 32 bytes.
#[derive(Clone, Copy, Debug)]
pub(super) struct Shown {
    pub(super) generation: u32,
    origin: Point,
    area: PixelBox,
    own: PixelBox,
    flags: u8,
}

const _: () = assert!(size_of::<Shown>() == 32, "Shown stays 32 B");

impl Default for Shown {
    fn default() -> Self {
        Self {
            generation: 0,
            origin: Point { x: 0.0, y: 0.0 },
            area: PixelBox::EMPTY,
            own: PixelBox::EMPTY,
            flags: 0,
        }
    }
}

impl Shown {
    fn new(generation: u32, area: Area, own: Area, origin: Option<Point>) -> Self {
        let (area_kind, area_box) = area.split();
        let (own_kind, own_box) = own.split();
        let (origin_point, origin_bit) = match origin {
            Some(point) => (point, HAS_ORIGIN_BIT),
            None => (Point { x: 0.0, y: 0.0 }, 0),
        };
        Self {
            generation,
            origin: origin_point,
            area: area_box,
            own: own_box,
            flags: area_kind | (own_kind << 2) | origin_bit,
        }
    }

    pub(super) fn area(self) -> Area {
        Area::join(self.flags & 3, self.area)
    }

    pub(super) fn own(self) -> Area {
        Area::join((self.flags >> 2) & 3, self.own)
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
    pub(super) fn own_part(self, within: Reach, grid: PixelGrid) -> OwnPart {
        let held = |area| OwnPart { area, past: None };
        match (self.landing(within, grid), self.own()) {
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

// Writes into `rows`, at each record's row, the areas that `shown` took on
// `grid`; the rows grow to take a record. The loop is a function of its own
// so that its registers do not depend on its caller's.
#[inline(never)]
pub(super) fn record_shown(rows: &mut Vec<Shown>, shown: &[ShownRecord], grid: PixelGrid) {
    for shown in shown {
        let row = shown.record.id.index();
        if row >= rows.len() {
            rows.resize(row + 1, Shown::default());
        }
        let area = Area::of(shown.area(), grid);
        // Most records draw all they draw themselves: a leaf, and a
        // record drawn through its own surface.
        let own = if shown.own_equals_area() {
            area
        } else {
            Area::of(shown.own(), grid)
        };
        rows[row] = Shown::new(shown.record.generation, area, own, shown.origin());
    }
}
