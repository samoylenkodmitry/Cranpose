//! How a placed shape paints its rows: the loops each kind of coverage
//! runs, and the coverage of a pixel.

use super::{
    BlendMode, BrushSampler, COLUMN_BAND, ClipBounds, CornerRadii, DitherAxis, DitheredLine,
    FillRow, GradientColors, NO_RUN, Pixel, Point, Rect, RenderDiagnostics, RoundedFill, RowRuns,
    Target, UNIT, blend_row, color_to_rgba, opaque_bytes, sample_brush_rgba, shape_sdf, unit_byte,
};

// A placed shape's rows to paint. Each kind of coverage paints them through
// its own copy of the loop: the work a kind does once per shape, such as an
// arc's sines or a line's direction, then stays out of the other kinds'
// rows, where the compiler would otherwise hoist it for every shape.
pub(super) struct ShapeRows<'a, 'p, P> {
    pub(super) target: &'a mut Target<'p, P>,
    pub(super) draw: &'a crate::scene::DrawShape,
    pub(super) rect: Rect,
    pub(super) clip_bounds: ClipBounds,
    pub(super) dither_origin: Point,
    // The pixel the brush leaves on a pixel it covers whole, when it is an
    // opaque solid colour.
    pub(super) opaque: Option<P>,
    pub(super) diagnostics: &'a RenderDiagnostics,
}

