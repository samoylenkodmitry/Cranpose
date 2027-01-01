//! Brush definitions for painting (solid colors, gradients, etc.)

use std::sync::Arc;

use crate::{
    brush_sampler::BrushSampler, color::Color, geometry::Rect, point::Point, tile_mode::TileMode,
};

/// Describes how a shape, path or text is filled: a flat color or a gradient. Compose's `Brush`.
#[derive(Clone, Debug, PartialEq)]
pub enum Brush {
    /// A single flat color. Compose's `SolidColor`.
    Solid(Color),
    /// Colors blend along the line from `start` to `end`. Compose's `Brush.linearGradient`.
    LinearGradient {
        /// Colors to blend between, in order, from `start` to `end`.
        colors: Arc<[Color]>,
        /// Positions of `colors` along the line from `start` to `end`, from 0.0 to 1.0; `None`
        /// spaces the colors evenly.
        stops: Option<Arc<[f32]>>,
        /// Where the first color is reached, in the coordinates of the scope that draws. An
        /// infinite coordinate means the scope's far edge.
        start: Point,
        /// Where the last color is reached, in the coordinates of the scope that draws. An
        /// infinite coordinate means the scope's far edge.
        end: Point,
        /// How the gradient continues beyond `start` and `end`.
        tile_mode: TileMode,
    },
    /// Colors blend with distance from `center`. Compose's `Brush.radialGradient`.
    RadialGradient {
        /// Colors to blend between, in order, from `center` outward.
        colors: Arc<[Color]>,
        /// Positions of `colors` from 0.0 to 1.0; `None` spaces the colors evenly.
        stops: Option<Arc<[f32]>>,
        /// Gradient center, in the coordinates of the scope that draws. An infinite coordinate
        /// means the scope's far edge.
        center: Point,
        /// Distance from `center` at which the last color is reached. An infinite one means half
        /// the scope's shorter side.
        radius: f32,
        /// How the gradient continues beyond `radius`.
        tile_mode: TileMode,
    },
    /// Colors blend by angle around `center`, the first at 3 o'clock and the
    /// rest clockwise from it. Compose's `Brush.sweepGradient`.
    SweepGradient {
        /// Colors to blend between, in order.
        colors: Arc<[Color]>,
        /// Positions of `colors` from 0.0 to 1.0; `None` spaces the colors evenly.
        stops: Option<Arc<[f32]>>,
        /// Gradient center, in the coordinates of the scope that draws. An infinite coordinate
        /// means the scope's far edge.
        center: Point,
    },
}

/// A brush as a draw of a scope takes it.
#[derive(Clone, Copy, Debug)]
pub struct ScopeBrush<'a> {
    /// The brush, whose points are in the coordinates of the scope.
    pub brush: &'a Brush,
    /// The rect whose edges the brush's infinite coordinates mean.
    pub area: Rect,
}

impl ScopeBrush<'_> {
    /// The brush with the scope's edges in place of its infinite coordinates.
    pub fn resolved(self) -> Brush {
        self.placed(|point| point, |radius| radius)
    }

    /// The [`resolved`](Self::resolved) brush with each point of its gradient
    /// through `point` and the radius of a radial one through `radius`.
    pub fn placed(self, point: impl Fn(Point) -> Point, radius: impl Fn(f32) -> f32) -> Brush {
        self.brush.clone().map_geometry(
            |at| point(resolved_point(at, self.area)),
            |reach| radius(resolved_radius(reach, self.area)),
        )
    }
}

// Past this a gradient's coordinate means an edge, not a place.
const INFINITE: f32 = 1.0e30;

// `value` along one axis of an area from `start` on, `extent` long.
#[inline]
fn resolved(value: f32, start: f32, extent: f32) -> f32 {
    if value.abs() < INFINITE {
        value
    } else if value > 0.0 {
        start + extent
    } else {
        start
    }
}

// A gradient's `point` where an infinite coordinate means an edge of `area`.
#[inline]
pub(crate) fn resolved_point(point: Point, area: Rect) -> Point {
    Point::new(
        resolved(point.x, area.x, area.width),
        resolved(point.y, area.y, area.height),
    )
}

