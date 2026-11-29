//! How a surface's picture divides between the eyes.

/// How the picture of a [`SpatialExternalSurface`](crate::SpatialExternalSurface) divides
/// between the eyes. Jetpack XR's `StereoMode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StereoMode {
    /// Each eye sees the whole picture.
    #[default]
    Mono,
    /// The left half of the picture goes to the left eye, and the right half to the right eye.
    SideBySide,
    /// The top half of the picture goes to the left eye, and the bottom half to the right eye.
    TopBottom,
}

// The eyes that see a part of a picture.
#[cfg_attr(
    not(any(test, all(headset, target_os = "android"))),
    expect(dead_code, reason = "the headset backend uses it")
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Eye {
    Both,
    Left,
    Right,
}

// The part of a picture that some eyes see: the pixel of its top left corner and its width and
// height in pixels.
#[cfg_attr(
    not(any(test, all(headset, target_os = "android"))),
    expect(dead_code, reason = "the headset backend uses it")
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EyeView {
    pub(crate) eye: Eye,
    pub(crate) offset: [u32; 2],
    pub(crate) extent: [u32; 2],
}

impl StereoMode {
    #[cfg_attr(
        not(any(test, all(headset, target_os = "android"))),
        expect(dead_code, reason = "the headset backend calls it")
    )]
    // The parts of a picture of `size` pixels, one for each layer that shows the picture. An odd
    // side leaves its last pixel out of both halves. `source_rect` crops each eye's part to
    // normalized `[u0, v0, u1, v1]` coordinates in `[0.0, 1.0]`.
    pub(crate) fn views(
        self,
        size: (u32, u32),
        source_rect: Option<[f32; 4]>,
    ) -> impl Iterator<Item = EyeView> {
        let (width, height) = size;
        let (half_width, half_height) = (width / 2, height / 2);
        let views = match self {
            Self::Mono => [
                Some(EyeView {
                    eye: Eye::Both,
                    offset: [0, 0],
                    extent: [width, height],
                }),
                None,
            ],
            Self::SideBySide => [
                Some(EyeView {
                    eye: Eye::Left,
                    offset: [0, 0],
                    extent: [half_width, height],
                }),
                Some(EyeView {
                    eye: Eye::Right,
                    offset: [half_width, 0],
                    extent: [half_width, height],
                }),
            ],
            Self::TopBottom => [
                Some(EyeView {
                    eye: Eye::Left,
                    offset: [0, 0],
                    extent: [width, half_height],
                }),
                Some(EyeView {
                    eye: Eye::Right,
                    offset: [0, half_height],
                    extent: [width, half_height],
                }),
            ],
        };
        views
            .into_iter()
            .flatten()
            .map(move |view| match source_rect {
                Some(rect) => crop_view(view, rect),
                None => view,
            })
    }
}

#[cfg_attr(
    not(any(test, all(headset, target_os = "android"))),
    expect(dead_code, reason = "the headset backend calls it")
)]
// Maps normalized `[u0, v0, u1, v1]` crop bounds into pixel offset and extent inside `view`.
// Non-finite inputs fall back to the full eye view. Degenerate or out-of-range coordinates clamp
// inside `view` with an extent of at least one pixel when `view` itself is non-empty.
fn crop_view(view: EyeView, rect: [f32; 4]) -> EyeView {
    if !rect.iter().all(|value| value.is_finite()) || view.extent[0] == 0 || view.extent[1] == 0 {
        return view;
    }
    let u0 = rect[0].clamp(0.0, 1.0);
    let v0 = rect[1].clamp(0.0, 1.0);
    let u1 = rect[2].clamp(u0, 1.0);
    let v1 = rect[3].clamp(v0, 1.0);
    let x0 = crop_pixel(u0, view.extent[0]);
    let y0 = crop_pixel(v0, view.extent[1]);
    let x1 = crop_pixel(u1, view.extent[0]);
    let y1 = crop_pixel(v1, view.extent[1]);
    let left = x0.min(view.extent[0] - 1);
    let top = y0.min(view.extent[1] - 1);
    let width = x1.saturating_sub(left).max(1).min(view.extent[0] - left);
    let height = y1.saturating_sub(top).max(1).min(view.extent[1] - top);
    EyeView {
        eye: view.eye,
        offset: [view.offset[0] + left, view.offset[1] + top],
        extent: [width, height],
    }
}

#[cfg_attr(
    not(any(test, all(headset, target_os = "android"))),
    expect(dead_code, reason = "crop_view calls it")
)]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "coord is clamped to 0..=1 so coord * extent stays within 0..=extent"
)]
fn crop_pixel(coord: f32, extent: u32) -> u32 {
    (f64::from(coord) * f64::from(extent)).round() as u32
}

#[cfg(test)]
#[path = "tests/stereo_mode_tests.rs"]
mod tests;