impl<'p, P: Pixel> ShapeRows<'_, 'p, P> {
    // Paints a fill of the rect, or of the rounded rect with `radii`: the
    // pixels that lie in it whole, and the share of each pixel that the edge
    // of a corner cuts.
    pub(super) fn fill(mut self, radii: Option<(Rect, &CornerRadii)>) {
        let rounded = radii.map(|(rect, radii)| RoundedFill::smooth(rect, radii));
        let rounded = rounded.as_ref();
        let brush = BrushSampler::new(&self.draw.brush, self.rect);
        if self.opaque.is_some() || brush.is_solid() {
            let color = color_to_rgba(brush.color_at(Point::new(0.0, 0.0)));
            return self.fill_solid(color, rounded);
        }
        if brush.has_uniform_rows() {
            return self.fill_uniform_rows(rounded);
        }
        let run = |y: f32, min_x: i32, max_x: i32| match rounded {
            Some(fill) => fill.run(y, min_x, max_x),
            None => (min_x, max_x),
        };
        let uniform_columns = brush.has_uniform_columns()
            && brush.is_opaque()
            && self.draw.blend_mode == BlendMode::SrcOver;
        if !uniform_columns {
            return self.paint(
                |y, min_x, max_x| match rounded {
                    Some(fill) => fill.covered(y, min_x, max_x),
                    None => [(min_x, max_x), NO_RUN],
                },
                |point| Coverage::of(rounded.map_or(1.0, |fill| fill.coverage(point))),
            );
        }
        let ClipBounds { min_y, max_y, .. } = self.clip_bounds;
        self.within_rows(min_y, max_y).fill_uniform_columns(run);
        if let Some(fill) = rounded {
            let (top, bottom) = fill.corner_rows(min_y, max_y);
            for (min_y, max_y) in [(min_y, top), (bottom, max_y)] {
                self.within_rows(min_y, max_y).paint(
                    |y, min_x, max_x| fill.cut_runs(y, min_x, max_x),
                    |point| Coverage::of(fill.coverage(point)),
                );
            }
        }
    }

    // The part of these rows from `min_y` to `max_y`, for one pass over them.
    fn within_rows(&mut self, min_y: i32, max_y: i32) -> ShapeRows<'_, 'p, P> {
        ShapeRows {
            target: &mut *self.target,
            draw: self.draw,
            rect: self.rect,
            clip_bounds: ClipBounds {
                min_y,
                max_y,
                ..self.clip_bounds
            },
            dither_origin: self.dither_origin,
            opaque: self.opaque,
            diagnostics: self.diagnostics,
        }
    }

    // Paints a fill of one color. A color that blends keeps what it left over
    // each byte it met before in a table.
    #[inline(never)]
    fn fill_solid(self, color: [f32; 4], rounded: Option<&RoundedFill>) {
        if color[3] <= 0.0 {
            return;
        }
        let Self {
            target,
            draw,
            clip_bounds,
            opaque,
            diagnostics,
            ..
        } = self;
        let ClipBounds {
            min_x,
            min_y,
            max_x,
            max_y,
        } = clip_bounds;
        let paint = P::paint(color, draw.blend_mode);
        let mut table = None;
        let mut inside = |pixels: &mut [P]| match opaque {
            Some(pixel) => P::fill(pixels, pixel),
            None => P::blend_run(pixels, paint, &mut table, diagnostics),
        };
        // No corner cuts the rows between, so they share one run.
        let (top, bottom, (start, end)) = match rounded {
            Some(fill) => {
                let (top, bottom) = fill.corner_rows(min_y, max_y);
                (top, bottom, fill.run(top as f32 + 0.5, min_x, max_x))
            }
            None => (min_y, max_y, (min_x, max_x)),
        };
        for py in top..bottom {
            inside(target.row(py, start, end));
        }
        let edge = EdgePaint::<P>::new(color, draw.blend_mode);
        for py in (min_y..top).chain(bottom..max_y) {
            let row = PlacedRow::new(rounded, py, clip_bounds);
            inside(target.row(py, row.start, row.end));
            if let Some(cut) = row.cut {
                cut.paint(target, py, clip_bounds, |_, pixel, coverage| {
                    edge.blend(pixel, coverage, diagnostics);
                });
            }
        }
    }

    // Paints a fill whose brush gives every pixel of a row one color, such
    // as a gradient that runs straight down: the pixels [`Self::paint`]
    // paints, with each row's colors worked out once. The pixels that a corner
    // of `rounded` cuts take their share of the same colors.
    fn fill_uniform_rows(self, rounded: Option<&RoundedFill>) {
        match P::GRADIENT {
            GradientColors::Plain => self.fill_plain_rows(rounded),
            GradientColors::Dithered => self.fill_dithered_rows(rounded),
        }
    }

    // The rows of a format that takes a gradient's colors as they are.
    #[inline(never)]
    fn fill_plain_rows(self, rounded: Option<&RoundedFill>) {
        let (target, diagnostics) = (self.target, self.diagnostics);
        let brush = BrushSampler::new(&self.draw.brush, self.rect);
        let blend_mode = self.draw.blend_mode;
        for py in self.clip_bounds.min_y..self.clip_bounds.max_y {
            let row = PlacedRow::new(rounded, py, self.clip_bounds);
            let color = color_to_rgba(brush.color_at(Point::new(row.x(), row.y)));
            // A row whose color covers it opaquely takes the color's
            // pixel, as a row of an opaque solid fill does.
            if blend_mode == BlendMode::SrcOver && color[3] >= 1.0 {
                let pixels = target.row(py, row.start, row.end);
                P::fill(pixels, P::opaque(opaque_bytes(color)));
            } else {
                let run = (row.start, row.end);
                blend_row(target, py, run, color, blend_mode, diagnostics);
            }
            if let Some(cut) = row.cut {
                let edge = EdgePaint::<P>::new(color, blend_mode);
                cut.paint(target, py, self.clip_bounds, |_, pixel, coverage| {
                    edge.blend(pixel, coverage, diagnostics);
                });
            }
        }
    }

    // The rows of a format that dithers a gradient: each row's colors are
    // worked out once for the four columns of the dither pattern instead of
    // once a pixel.
    #[inline(never)]
    fn fill_dithered_rows(self, rounded: Option<&RoundedFill>) {
        let (target, diagnostics) = (self.target, self.diagnostics);
        let brush = BrushSampler::new(&self.draw.brush, self.rect);
        let columns = DitherAxis::new(self.dither_origin.x);
        let blend_mode = self.draw.blend_mode;
        for py in self.clip_bounds.min_y..self.clip_bounds.max_y {
            let row = PlacedRow::new(rounded, py, self.clip_bounds);
            let colors = *DitheredLine::row(&brush, row.x(), row.y, self.dither_origin).colors();
            if let Some(cut) = row.cut {
                let edges = colors.map(|color| EdgePaint::<P>::new(color, blend_mode));
                cut.paint(target, py, self.clip_bounds, |x, pixel, coverage| {
                    edges[columns.cell(x)].blend(pixel, coverage, diagnostics);
                });
            }
            let cells = colors.map(|color| {
                (blend_mode == BlendMode::SrcOver && color[3] >= 1.0)
                    .then(|| P::opaque(opaque_bytes(color)))
            });
            let opaque = match cells {
                [Some(a), Some(b), Some(c), Some(d)] => Some([a, b, c, d]),
                _ => None,
            };
            let paints = colors.map(|color| P::paint(color, blend_mode));
            let pixels = target.row(py, row.start, row.end);
            if let Some(pattern) = opaque
                && let Some(first) = columns.stepping_cell(row.start, row.end)
            {
                P::fill_pattern(pixels, [0, 1, 2, 3].map(|step| pattern[(first + step) & 3]));
                continue;
            }
            for (px, dst) in (row.start..).zip(pixels) {
                let cell = columns.cell(px);
                match cells[cell] {
                    Some(pixel) => *dst = pixel,
                    None if colors[cell][3] > 0.0 => {
                        dst.blend_paint(&paints[cell], 1.0, diagnostics);
                    }
                    None => {}
                }
            }
        }
    }

    // Paints a fill whose opaque brush gives every pixel of a column one
    // color, such as a gradient that runs straight across: the pixels
    // [`Self::paint`] paints, with each column's bytes worked out once for
    // the four rows of the dither pattern instead of once a pixel.
    #[inline(never)]
    fn fill_uniform_columns(self, runs: impl Fn(f32, i32, i32) -> (i32, i32)) {
        let Self {
            target,
            draw,
            rect,
            clip_bounds,
            dither_origin,
            ..
        } = self;
        let brush = BrushSampler::new(&draw.brush, rect);
        let rows = DitherAxis::new(dither_origin.y);
        let top = clip_bounds.min_y as f32 + 0.5;
        let mut band = [[P::opaque([0, 0, 0, 255]); 4]; COLUMN_BAND];
        let mut left = clip_bounds.min_x;
        while left < clip_bounds.max_x {
            let right = left
                .saturating_add(COLUMN_BAND as i32)
                .min(clip_bounds.max_x);
            for (cells, px) in band.iter_mut().zip(left..right) {
                let x = px as f32 + 0.5;
                *cells = match P::GRADIENT {
                    GradientColors::Dithered => DitheredLine::column(&brush, x, top, dither_origin)
                        .colors()
                        .map(|color| P::opaque(opaque_bytes(color))),
                    GradientColors::Plain => {
                        let color = color_to_rgba(brush.color_at(Point::new(x, top)));
                        [P::opaque(opaque_bytes(color)); 4]
                    }
                };
            }
            for py in clip_bounds.min_y..clip_bounds.max_y {
                let cell = rows.cell(py);
                let (start, end) = runs(py as f32 + 0.5, left, right);
                if start >= end {
                    continue;
                }
                let first = (start - left) as usize;
                for (dst, cells) in target.row(py, start, end).iter_mut().zip(&band[first..]) {
                    *dst = cells[cell];
                }
            }
            left = right;
        }
    }

    // Paints the pixels of each row's `runs` by their `coverage`, which
    // is not asked again for the pixels a coverage settles. Out of line,
    // as [`draw_shadow`] is.
    #[inline(never)]
    pub(super) fn paint(
        self,
        runs: impl Fn(f32, i32, i32) -> RowRuns,
        coverage: impl Fn(Point) -> Coverage,
    ) {
        self.paint_rows(runs, coverage, None);
    }

    // Paints a stroke as `paint` does. With a `mirror`, twice the x of the
    // line the stroke is symmetric about, a pixel right of the line takes
    // the coverage its twin left of it took in the same row: their
    // distances to the stroke are the same bits, as the caller checked.
    #[inline(never)]
    pub(super) fn paint_stroke(
        self,
        runs: impl Fn(f32, i32, i32) -> RowRuns,
        coverage: impl Fn(Point) -> Coverage,
        mirror: Option<i32>,
    ) {
        self.paint_rows(runs, coverage, mirror);
    }

    #[inline]
    fn paint_rows(
        self,
        runs: impl Fn(f32, i32, i32) -> RowRuns,
        coverage: impl Fn(Point) -> Coverage,
        mirror: Option<i32>,
    ) {
        let Self {
            target,
            draw,
            rect,
            clip_bounds,
            dither_origin,
            opaque,
            diagnostics,
        } = self;
        let paint = ShapePaint::<P>::new(
            BrushSampler::new(&draw.brush, rect),
            dither_origin,
            draw.blend_mode,
        );
        let settles = clip_bounds.within(SETTLED_COORDINATES);
        let mut left = [0.0; MIRROR_SPAN];
        for py in clip_bounds.min_y..clip_bounds.max_y {
            let center_y = py as f32 + 0.5;
            // The pixels left of the mirror line whose coverage `left`
            // holds, one run of them from the row's first.
            let mut kept: Option<(i32, i32)> = None;
            for (start, end) in runs(center_y, clip_bounds.min_x, clip_bounds.max_x) {
                let mut settled = Coverage::of(0.0);
                for (px, dst) in (start..).zip(target.row(py, start, end)) {
                    let center_x = px as f32 + 0.5;
                    let twin = mirror.map(|mirror| mirror - 1 - px);
                    let coverage = match (twin, kept) {
                        (Some(twin), Some((from, to)))
                            if twin < px && (from..to).contains(&twin) =>
                        {
                            // The next pixel this run works out itself
                            // takes no count the twins skipped.
                            settled.next = 0;
                            left[twin.abs_diff(from) as usize]
                        }
                        _ => {
                            let value = if settled.next > 0 {
                                settled.next -= 1;
                                settled.value
                            } else {
                                settled = coverage(Point::new(center_x, center_y));
                                if !settles {
                                    settled.next = 0;
                                }
                                settled.value
                            };
                            if let Some(twin) = twin
                                && twin > px
                            {
                                kept = keep_left(&mut left, kept, px, value);
                            }
                            value
                        }
                    };
                    if coverage <= 0.0 {
                        continue;
                    }
                    if let Some(pixel) = opaque
                        && coverage >= 1.0
                    {
                        *dst = pixel;
                        continue;
                    }
                    paint.blend(dst, Point::new(center_x, center_y), coverage, diagnostics);
                }
            }
        }
    }
}

