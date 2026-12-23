// Where everything on the wall lies: the grid of tiles, the picture frame
// in its middle, and the slabs, plate and lamp around the frame.

use cranpose_ui::{Point, Rect, Size};

// How many times smaller each copy is than the wall that holds it.
pub(super) const STEP: f32 = 2.2;

// A tile's place in the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Cell {
    pub column: i32,
    pub row: i32,
}

// The four corners of a tile, top left, top right, bottom left and bottom
// right, that take a painted ornament.
pub(super) type Corners = [bool; 4];

// What a tile of the grid shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Ground {
    // A picture of its own.
    Painted(Corners),
    // Bare glaze beside a slab or the frame.
    Bare,
    // A part of a picture that spans several tiles.
    Shared,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PlacedTile {
    pub cell: Cell,
    pub rect: Rect,
    pub ground: Ground,
}

// The wall's layout in its own points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WallPlan {
    pub size: Size,
    // The size of a pixel of the wall's painting.
    pixel: f32,
    // The unit that lettering, mouldings and shadows are sized in.
    pub u: f32,
    pub tile: f32,
    columns: i32,
    rows: i32,
    // The top of the first row, above the wall's edge or on it.
    top: f32,
    // The picture in the frame, which shows the whole wall.
    pub opening: Rect,
    pub band: f32,
    pub plate: Rect,
    pub lamp: Rect,
    pub legend: Rect,
    pub slider: Rect,
    pub hint: Rect,
    pub vase: Rect,
    pub ship: Rect,
}

// What sets the two layouts apart: a wide wall, and a phone's upright one.
struct Proportions {
    columns: i32,
    // Points of the wall's width to a unit.
    unit: f32,
    // The frame's width.
    band: f32,
    // The slabs' widths and heights, in tiles.
    legend: (f32, f32),
    slider: (f32, f32),
    hint: (f32, f32),
}

impl Proportions {
    fn of(size: Size) -> Self {
        if size.width >= size.height * 1.2 {
            let unit = size.width.min(size.height * 1.6) / 100.0;
            Self {
                columns: 2 * whole((size.width / size.height * 4.3).clamp(5.0, 18.0)),
                unit,
                band: 3.0 * unit,
                legend: (8.0, 1.0),
                // Both take one row of tiles.
                slider: (6.0, 0.58),
                hint: (6.0, 0.42),
            }
        } else {
            // Of a phone's eight columns the frame hides four, so two stay
            // free on each side of it for the large pictures. A squarer
            // wall takes more, until the frame and the slabs above and
            // below it fit into its rows.
            Self {
                columns: 2 * whole((6.4 * size.width / size.height).ceil().max(4.0)),
                unit: size.width / 58.0,
                band: size.width * (0.5 - 1.0 / STEP) * 0.5,
                legend: (6.0, 2.0),
                slider: (6.0, 1.0),
                hint: (6.0, 1.0),
            }
        }
    }
}

impl WallPlan {
    // The plan of a wall of `size` that is painted with `density` pixels to a
    // point.
    pub(super) fn new(size: Size, density: f32) -> Self {
        let pixel = 1.0 / density;
        let shape = Proportions::of(size);
        let (u, band) = (shape.unit, shape.band);
        let tile = size.width / shape.columns as f32;
        let middle = size.width * 0.5;
        let across = |width: f32, y: f32, height: f32| Rect {
            x: middle - width * 0.5,
            y,
            width,
            height,
        };
        let slab = |(width, height): (f32, f32), y: f32| {
            in_whole(across(width * tile, y, height * tile), pixel)
        };
        let lamp_height = 1.05 * u;
        let plate_height = 3.6 * u;
        // From the legend's top down to the slider's, everything has to take
        // whole rows of tiles. What is left over is spread as air.
        let tall = shape.legend.1 * tile
            + lamp_height
            + 2.0 * band
            + size.height / STEP
            + 1.4 * u
            + plate_height
            + 0.5 * u;
        let rows = (tall / tile + 0.1).ceil();
        let air = rows * tile - tall;
        let below = (shape.slider.1 + shape.hint.1) * tile;
        let legend_top = (size.height - rows * tile - below) * 0.5;
        let lamp_top = legend_top + shape.legend.1 * tile + 0.55 * air;
        let lamp = across(20.0 * u, lamp_top, lamp_height);
        let opening = Rect {
            x: size.width * 0.5 * (1.0 - 1.0 / STEP),
            y: lamp_top + lamp_height + band,
            width: size.width / STEP,
            height: size.height / STEP,
        };
        let foot = opening.y + opening.height + band;
        let plate = across(13.5 * u, foot + 1.4 * u + 0.2 * air, plate_height);
        let slider_top = legend_top + rows * tile;
        // The first row starts above the wall's edge.
        let top = legend_top - (legend_top / tile).ceil().max(0.0) * tile;
        // The large pictures hang in the middle of the free columns beside
        // the frame.
        let free = (opening.x - band) / tile;
        let column = ((free - 2.0) * 0.5 + 0.5).floor().max(0.0);
        let row = ((opening.y + opening.height * 0.5 - top) / tile - 1.5).round();
        let picture = |x: f32| Rect {
            x,
            y: top + row * tile,
            width: 2.0 * tile,
            height: 3.0 * tile,
        };
        Self {
            size,
            pixel,
            u,
            tile,
            columns: shape.columns,
            rows: whole((size.height - top) / tile + 0.49),
            top,
            opening,
            band,
            plate,
            lamp,
            legend: slab(shape.legend, legend_top),
            slider: slab(shape.slider, slider_top),
            hint: slab(shape.hint, slider_top + shape.slider.1 * tile),
            vase: picture(column * tile),
            ship: picture(size.width - (column + 2.0) * tile),
        }
    }

