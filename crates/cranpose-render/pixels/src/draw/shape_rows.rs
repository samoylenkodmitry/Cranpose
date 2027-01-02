//! How a placed shape paints its rows: the loops each kind of coverage
//! runs, and the coverage of a pixel.

use cranpose_ui_graphics::whole;

use super::{
    BlendMode, BrushSampler, COLUMN_BAND, ClipBounds, CornerRows, DitherAxis, DitheredLine,
    FillRows, GradientColors, NO_RUN, Pixel, Point, Rect, RenderDiagnostics, RowRuns, Target, UNIT,
    color_to_rgba, opaque_bytes, sample_brush_rgba, shape_sdf, unit_byte,
};
use crate::pixel::BlendTable;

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
    // The bytes the brush leaves on a pixel it covers whole, when it is an
    // opaque solid colour.
    pub(super) opaque: Option<[u8; 4]>,
    pub(super) diagnostics: &'a RenderDiagnostics,
}

impl<P: Pixel> ShapeRows<'_, '_, P> {
    // Paints a fill: every pixel of each row's run whole, as a fill is
    // convex, and the pixels that its corners cut by their share.
    pub(super) fn fill(mut self, rows: &FillRows) {
        self.clip_bounds = rows.bounds;
        if let Some(bytes) = self.opaque {
            let pixel = P::opaque(bytes);
            let ClipBounds { min_x, max_x, .. } = rows.bounds;
            for py in rows.whole.clone() {
                P::fill(self.target.row(py, min_x, max_x), pixel);
            }
            if let Some(corners) = &rows.corners {
                self.fill_corner_rows(bytes, rows, corners);
            }
            return;
        }
        let brush = BrushSampler::new(&self.draw.brush, self.rect);
        if brush.is_solid() {
            let color = color_to_rgba(brush.color_at(Point::new(0.0, 0.0)));
            return self.blend_solid_rows(color, rows);
        }
        if brush.has_uniform_rows() {
            return self.fill_uniform_rows(rows);
        }
        if let Some(corners) = &rows.corners {
            self.blend_cuts(rows, corners);
        }
        let opaque = brush.is_opaque() && self.draw.blend_mode == BlendMode::SrcOver;
        if brush.has_uniform_columns() && opaque {
            return self.fill_uniform_columns(rows);
        }
        self.paint(
            |y, _, _| [rows.run(whole::to_i32(whole::floor(y))), NO_RUN],
            |_| Coverage::of(1.0),
        );
    }

    // Paints the rows of an opaque solid fill that its corners reach. Out of
    // line: a rect has none.
    #[inline(never)]
    fn fill_corner_rows(&mut self, bytes: [u8; 4], rows: &FillRows, corners: &CornerRows) {
        let pixel = P::opaque(bytes);
        let [red, green, blue, _] = bytes;
        let ClipBounds { min_x, max_x, .. } = rows.bounds;
        for band in rows.beside() {
            for py in band {
                let row = corners.row(py);
                let pixels = self.target.row(py, min_x, max_x);
                P::fill(row.run(pixels), pixel);
                row.paint_cuts(pixels, |_, dst, share| {
                    dst.blend_bytes([red, green, blue, share]);
                });
            }
        }
    }

    // Paints the pixels that the corners of a fill cut, each with the color of
    // the brush at its centre.
    #[inline(never)]
    fn blend_cuts(&mut self, rows: &FillRows, corners: &CornerRows) {
        let paint = ShapePaint::<P>::new(
            BrushSampler::new(&self.draw.brush, self.rect),
            self.dither_origin,
            self.draw.blend_mode,
            self.diagnostics,
        );
        let ClipBounds { min_x, max_x, .. } = rows.bounds;
        for band in rows.beside() {
            for py in band {
                let center_y = py as f32 + 0.5;
                let pixels = self.target.row(py, min_x, max_x);
                corners.row(py).paint_cuts(pixels, |px, dst, share| {
                    let center = Point::new(px as f32 + 0.5, center_y);
                    paint.blend(dst, center, UNIT[usize::from(share)], self.diagnostics);
                });
            }
        }
    }

    // Paints a fill of a solid color that blends: every pixel takes the
    // one paint, so a table keeps what it left over each byte it met before.
    // The pixels are those [`Self::fill_uniform_rows`] paints.
    #[inline(never)]
    fn blend_solid_rows(self, color: [f32; 4], rows: &FillRows) {
        if color[3] <= 0.0 {
            return;
        }
        let paint = P::paint(color, self.draw.blend_mode, self.diagnostics);
        let mut table = BlendTable::default();
        let ClipBounds { min_x, max_x, .. } = rows.bounds;
        for py in rows.whole.clone() {
            P::blend_run(self.target.row(py, min_x, max_x), paint, Some(&mut table));
        }
        let Some(corners) = &rows.corners else {
            return;
        };
        let edge = EdgePaint::<P>::new(color, self.draw.blend_mode, self.diagnostics);
        for band in rows.beside() {
            for py in band {
                let row = corners.row(py);
                let pixels = self.target.row(py, min_x, max_x);
                P::blend_run(row.run(pixels), paint, Some(&mut table));
                row.paint_cuts(pixels, |_, dst, share| edge.blend(dst, share));
            }
        }
    }