// A row of a fill within the bounds of its drawing.
struct PlacedRow<'a> {
    y: f32,
    // The run of pixels that the fill covers whole.
    start: i32,
    end: i32,
    cut: Option<CutRow<'a>>,
}

// A row of a rounded fill with pixels that a corner cuts.
struct CutRow<'a> {
    fill: &'a RoundedFill,
    row: FillRow,
    y: f32,
}

impl<'a> PlacedRow<'a> {
    #[inline]
    fn new(rounded: Option<&'a RoundedFill>, py: i32, bounds: ClipBounds) -> Self {
        let y = py as f32 + 0.5;
        let (min_x, max_x) = (bounds.min_x, bounds.max_x);
        let Some(fill) = rounded else {
            return Self {
                y,
                start: min_x,
                end: max_x,
                cut: None,
            };
        };
        let row = fill.row(y);
        Self {
            y,
            start: row.whole.0.max(min_x),
            end: row.whole.1.min(max_x),
            cut: ((row.start, row.end) != row.whole).then_some(CutRow { fill, row, y }),
        }
    }

    // The x of the first pixel's centre.
    fn x(&self) -> f32 {
        self.start as f32 + 0.5
    }
}

impl CutRow<'_> {
    // Calls `paint` with the place of each pixel that a corner cuts, with the
    // pixel and with the share of it that the fill covers.
    #[inline]
    fn paint<P: Pixel>(
        &self,
        target: &mut Target<'_, P>,
        py: i32,
        bounds: ClipBounds,
        mut paint: impl FnMut(i32, &mut P, f32),
    ) {
        let first = self.row.start.max(bounds.min_x);
        let pixels = target.row(py, first, self.row.end.min(bounds.max_x));
        self.fill.paint_cut(self.row, self.y, |x, coverage| {
            let place = usize::try_from(x - first).ok();
            if let Some(pixel) = place.and_then(|place| pixels.get_mut(place)) {
                paint(x, pixel, coverage);
            }
        });
    }
}

