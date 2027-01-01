use cranpose_ui_graphics::{
    ArcGeometry, LineGeometry, Point, RoundedCornerShape, Stroke, Trapezoid,
};

/// What a shape draws of its rectangle. A shape holds one geometry at a time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShapeOutline {
    /// The rectangle, or the rounded shape within it, filled.
    Fill(Option<RoundedCornerShape>),
    /// The edge of the rectangle, or of the rounded shape within it. The rectangle holds the
    /// outer half of the stroke.
    Stroke(Option<RoundedCornerShape>, Stroke),
    /// A circular band, in the coordinates of the rectangle.
    Arc(ArcGeometry),
    /// A stroked segment, in the coordinates of the rectangle.
    Line(LineGeometry),
    /// A slice of a path fill, in the coordinates of the rectangle, which is its box.
    Trapezoid(Trapezoid),
}

impl ShapeOutline {
    /// The edge that `stroke` draws of the rectangle or of `rounded` within it, and the fill
    /// without a stroke.
    pub fn of_rect(rounded: Option<RoundedCornerShape>, stroke: Option<Stroke>) -> Self {
        match stroke {
            Some(stroke) => Self::Stroke(rounded, stroke),
            None => Self::Fill(rounded),
        }
    }

    /// The rounded shape that a fill or a stroke follows.
    pub fn rounded(self) -> Option<RoundedCornerShape> {
        match self {
            Self::Fill(shape) | Self::Stroke(shape, _) => shape,
            Self::Arc(_) | Self::Line(_) | Self::Trapezoid(_) => None,
        }
    }

    /// The outline moved by `dx` and `dy` together with its rectangle.
    pub fn translate(self, dx: f32, dy: f32) -> Self {
        let moved = |point: Point| Point::new(point.x + dx, point.y + dy);
        match self {
            Self::Arc(arc) => Self::Arc(ArcGeometry {
                center: moved(arc.center),
                ..arc
            }),
            Self::Line(line) => Self::Line(line.placed(moved(line.start), moved(line.end), 1.0)),
            Self::Trapezoid(trapezoid) => Self::Trapezoid(trapezoid.translate(dx, dy)),
            Self::Fill(_) | Self::Stroke(..) => self,
        }
    }
}