// A radial gradient's `radius`, where an infinite one is half the shorter side
// of `area`.
#[inline]
pub(crate) fn resolved_radius(radius: f32, area: Rect) -> f32 {
    if radius < INFINITE {
        radius
    } else {
        area.width.min(area.height) * 0.5
    }
}

fn split_color_stops(color_stops: Vec<(f32, Color)>) -> (Vec<Color>, Vec<f32>) {
    let mut colors = Vec::with_capacity(color_stops.len());
    let mut stops = Vec::with_capacity(color_stops.len());
    for (stop, color) in color_stops {
        colors.push(color);
        stops.push(stop);
    }
    (colors, stops)
}

/// A colour paints as a solid brush wherever a brush is taken, as Compose
/// takes a `Color` beside each `Brush` overload.
impl From<Color> for Brush {
    fn from(color: Color) -> Self {
        Self::Solid(color)
    }
}

impl Brush {
    /// Creates a brush that paints one flat color.
    pub fn solid(color: Color) -> Self {
        Self::Solid(color)
    }

    /// The brush's colours: its one colour, or a gradient's stops in order.
    pub fn colors(&self) -> &[Color] {
        match self {
            Self::Solid(color) => std::slice::from_ref(color),
            Self::LinearGradient { colors, .. }
            | Self::RadialGradient { colors, .. }
            | Self::SweepGradient { colors, .. } => colors,
        }
    }

    /// The brush with each colour through `paint`. A gradient keeps its colour
    /// list, shared, when `paint` leaves every colour's bits as they are.
    #[inline]
    pub fn map_colors(self, paint: impl Fn(Color) -> Color) -> Self {
        match self {
            Self::Solid(color) => Self::Solid(paint(color)),
            gradient => gradient.map_gradient_colors(&paint),
        }
    }

    #[inline(never)]
    fn map_gradient_colors(self, paint: &dyn Fn(Color) -> Color) -> Self {
        let map = |colors: Arc<[Color]>| {
            let bits = |color: Color| {
                [
                    color.0.to_bits(),
                    color.1.to_bits(),
                    color.2.to_bits(),
                    color.3.to_bits(),
                ]
            };
            if colors
                .iter()
                .all(|&color| bits(paint(color)) == bits(color))
            {
                colors
            } else {
                colors.iter().map(|&color| paint(color)).collect()
            }
        };
        match self {
            Self::Solid(color) => Self::Solid(paint(color)),
            Self::LinearGradient {
                colors,
                stops,
                start,
                end,
                tile_mode,
            } => Self::LinearGradient {
                colors: map(colors),
                stops,
                start,
                end,
                tile_mode,
            },
            Self::RadialGradient {
                colors,
                stops,
                center,
                radius,
                tile_mode,
            } => Self::RadialGradient {
                colors: map(colors),
                stops,
                center,
                radius,
                tile_mode,
            },
            Self::SweepGradient {
                colors,
                stops,
                center,
            } => Self::SweepGradient {
                colors: map(colors),
                stops,
                center,
            },
        }
    }

