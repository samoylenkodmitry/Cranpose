use crate::{
    render::TargetRect,
    scissor::{intersect_target_rects, quad_pixels},
};

// Where a blit lands: `rect` (x, y, width, height) in the pixels of a
// target `target` pixels in size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BlitDest {
    pub(crate) rect: (f32, f32, f32, f32),
    pub(crate) target: (u32, u32),
}

impl BlitDest {
    // The pixels within `scissor` that the blit colours, `None` for none.
    pub(crate) fn pixels(self, scissor: Option<TargetRect>) -> Option<TargetRect> {
        let (x, y, width, height) = self.rect;
        let pixels = quad_pixels([x, y, x + width, y + height], self.target)?;
        match scissor {
            Some(scissor) => intersect_target_rects(pixels, scissor),
            None => Some(pixels),
        }
    }

    // The rect's left, top, right and bottom in clip space, where the
    // blit's vertex stage places its quad.
    pub(super) fn clip(self) -> [f32; 4] {
        let (x, y, width, height) = self.rect;
        let (target_width, target_height) = (self.target.0 as f32, self.target.1 as f32);
        [
            x / target_width * 2.0 - 1.0,
            1.0 - y / target_height * 2.0,
            (x + width) / target_width * 2.0 - 1.0,
            1.0 - (y + height) / target_height * 2.0,
        ]
    }
}