// What the pixels at the edge of a fill blend. Over an opaque color they blend
// the bytes that the pixels inside take, as a glyph's pixels do, so two colors
// of the same bytes draw the same edge.
enum EdgePaint<P: Pixel> {
    Bytes([u8; 4]),
    Paint(P::Paint),
}

impl<P: Pixel> EdgePaint<P> {
    fn new(color: [f32; 4], blend_mode: BlendMode) -> Self {
        if blend_mode == BlendMode::SrcOver {
            let [red, green, blue, _] = opaque_bytes(color);
            return Self::Bytes([red, green, blue, unit_byte(color[3])]);
        }
        Self::Paint(P::paint(color, blend_mode))
    }

    #[inline]
    fn blend(&self, pixel: &mut P, coverage: f32, diagnostics: &RenderDiagnostics) {
        match self {
            Self::Bytes([red, green, blue, alpha]) => {
                let alpha = unit_byte(UNIT[usize::from(*alpha)] * coverage);
                pixel.blend_bytes([*red, *green, *blue, alpha]);
            }
            Self::Paint(paint) => pixel.blend_paint(paint, coverage, diagnostics),
        }
    }
}

// What the pixels of a shape blend: the one paint of a solid brush, worked
// out once a shape and lent to each pixel, or the brush sampled at each
// pixel.
struct ShapePaint<'a, P: Pixel> {
    solid: Option<P::Paint>,
    brush: BrushSampler<'a>,
    dither_origin: Point,
    blend_mode: BlendMode,
}