    // The frame with its moulding.
    pub(super) fn frame(&self) -> Rect {
        expanded(self.opening, self.band)
    }

    // The point of the wall that lies in the same place in its picture.
    pub(super) fn focus(&self) -> Point {
        let share = 1.0 / (1.0 - 1.0 / STEP);
        Point::new(self.opening.x * share, self.opening.y * share)
    }

    // Where the middle of `rect` lies, in shares of the wall.
    pub(super) fn share_of(&self, rect: Rect) -> Point {
        Point::new(
            (rect.x + rect.width * 0.5) / self.size.width,
            (rect.y + rect.height * 0.5) / self.size.height,
        )
    }

    // The tiles that show, row by row.
    pub(super) fn tiles(&self) -> impl Iterator<Item = PlacedTile> + '_ {
        let hidden = expanded(self.opening, self.band * 0.9);
        (0..self.rows)
            .flat_map(move |row| (0..self.columns).map(move |column| Cell { column, row }))
            .map(|cell| (cell, self.cell_rect(cell)))
            .filter(move |(cell, rect)| !holds(hidden, *rect) && !self.under_slab(*cell))
            .map(move |(cell, rect)| PlacedTile {
                cell,
                rect,
                ground: self.ground(cell),
            })
    }

    // How many tiles the grid has across and down.
    pub(super) fn grid(&self) -> (i32, i32) {
        (self.columns, self.rows)
    }

    fn cell_rect(&self, cell: Cell) -> Rect {
        let rect = Rect {
            x: cell.column as f32 * self.tile,
            y: self.top + cell.row as f32 * self.tile,
            width: self.tile,
            height: self.tile,
        };
        in_whole(rect, self.pixel)
    }

    // A long slab takes the place of the tiles under it.
    fn under_slab(&self, cell: Cell) -> bool {
        self.lies_under(cell, &[self.legend, self.slider, self.hint])
    }

    // Whether `cell` keeps free of a picture of its own.
    fn is_bare(&self, cell: Cell) -> bool {
        let frame = self.frame();
        self.lies_under(
            cell,
            &[
                self.legend,
                self.slider,
                self.hint,
                frame,
                self.plate,
                self.lamp,
            ],
        ) || self.is_shared(cell)
    }

    fn is_shared(&self, cell: Cell) -> bool {
        self.lies_under(cell, &[self.vase, self.ship])
    }

    fn lies_under(&self, cell: Cell, things: &[Rect]) -> bool {
        let rect = self.cell_rect(cell);
        things
            .iter()
            .any(|thing| overlaps(rect, *thing, 0.1 * self.tile))
    }

    fn ground(&self, cell: Cell) -> Ground {
        // An ornament stands where four tiles meet, so each of the four has
        // to leave its quarter free.
        let corner = |right: i32, down: i32| {
            let (column, row) = (cell.column + right, cell.row + down);
            [(-1, -1), (0, -1), (-1, 0), (0, 0)].iter().all(|step| {
                !self.is_bare(Cell {
                    column: column + step.0,
                    row: row + step.1,
                })
            })
        };
        if self.is_shared(cell) {
            Ground::Shared
        } else if self.is_bare(cell) {
            Ground::Bare
        } else {
            Ground::Painted([corner(0, 0), corner(1, 0), corner(0, 1), corner(1, 1)])
        }
    }
}

// Whether `outer` holds all of `inner`.
fn holds(outer: Rect, inner: Rect) -> bool {
    inner.x > outer.x
        && inner.y > outer.y
        && inner.x + inner.width < outer.x + outer.width
        && inner.y + inner.height < outer.y + outer.height
}

// Whether `a` and `b` share more than `slack` of their extents.
fn overlaps(a: Rect, b: Rect, slack: f32) -> bool {
    a.x + a.width > b.x + slack
        && a.x + slack < b.x + b.width
        && a.y + a.height > b.y + slack
        && a.y + slack < b.y + b.height
}

// `rect` with its sides on the nearest whole pixels, so two that touch leave
// no pixel between them.
fn in_whole(rect: Rect, pixel: f32) -> Rect {
    let whole = |place: f32| (place / pixel).round() * pixel;
    let (x, y) = (whole(rect.x), whole(rect.y));
    Rect {
        x,
        y,
        width: whole(rect.x + rect.width) - x,
        height: whole(rect.y + rect.height) - y,
    }
}

fn expanded(rect: Rect, by: f32) -> Rect {
    Rect {
        x: rect.x - by,
        y: rect.y - by,
        width: rect.width + 2.0 * by,
        height: rect.height + 2.0 * by,
    }
}

#[expect(clippy::cast_possible_truncation, reason = "a few dozen tiles")]
fn whole(count: f32) -> i32 {
    count.round() as i32
}