    /// The brush as a draw takes it whose infinite coordinates mean the edges
    /// of `area`.
    #[inline]
    pub fn in_scope(&self, area: Rect) -> ScopeBrush<'_> {
        ScopeBrush { brush: self, area }
    }

    /// The brush of a scope as large as `area`, laid over `area`: its points,
    /// which count from the top-left corner of `area`, become points beside
    /// it, and the infinite ones the edges of `area`.
    #[inline]
    pub fn over(self, area: Rect) -> Self {
        if let Self::Solid(_) = self {
            return self;
        }
        self.map_geometry(
            |point| resolved_point(Point::new(point.x + area.x, point.y + area.y), area),
            |radius| resolved_radius(radius, area),
        )
    }

    /// The brush moved by `dx`, `dy`. An infinite coordinate stays infinite.
    pub fn translate(self, dx: f32, dy: f32) -> Self {
        self.map_geometry(
            |point| Point::new(point.x + dx, point.y + dy),
            |radius| radius,
        )
    }

    /// The brush with each point of its gradient through `point` and the
    /// radius of a radial one through `radius`.
    pub fn map_geometry(self, point: impl Fn(Point) -> Point, radius: impl Fn(f32) -> f32) -> Self {
        match self {
            Self::Solid(color) => Self::Solid(color),
            Self::LinearGradient {
                colors,
                stops,
                start,
                end,
                tile_mode,
            } => Self::LinearGradient {
                colors,
                stops,
                start: point(start),
                end: point(end),
                tile_mode,
            },
            Self::RadialGradient {
                colors,
                stops,
                center,
                radius: reach,
                tile_mode,
            } => Self::RadialGradient {
                colors,
                stops,
                center: point(center),
                radius: radius(reach),
                tile_mode,
            },
            Self::SweepGradient {
                colors,
                stops,
                center,
            } => Self::SweepGradient {
                colors,
                stops,
                center: point(center),
            },
        }
    }

    /// Whether the brush paints anything: some colour of it is not
    /// transparent.
    pub fn paints(&self) -> bool {
        self.colors().iter().any(|color| color.3 > 0.0)
    }

    /// Creates a linear gradient that defaults to Compose semantics:
    /// start at `(0,0)`, end at `(+inf,+inf)`, and `TileMode::Clamp`.
    pub fn linear_gradient(colors: Vec<Color>) -> Self {
        Self::linear_gradient_with_tile_mode(
            colors,
            Point { x: 0.0, y: 0.0 },
            Point {
                x: f32::INFINITY,
                y: f32::INFINITY,
            },
            TileMode::Clamp,
        )
    }

    /// Creates a linear gradient that spreads `colors` evenly from `start` to `end`, clamping
    /// outside that line.
    pub fn linear_gradient_range(colors: Vec<Color>, start: Point, end: Point) -> Self {
        Self::linear_gradient_with_tile_mode(colors, start, end, TileMode::Clamp)
    }

    /// Creates a linear gradient that spreads `colors` evenly from `start` to `end`, repeating or
    /// clamping outside that line as `tile_mode` says.
    pub fn linear_gradient_with_tile_mode(
        colors: Vec<Color>,
        start: Point,
        end: Point,
        tile_mode: TileMode,
    ) -> Self {
        Self::LinearGradient {
            colors: colors.into(),
            stops: None,
            start,
            end,
            tile_mode,
        }
    }

    /// Creates a linear gradient from `(position, color)` pairs, with positions from 0.0 at `start`
    /// to 1.0 at `end`.
    pub fn linear_gradient_stops(
        color_stops: Vec<(f32, Color)>,
        start: Point,
        end: Point,
        tile_mode: TileMode,
    ) -> Self {
        let (colors, stops) = split_color_stops(color_stops);
        Self::LinearGradient {
            colors: colors.into(),
            stops: Some(stops.into()),
            start,
            end,
            tile_mode,
        }
    }

    /// Creates a vertical gradient that spreads `colors` evenly from `start_y` to `end_y`, clamping
    /// outside that range.
    pub fn vertical_gradient(colors: Vec<Color>, start_y: f32, end_y: f32) -> Self {
        Self::vertical_gradient_tiled(colors, start_y, end_y, TileMode::Clamp)
    }

    /// Creates a vertical gradient that spreads `colors` evenly from `start_y` to `end_y`,
    /// repeating or clamping outside that range as `tile_mode` says.
    pub fn vertical_gradient_tiled(
        colors: Vec<Color>,
        start_y: f32,
        end_y: f32,
        tile_mode: TileMode,
    ) -> Self {
        Self::linear_gradient_with_tile_mode(
            colors,
            Point { x: 0.0, y: start_y },
            Point { x: 0.0, y: end_y },
            tile_mode,
        )
    }

    /// Creates a vertical gradient across the full height of the scope that draws, clamping at
    /// both ends.
    pub fn vertical_gradient_default(colors: Vec<Color>) -> Self {
        Self::vertical_gradient_tiled(colors, 0.0, f32::INFINITY, TileMode::Clamp)
    }

    /// Creates a vertical gradient from `(position, color)` pairs, with positions from 0.0 at
    /// `start_y` to 1.0 at `end_y`.
    pub fn vertical_gradient_stops(
        color_stops: Vec<(f32, Color)>,
        start_y: f32,
        end_y: f32,
        tile_mode: TileMode,
    ) -> Self {
        Self::linear_gradient_stops(
            color_stops,
            Point { x: 0.0, y: start_y },
            Point { x: 0.0, y: end_y },
            tile_mode,
        )
    }

    /// Creates a horizontal gradient that spreads `colors` evenly from `start_x` to `end_x`,
    /// clamping outside that range.
    pub fn horizontal_gradient(colors: Vec<Color>, start_x: f32, end_x: f32) -> Self {
        Self::horizontal_gradient_tiled(colors, start_x, end_x, TileMode::Clamp)
    }

    /// Creates a horizontal gradient that spreads `colors` evenly from `start_x` to `end_x`,
    /// repeating or clamping outside that range as `tile_mode` says.
    pub fn horizontal_gradient_tiled(
        colors: Vec<Color>,
        start_x: f32,
        end_x: f32,
        tile_mode: TileMode,
    ) -> Self {
        Self::linear_gradient_with_tile_mode(
            colors,
            Point { x: start_x, y: 0.0 },
            Point { x: end_x, y: 0.0 },
            tile_mode,
        )
    }

    /// Creates a horizontal gradient across the full width of the scope that draws, clamping at
    /// both ends.
    pub fn horizontal_gradient_default(colors: Vec<Color>) -> Self {
        Self::horizontal_gradient_tiled(colors, 0.0, f32::INFINITY, TileMode::Clamp)
    }

    /// Creates a horizontal gradient from `(position, color)` pairs, with positions from 0.0 at
    /// `start_x` to 1.0 at `end_x`.
    pub fn horizontal_gradient_stops(
        color_stops: Vec<(f32, Color)>,
        start_x: f32,
        end_x: f32,
        tile_mode: TileMode,
    ) -> Self {
        Self::linear_gradient_stops(
            color_stops,
            Point { x: start_x, y: 0.0 },
            Point { x: end_x, y: 0.0 },
            tile_mode,
        )
    }

    /// Creates a radial gradient that spreads `colors` evenly from `center` out to `radius`,
    /// clamping beyond it.
    pub fn radial_gradient(colors: Vec<Color>, center: Point, radius: f32) -> Self {
        Self::radial_gradient_tiled(colors, center, radius, TileMode::Clamp)
    }

    /// Creates a radial gradient that spreads `colors` evenly from `center` out to `radius`,
    /// repeating or clamping beyond it as `tile_mode` says.
    pub fn radial_gradient_tiled(
        colors: Vec<Color>,
        center: Point,
        radius: f32,
        tile_mode: TileMode,
    ) -> Self {
        Self::RadialGradient {
            colors: colors.into(),
            stops: None,
            center,
            radius,
            tile_mode,
        }
    }

    /// Creates a radial gradient from `(position, color)` pairs, with positions from 0.0 at the
    /// center to 1.0 at `radius`.
    pub fn radial_gradient_stops(
        color_stops: Vec<(f32, Color)>,
        center: Point,
        radius: f32,
        tile_mode: TileMode,
    ) -> Self {
        let (colors, stops) = split_color_stops(color_stops);
        Self::RadialGradient {
            colors: colors.into(),
            stops: Some(stops.into()),
            center,
            radius,
            tile_mode,
        }
    }

    /// Creates a sweep gradient that spreads `colors` evenly around `center`.
    pub fn sweep_gradient(colors: Vec<Color>, center: Point) -> Self {
        Self::SweepGradient {
            colors: colors.into(),
            stops: None,
            center,
        }
    }

    /// Creates a sweep gradient from `(position, color)` pairs, with positions from 0.0 to 1.0
    /// around `center`.
    pub fn sweep_gradient_stops(color_stops: Vec<(f32, Color)>, center: Point) -> Self {
        let (colors, stops) = split_color_stops(color_stops);
        Self::SweepGradient {
            colors: colors.into(),
            stops: Some(stops.into()),
            center,
        }
    }

    /// The color this brush paints at `point` when it fills `rect`, before
    /// any dithering. Gradient coordinates are offsets from `rect`'s
    /// top-left corner, and an infinite one is `rect`'s far edge. Where a
    /// [`TileMode::Decal`] gradient paints nothing the color is transparent.
    /// [`BrushSampler`] gives the same colors for many points of one rect.
    pub fn color_at(&self, rect: Rect, point: Point) -> Color {
        BrushSampler::new(self, rect).color_at(point)
    }
}

#[cfg(test)]
#[path = "tests/brush_tests.rs"]
mod tests;
