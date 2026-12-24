//! The shadow of a layer whose own transform turns or mirrors it.

use cranpose_ui_graphics::{
    GraphicsLayer, LayerShape, Point, Rect, RoundedCornerShape, transform::ProjectiveTransform,
};

use super::{Caster, LayerShadowGeometry, MIN_LAYER_SHADOW_SCALE, ShadowLight, corner_radii};

// How far an axis of a layer may lie off one of the window, and off a right
// angle to the layer's other one, and count as along it.
const AXIS_TOLERANCE: f32 = 1.0e-4;

/// How far a shape is turned about its middle, by the cosine and the sine of
/// the angle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowTurn {
    /// The cosine of the angle.
    pub cos: f32,
    /// The sine of the angle, above 0 for a turn from the x axis to the y axis.
    pub sin: f32,
}

impl ShadowTurn {
    /// The turn of an upright shape.
    pub const NONE: Self = Self { cos: 1.0, sin: 0.0 };

    // Where `offset` from the middle lies once turned.
    fn turned(self, offset: Point) -> Point {
        Point::new(
            offset.x * self.cos - offset.y * self.sin,
            offset.x * self.sin + offset.y * self.cos,
        )
    }

    // Where `offset` from the middle lay before the turn.
    fn turned_back(self, offset: Point) -> Point {
        Self {
            sin: -self.sin,
            ..self
        }
        .turned(offset)
    }

    // Where the turn about `middle` takes `point`.
    pub(super) fn after(self, point: Point, middle: Point) -> Point {
        let offset = self.turned(Point::new(point.x - middle.x, point.y - middle.y));
        Point::new(middle.x + offset.x, middle.y + offset.y)
    }

    // The point that the turn about `middle` takes to `point`.
    pub(super) fn before(self, point: Point, middle: Point) -> Point {
        let offset = self.turned_back(Point::new(point.x - middle.x, point.y - middle.y));
        Point::new(middle.x + offset.x, middle.y + offset.y)
    }

    // The box around `rect` turned about its middle.
    pub(super) fn box_around(self, rect: Rect) -> Rect {
        if self == Self::NONE {
            return rect;
        }
        let (cos, sin) = (self.cos.abs(), self.sin.abs());
        let width = rect.width * cos + rect.height * sin;
        let height = rect.width * sin + rect.height * cos;
        Rect {
            x: rect.x + 0.5 * (rect.width - width),
            y: rect.y + 0.5 * (rect.height - height),
            width,
            height,
        }
    }
}

pub(super) fn middle(rect: Rect) -> Point {
    Point::new(rect.x + 0.5 * rect.width, rect.y + 0.5 * rect.height)
}

// A layer's box as its transform places it: an upright rect of the layer's
// scaled size, turned about its middle, with the corners in the order in which
// a mirror leaves them.
struct TurnedBox {
    rect: Rect,
    turn: ShadowTurn,
    scale: f32,
    mirror: Option<Mirror>,
}

enum Mirror {
    LeftRight,
    UpDown,
}

impl TurnedBox {
    // `None` for a transform that leaves the layer upright, and for one that
    // skews it or puts it in perspective, which turns no rect into another.
    fn of(bounds: Rect, to_outer: ProjectiveTransform) -> Option<Self> {
        let [[a, b, _], [c, d, _], [e, f, _]] = to_outer.matrix();
        let near_zero = |value: f32| value.abs() <= AXIS_TOLERANCE;
        let straight = near_zero(b) && near_zero(c);
        if !near_zero(e) || !near_zero(f) || (straight && a >= 0.0 && d >= 0.0) {
            return None;
        }
        let (scale_x, scale_y) = (a.hypot(c), b.hypot(d));
        let across = [a / scale_x, c / scale_x];
        let down = [b / scale_y, d / scale_y];
        let square = across[0] * down[0] + across[1] * down[1];
        // A scale of zero leaves no box, and its axes are no numbers.
        if !near_zero(square) {
            return None;
        }
        let mirrored = across[0] * down[1] - across[1] * down[0] < 0.0;
        let (mirror, axis) = match (mirrored, across[0] < 0.0) {
            (false, _) => (None, across),
            (true, true) => (Some(Mirror::LeftRight), [-across[0], -across[1]]),
            (true, false) => (Some(Mirror::UpDown), across),
        };
        let turn = if near_zero(axis[1]) && axis[0] > 0.0 {
            ShadowTurn::NONE
        } else {
            ShadowTurn {
                cos: axis[0],
                sin: axis[1],
            }
        };
        let at = to_outer.map_point(middle(bounds));
        let (width, height) = (bounds.width * scale_x, bounds.height * scale_y);
        Some(Self {
            rect: Rect {
                x: at.x - 0.5 * width,
                y: at.y - 0.5 * height,
                width,
                height,
            },
            turn,
            scale: scale_x.min(scale_y).max(MIN_LAYER_SHADOW_SCALE),
            mirror,
        })
    }

    // The radii of `shape`, which rounds the layer's `bounds`, as this box
    // has them.
    fn radii(&self, shape: RoundedCornerShape, bounds: Rect) -> [f32; 4] {
        let [top_left, top_right, bottom_right, bottom_left] =
            corner_radii(shape.resolve(bounds.width, bounds.height))
                .map(|radius| radius * self.scale);
        match self.mirror {
            None => [top_left, top_right, bottom_right, bottom_left],
            Some(Mirror::LeftRight) => [top_right, top_left, bottom_left, bottom_right],
            Some(Mirror::UpDown) => [bottom_left, bottom_right, top_right, top_left],
        }
    }
}

/// The shadow that `layer`, `bounds` in its own space, casts where `to_outer`
/// turns or mirrors it, lit by `light` out there. `None` for a layer that
/// stays upright, or that its transform skews or puts in perspective: its
/// shadow is the one of the box around it.
pub fn turned_layer_shadow(
    layer: &GraphicsLayer,
    bounds: Rect,
    to_outer: ProjectiveTransform,
    light: ShadowLight,
) -> Option<LayerShadowGeometry> {
    let placed = TurnedBox::of(bounds, to_outer)?;
    let radii = match layer.shape {
        LayerShape::Rectangle => [0.0; 4],
        LayerShape::Rounded(shape) => placed.radii(shape, bounds),
    };
    // The box is lit as it stands before the turn, so the light turns back.
    let about = middle(placed.rect);
    let lit_from = placed.turn.before(Point::new(light.x, light.y), about);
    let light = ShadowLight {
        x: lit_from.x,
        y: lit_from.y,
        ..light
    };
    let upright = Caster {
        bounds: placed.rect,
        radii,
        height: layer.shadow_elevation * placed.scale,
        covers_its_shadow: layer.alpha >= 1.0 && placed.turn == ShadowTurn::NONE,
    }
    .shadow(layer, light);
    let turned =
        |(shadow, color): (super::ShadowRRect, _)| (shadow.turned_about(about, placed.turn), color);
    Some(LayerShadowGeometry {
        ambient: upright.ambient.map(turned),
        spot: upright.spot.map(turned),
    })
}
