// The size that the application asks of a window.

use winit::{
    dpi::{LogicalSize, Size},
    window::Window,
};

// winit turns a logical size into pixels by the scale it holds. After a new DPI
// on X11 that is the scale of the window's creation, so the size goes in pixels.
pub(crate) fn requested_size(
    window: &dyn Window,
    width: f32,
    height: f32,
    scale_factor: f64,
) -> Size {
    let size = LogicalSize::new(width, height);
    if window.scale_factor().to_bits() == scale_factor.to_bits() {
        size.into()
    } else {
        size.to_physical::<u32>(scale_factor).into()
    }
}
