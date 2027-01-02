/// The fan of triangles in which Skia draws a corner of a shadow: how far a
/// point of the corner lies from the umbra toward the shadow's outer edge.
/// The fan's triangles meet the edge at the umbra line, at the umbra's inset
/// less the radius along it and at the corner, whose offsets Skia skews when
/// the umbra is deeper than the radius.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CornerFan {
    umbra: f32,
    // The umbra's inset less the corner's radius.
    straight: f32,
    per_umbra: f32,
    per_straight: f32,
    per_radius: f32,
    // The offset where the curve meets the edge, and both parts of the one at
    // the corner.
    outer: [f32; 2],
    diagonal: f32,
}

impl CornerFan {
    /// The fan of a corner whose umbra lies `umbra` in and whose radius is
    /// `radius`.
    pub fn new(umbra: f32, radius: f32) -> Self {
        let per_length = 1.0 / (2.0 * (radius * radius + umbra * umbra)).sqrt();
        let straight = umbra - radius;
        Self {
            umbra,
            straight,
            per_umbra: 1.0 / umbra,
            per_straight: if straight > 0.0 { 1.0 / straight } else { 0.0 },
            per_radius: 1.0 / radius,
            outer: [-straight * per_length, (-radius - umbra) * per_length],
            diagonal: umbra / (-std::f32::consts::SQRT_2 * straight - radius),
        }
    }

    /// The length of the offset that the fan interpolates at `along` and
    /// `across`, a point's distances out from the umbra's corner toward the
    /// two edges: 0 at the umbra and 1 on the outer edge.
    pub fn offset(&self, along: f32, across: f32) -> f32 {
        let (a, b) = if along >= across {
            (along, across)
        } else {
            (across, along)
        };
        if a <= 0.0 || self.umbra <= 0.0 {
            return 0.0;
        }
        let [x, y] = if b * self.umbra <= a * self.straight {
            let toward_curve = b * self.per_straight;
            let toward_edge = a * self.per_umbra - toward_curve;
            [
                toward_curve * self.outer[0],
                -toward_edge + toward_curve * self.outer[1],
            ]
        } else {
            let toward_curve = (a - b) * self.per_radius;
            let toward_corner = (a * self.per_umbra - toward_curve) * self.diagonal;
            [
                toward_curve * self.outer[0] + toward_corner,
                toward_curve * self.outer[1] + toward_corner,
            ]
        };
        (x * x + y * y).sqrt()
    }
}