    // Paints a fill whose brush gives every pixel of a row one color, such
    // as a gradient that runs straight down: the pixels [`Self::paint`]
    // paints, with each row's colors worked out once for the four columns
    // of the dither pattern instead of once a pixel. The pixels that a corner
    // cuts take their share of the same colors.
    #[inline(never)]
    fn fill_uniform_rows(self, rows: &FillRows) {
        let Self {
            target,
            draw,
            rect,
            dither_origin,
            diagnostics,
            ..
        } = self;
        let brush = BrushSampler::new(&draw.brush, rect);
        let x = rows.bounds.min_x as f32 + 0.5;
        let blend_mode = draw.blend_mode;
        match P::GRADIENT {
            GradientColors::Plain => {
                let row = RowPaint {
                    colors: |y| [color_to_rgba(brush.color_at(Point::new(x, y)))],
                    columns: Every,
                    blend_mode,
                    diagnostics,
                };
                row.paint(target, rows);
            }
            GradientColors::Dithered => {
                let row = RowPaint {
                    colors: |y| *DitheredLine::row(&brush, x, y, dither_origin).colors(),
                    columns: DitherAxis::new(dither_origin.x),
                    blend_mode,
                    diagnostics,
                };
                row.paint(target, rows);
            }
        }
    }

    // Paints a fill whose opaque brush gives every pixel of a column one
    // color, such as a gradient that runs straight across: the pixels
    // [`Self::paint`] paints, with each column's bytes worked out once for
    // the four rows of the dither pattern instead of once a pixel.
    #[inline(never)]
    fn fill_uniform_columns(self, fill: &FillRows) {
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
                let (start, end) = fill.run(py);
                let (start, end) = (start.max(left), end.min(right));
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
            diagnostics,
        );
        let opaque = opaque.map(P::opaque);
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

// Which of the `N` colors of a row each of its pixels takes.
trait RowPattern<const N: usize> {
    fn cell(&self, px: i32) -> usize;

    // Paints `run`, the pixels of the columns from the first of `columns` up to
    // the second, with the opaque `pixels`; says no when the cells do not step
    // by one along it.
    fn fill<P: Pixel>(&self, run: &mut [P], columns: (i32, i32), pixels: [P; N]) -> bool;
}

// One color for all pixels.
struct Every;

impl RowPattern<1> for Every {
    fn cell(&self, _px: i32) -> usize {
        0
    }

    fn fill<P: Pixel>(&self, run: &mut [P], _columns: (i32, i32), [pixel]: [P; 1]) -> bool {
        P::fill(run, pixel);
        true
    }
}

// The four columns of the dither pattern in turn.
impl RowPattern<4> for DitherAxis {
    fn cell(&self, px: i32) -> usize {
        Self::cell(*self, px)
    }

    fn fill<P: Pixel>(&self, run: &mut [P], (start, end): (i32, i32), pixels: [P; 4]) -> bool {
        let Some(first) = self.stepping_cell(start, end) else {
            return false;
        };
        P::fill_pattern(run, [0, 1, 2, 3].map(|step| pixels[(first + step) & 3]));
        true
    }
}

// A brush that gives the pixels of a row its `N` colors.
struct RowPaint<'a, C, R> {
    // The colors of the row whose centre lies at `y`.
    colors: C,
    columns: R,
    blend_mode: BlendMode,
    diagnostics: &'a RenderDiagnostics,
}

