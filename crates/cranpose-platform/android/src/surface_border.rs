/// What Android tells about the border that a surface has around the frame of
/// its window.
///
/// A freeform window draws its shadow into that border, and it takes the drags
/// of its edges there. A window that fills the screen has none. The bars of
/// the system and the keyboard lie inside the frame, so the content rect of an
/// activity does not tell the border.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceBorder {
    /// The place of the frame in the surface, in physical pixels.
    Exact {
        /// The width of the border on the left.
        left: i32,
        /// The height of the border at the top.
        top: i32,
    },
    /// The size of the frame in physical pixels, from a system that does not
    /// tell the border itself.
    Frame {
        /// The width of the frame.
        width: i32,
        /// The height of the frame.
        height: i32,
    },
}

impl SurfaceBorder {
    /// The place of the frame in a surface of this size, in physical pixels:
    /// the offset for
    /// [`AndroidPlatform::set_input_surface_offset_px`](crate::AndroidPlatform::set_input_surface_offset_px).
    pub fn offset_px(self, surface_width: i32, surface_height: i32) -> (f64, f64) {
        let half = |surface: i32, frame: i32| f64::from((surface - frame).max(0)) / 2.0;
        match self {
            Self::Exact { left, top } => (f64::from(left), f64::from(top)),
            Self::Frame { width, height } => {
                (half(surface_width, width), half(surface_height, height))
            }
        }
    }
}