impl<'a, P: Pixel> ShapePaint<'a, P> {
    fn new(brush: BrushSampler<'a>, dither_origin: Point, blend_mode: BlendMode) -> Self {
        let solid = brush.is_solid().then(|| {
            let mut color = color_to_rgba(brush.color_at(Point::default()));
            // The pixels at an edge blend the bytes that the pixels inside
            // take, so two colors of the same bytes draw the same edge.
            if color[3] >= 1.0 {
                color = opaque_bytes(color).map(|byte| UNIT[usize::from(byte)]);
            }
            P::paint(color, blend_mode)
        });
        Self {
            solid,
            brush,
            dither_origin,
            blend_mode,
        }
    }

    // Blends the paint at the pixel centred at `center` over `dst`, its
    // alpha scaled by `coverage`.
    #[inline]
    fn blend(&self, dst: &mut P, center: Point, coverage: f32, diagnostics: &RenderDiagnostics) {
        match &self.solid {
            Some(paint) => dst.blend_paint(paint, coverage, diagnostics),
            None => dst.blend_paint(&self.sampled(center), coverage, diagnostics),
        }
    }

    // The brush's paint at the pixel centred at `center`.
    fn sampled(&self, center: Point) -> P::Paint {
        let sample = match P::GRADIENT {
            GradientColors::Dithered => {
                sample_brush_rgba(&self.brush, center.x, center.y, self.dither_origin)
            }
            GradientColors::Plain => color_to_rgba(self.brush.color_at(center)),
        };
        P::paint(sample, self.blend_mode)
    }
}

// How many pixels left of a mirror line a row keeps the coverage of.
const MIRROR_SPAN: usize = 128;

// Keeps `value`, the coverage of pixel `px` left of the mirror line, in
// `left` when it extends the run `kept` holds, or starts the run when there
// is none; the run then ends at a gap or at `MIRROR_SPAN` pixels.
fn keep_left(
    left: &mut [f32; MIRROR_SPAN],
    kept: Option<(i32, i32)>,
    px: i32,
    value: f32,
) -> Option<(i32, i32)> {
    match kept {
        None => {
            left[0] = value;
            Some((px, px + 1))
        }
        Some((from, to)) if to == px && (to.abs_diff(from) as usize) < MIRROR_SPAN => {
            left[to.abs_diff(from) as usize] = value;
            Some((from, to + 1))
        }
        kept => kept,
    }
}

// A pixel's coverage, and how many pixels after it along the row take the
// same, which `ShapeRows::paint` then does not work out.
#[derive(Clone, Copy)]
pub(super) struct Coverage {
    value: f32,
    next: u32,
}

impl Coverage {
    pub(super) fn of(value: f32) -> Self {
        Self { value, next: 0 }
    }

    // The coverage of a pixel at `distance` from a shape's edge, where the
    // distance changes by at most one from pixel to pixel, as an exact
    // distance does. Inside by more than half a pixel the coverage is 1,
    // outside by as much 0, and a distance that far in or out stays there for
    // as many whole pixels as it reaches past that half pixel. The margin
    // keeps the float error of the distance, far smaller, from settling a
    // pixel the distance itself would not.
    pub(super) fn of_distance(distance: f32) -> Self {
        let value = shape_sdf::coverage_for_distance(distance);
        let reach = if distance <= -0.5 - SETTLE_MARGIN {
            -0.5 - SETTLE_MARGIN - distance
        } else if distance >= 0.5 + SETTLE_MARGIN {
            distance - 0.5 - SETTLE_MARGIN
        } else {
            0.0
        };
        Self {
            value,
            next: if distance.is_finite() {
                reach as u32
            } else {
                0
            },
        }
    }
}

// Far more than the rounding of a distance between points of a window of up
// to `SETTLED_COORDINATES` pixels a side.
const SETTLE_MARGIN: f32 = 1.0 / 32.0;
const SETTLED_COORDINATES: i32 = 16_384;
