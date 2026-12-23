//! How a placed shape paints its rows: the loops each kind of coverage
//! runs, and the coverage of a pixel.

use super::{
    BlendMode, BrushSampler, COLUMN_BAND, ClipBounds, CornerRadii, DitherAxis, DitheredLine,
    GradientColors, NO_RUN, Pixel, Point, Rect, RenderDiagnostics, RoundedFill, RowRuns, Target,
    UNIT, blend_row, color_to_rgba, opaque_bytes, sample_brush_rgba, shape_sdf,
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
    // Paints a fill, which covers every pixel of its run of each row whole:
    // a fill is convex, so a row holds one run.
    pub(super) fn fill(self, runs: impl Fn(f32, i32, i32) -> (i32, i32)) {
        match self.opaque {
            Some(pixel) => {
                let bounds = self.clip_bounds;
                for py in bounds.min_y..bounds.max_y {
                    let (start, end) = runs(py as f32 + 0.5, bounds.min_x, bounds.max_x);
                    P::fill(self.target.row(py, start, end), pixel);
                }
            }
            None => {
                let brush = BrushSampler::new(&self.draw.brush, self.rect);
                if brush.is_solid() {
                    let color = color_to_rgba(brush.color_at(Point::new(0.0, 0.0)));
                    self.blend_solid_rows(color, runs);
                } else if brush.has_uniform_rows() {
                    self.fill_uniform_rows(runs);
                } else if brush.has_uniform_columns()
                    && brush.is_opaque()
                    && self.draw.blend_mode == BlendMode::SrcOver
                {
                    self.fill_uniform_columns(runs);
                } else {
                    self.paint(
                        |y, min_x, max_x| [runs(y, min_x, max_x), NO_RUN],
                        |_| Coverage::of(1.0),
                    );
                }
            }
        }
    }

    // Paints a rounded fill: the pixels that lie in it whole as any fill, and
    // the ones that a corner's edge cuts by their coverage.
    pub(super) fn fill_rounded(mut self, radii: &CornerRadii, rect: Rect) {
        let (whole, cut) = RoundedFill::whole_and_cut(rect, radii);
        let ClipBounds { min_y, max_y, .. } = self.clip_bounds;
        self.within_rows(min_y, max_y)
            .fill(|y, min_x, max_x| whole.run(y, min_x, max_x));
        // No corner cuts the rows between.
        let (top, bottom) = cut.corner_rows(min_y, max_y);
        for (min_y, max_y) in [(min_y, top), (bottom, max_y)] {
            if min_y < max_y {
                self.within_rows(min_y, max_y).paint(
                    |y, min_x, max_x| cut.around(whole.run(y, min_x, max_x), y, min_x, max_x),
                    |point| Coverage::of(cut.coverage(point.x, point.y)),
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

    // Paints a fill of a solid color that blends: every pixel takes the
    // one paint, so a table keeps what it left over each byte it met before.
    // The pixels are those [`Self::fill_uniform_rows`] paints.
    #[inline(never)]
    fn blend_solid_rows(self, color: [f32; 4], runs: impl Fn(f32, i32, i32) -> (i32, i32)) {
        if color[3] <= 0.0 {
            return;
        }
        let paint = P::paint(color, self.draw.blend_mode);
        let mut table = None;
        let bounds = self.clip_bounds;
        for py in bounds.min_y..bounds.max_y {
            let (start, end) = runs(py as f32 + 0.5, bounds.min_x, bounds.max_x);
            let pixels = self.target.row(py, start, end);
            P::blend_run(pixels, paint, &mut table, self.diagnostics);
        }
    }

    // Paints a fill whose brush gives every pixel of a row one color, such
    // as a gradient that runs straight down: the pixels [`Self::paint`]
    // paints, with each row's colors worked out once for the four columns
    // of the dither pattern instead of once a pixel.
    #[inline(never)]
    fn fill_uniform_rows(self, runs: impl Fn(f32, i32, i32) -> (i32, i32)) {
        let Self {
            target,
            draw,
            rect,
            clip_bounds,
            dither_origin,
            diagnostics,
            ..
        } = self;
        let brush = BrushSampler::new(&draw.brush, rect);
        let columns = DitherAxis::new(dither_origin.x);
        let over = draw.blend_mode == BlendMode::SrcOver;
        for py in clip_bounds.min_y..clip_bounds.max_y {
            let center_y = py as f32 + 0.5;
            let (start, end) = runs(center_y, clip_bounds.min_x, clip_bounds.max_x);
            if start >= end {
                continue;
            }
            let x = start as f32 + 0.5;
            if P::GRADIENT == GradientColors::Plain {
                let color = color_to_rgba(brush.color_at(Point::new(x, center_y)));
                // A row whose color covers it opaquely takes the color's
                // pixel, as a row of an opaque solid fill does.
                if over && color[3] >= 1.0 {
                    P::fill(target.row(py, start, end), P::opaque(opaque_bytes(color)));
                } else {
                    blend_row(
                        target,
                        py,
                        (start, end),
                        color,
                        draw.blend_mode,
                        diagnostics,
                    );
                }
                continue;
            }
            let colors = *DitheredLine::row(&brush, x, center_y, dither_origin).colors();
            let cells = colors.map(|color| {
                (draw.blend_mode == BlendMode::SrcOver && color[3] >= 1.0)
                    .then(|| P::opaque(opaque_bytes(color)))
            });
            let opaque = match cells {
                [Some(a), Some(b), Some(c), Some(d)] => Some([a, b, c, d]),
                _ => None,
            };
            let paints = colors.map(|color| P::paint(color, draw.blend_mode));
            let pixels = target.row(py, start, end);
            if let Some(pattern) = opaque
                && let Some(first) = columns.stepping_cell(start, end)
            {
                P::fill_pattern(pixels, [0, 1, 2, 3].map(|step| pattern[(first + step) & 3]));
                continue;
            }
            for (px, dst) in (start..).zip(pixels) {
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
