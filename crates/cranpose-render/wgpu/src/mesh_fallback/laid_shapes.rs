// The shapes laid out last. A frame draws thousands of records of few shapes,
// so each shape is laid out once and moved to the place of each record.

use super::{
    record::{Record, Shape},
    strips::{Corner, Strips},
};

const PLACES: usize = 32;

// The corners and the strips of a fill or of a stroke whose edges start at
// the start of both axes.
#[derive(Default)]
pub(super) struct LaidShape {
    shape: Option<Shape>,
    pub(super) corners: Vec<Corner>,
    pub(super) indices: Vec<u16>,
}

// Each shape has one place, which the shapes that fall on it share in turn.
// Empty before the first one: a frame that draws no stand-ins starts anew.
#[derive(Default)]
pub(super) struct LaidShapes(Vec<LaidShape>);

impl LaidShapes {
    // `record` is a fill or a stroke of `shape`.
    pub(super) fn of(
        &mut self,
        shape: Shape,
        record: &Record<'_>,
        strips: &mut Strips,
    ) -> &LaidShape {
        if self.0.is_empty() {
            self.0.resize_with(PLACES, LaidShape::default);
        }
        let laid = &mut self.0[place(shape)];
        if laid.shape != Some(shape) {
            strips.clear();
            record.at_origin().lay(strips);
            laid.shape = Some(shape);
            std::mem::swap(&mut laid.corners, &mut strips.corners);
            std::mem::swap(&mut laid.indices, &mut strips.indices);
        }
        laid
    }
}

fn place(shape: Shape) -> usize {
    let [a, b, c, d]: [u64; 4] = bytemuck::cast(shape);
    let mixed = [b, c, d].into_iter().fold(a, |mixed, next| {
        (mixed ^ next)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .rotate_left(29)
    });
    mixed as usize % PLACES
}