impl<const N: usize, C: Fn(f32) -> [[f32; 4]; N], R: RowPattern<N>> RowPaint<'_, C, R> {
    #[inline]
    fn paint<P: Pixel>(&self, target: &mut Target<'_, P>, rows: &FillRows) {
        let ClipBounds { min_x, max_x, .. } = rows.bounds;
        for py in rows.whole.clone() {
            let colors = (self.colors)(py as f32 + 0.5);
            self.paint_run(&colors, target.row(py, min_x, max_x), (min_x, max_x));
        }
        if let Some(corners) = &rows.corners {
            self.paint_corner_rows(target, rows, corners);
        }
    }

    // Paints the rows that the corners of the fill reach. Out of line: the
    // loop over the other rows stays small.
    #[inline(never)]
    fn paint_corner_rows<P: Pixel>(
        &self,
        target: &mut Target<'_, P>,
        rows: &FillRows,
        corners: &CornerRows,
    ) {
        let ClipBounds { min_x, max_x, .. } = rows.bounds;
        for py in rows.beside().into_iter().flatten() {
            let colors = (self.colors)(py as f32 + 0.5);
            let row = corners.row(py);
            let pixels = target.row(py, min_x, max_x);
            self.paint_run(&colors, row.run(pixels), (row.start, row.end));
            row.paint_cuts(pixels, |px, dst, share| {
                let color = colors[self.columns.cell(px)];
                EdgePaint::<P>::new(color, self.blend_mode, self.diagnostics).blend(dst, share);
            });
        }
    }

    // Paints the pixels of `run`, those of the columns from `start` up to `end`.
    #[inline]
    fn paint_run<P: Pixel>(&self, colors: &[[f32; 4]; N], run: &mut [P], (start, end): (i32, i32)) {
        // A pixel whose color covers it opaquely takes the color's bytes, as a
        // pixel of an opaque solid fill does.
        let opaque = self.blend_mode == BlendMode::SrcOver && colors.iter().all(|c| c[3] >= 1.0);
        if opaque
            && self.columns.fill(
                run,
                (start, end),
                colors.map(|c| P::opaque(opaque_bytes(c))),
            )
        {
            return;
        }
        self.blend_run(colors, run, start);
    }

    // Out of line: the rows of most gradients cover their pixels opaquely.
    #[inline(never)]
    fn blend_run<P: Pixel>(&self, colors: &[[f32; 4]; N], run: &mut [P], start: i32) {
        let paints = colors.map(|color| P::paint(color, self.blend_mode, self.diagnostics));
        for (px, dst) in (start..).zip(run) {
            let cell = self.columns.cell(px);
            if colors[cell][3] > 0.0 {
                dst.blend_paint(&paints[cell], 1.0);
            }
        }
    }
}

// What the pixels at the edge of a fill blend: over the pixels below, the
// bytes of the color, as a glyph's pixels do.
enum EdgePaint<P: Pixel> {
    Bytes([u8; 4]),
    Paint(P::Paint),
}

impl<P: Pixel> EdgePaint<P> {
    fn new(color: [f32; 4], blend_mode: BlendMode, diagnostics: &RenderDiagnostics) -> Self {
        if blend_mode == BlendMode::SrcOver {
            let [red, green, blue, _] = opaque_bytes(color);
            return Self::Bytes([red, green, blue, unit_byte(color[3])]);
        }
        Self::Paint(P::paint(color, blend_mode, diagnostics))
    }

    #[inline]
    fn blend(&self, dst: &mut P, share: u8) {
        match self {
            Self::Bytes([red, green, blue, alpha]) => {
                // The product of two bytes over 255, rounded.
                let product = u32::from(*alpha) * u32::from(share) + 128;
                let [_, alpha, ..] = (product + (product >> 8)).to_le_bytes();
                dst.blend_bytes([*red, *green, *blue, alpha]);
            }
            Self::Paint(paint) => dst.blend_paint(paint, UNIT[usize::from(share)]),
        }
    }
}

// What the pixels of a shape blend: the one paint of a solid brush, worked
// out once a shape and lent to each pixel, or the brush sampled at each
// pixel.
pub(super) struct ShapePaint<'a, P: Pixel> {
    solid: Option<P::Paint>,
    brush: BrushSampler<'a>,
    dither_origin: Point,
    blend_mode: BlendMode,
}

impl<'a, P: Pixel> ShapePaint<'a, P> {
    pub(super) fn new(
        brush: BrushSampler<'a>,
        dither_origin: Point,
        blend_mode: BlendMode,
        diagnostics: &RenderDiagnostics,
    ) -> Self {
        let solid = brush.is_solid().then(|| {
            P::paint(
                color_to_rgba(brush.color_at(Point::default())),
                blend_mode,
                diagnostics,
            )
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
    pub(super) fn blend(
        &self,
        dst: &mut P,
        center: Point,
        coverage: f32,
        diagnostics: &RenderDiagnostics,
    ) {
        match &self.solid {
            Some(paint) => dst.blend_paint(paint, coverage),
            None => dst.blend_paint(&self.sampled(center, diagnostics), coverage),
        }
    }

    // The paint of a solid brush where it covers `coverage` of each pixel.
    pub(super) fn covering(&self, coverage: f32) -> Option<P::Paint> {
        self.solid.map(|paint| P::covering(paint, coverage))
    }

    // The brush's paint at the pixel centred at `center`.
    fn sampled(&self, center: Point, diagnostics: &RenderDiagnostics) -> P::Paint {
        let sample = match P::GRADIENT {
            GradientColors::Dithered => {
                sample_brush_rgba(&self.brush, center.x, center.y, self.dither_origin)
            }
            GradientColors::Plain => color_to_rgba(self.brush.color_at(center)),
        };
        P::paint(sample, self.blend_mode, diagnostics)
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
