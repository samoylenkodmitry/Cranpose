//! What a streamed scene says about the pictures of its frames.

use std::time::Duration;

use cranpose::CropRect;

use crate::{FieldOfView, FoveatedEncoding, Pose, Sharpening, SpaceWarp, SuperResolution};

#[cfg_attr(
    all(target_arch = "wasm32", not(test)),
    expect(
        dead_code,
        reason = "a web page has no decoder, so no flat scene reads it"
    )
)]
// An angle at or beyond this many radians from the view's direction has no picture plane.
const MAX_ANGLE: f32 = std::f32::consts::FRAC_PI_2 - 0.01;

/// One eye's view of a streamed frame: where the frame was rendered from, and which part of the
/// frame is the picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StreamedView {
    /// The eye's pose when the frame was rendered, in the app's room: the space of
    /// [`SpatialPanel`](crate::SpatialPanel)s, with its origin where the head was when the app
    /// started.
    pub pose: Pose,
    /// The field of view that the frame was rendered with.
    pub fov: FieldOfView,
    /// The part of the frame that holds this eye's picture, in pixels from the frame's top left
    /// corner. A foveated picture fills the rectangle as the host encoded it, with its padding.
    pub rect: CropRect,
    /// How the host compressed the picture's edges, or `None` for a picture that has the same
    /// density everywhere. The headset undoes the compression, so the compositor receives the
    /// eye's full view, whose size is [`FoveatedEncoding::full_size`], and the `fov` is the field
    /// of view of that full view.
    pub foveation: Option<FoveatedEncoding>,
    /// Optional single-pass Snapdragon Game Super Resolution (SGSR) upscaling and edge-directed
    /// sharpening applied on the headset GPU, or `None` for standard bilinear sampling.
    pub super_resolution: Option<SuperResolution>,
}

/// The views of a streamed frame, one for each eye.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StreamedViews {
    /// The left eye's view.
    pub left: StreamedView,
    /// The right eye's view.
    pub right: StreamedView,
    /// The time at which the host wants the frame's pictures to reach the display, on the clock
    /// of [`XrFrame::predicted_display_time`](crate::XrFrame::predicted_display_time), or `None`
    /// when the host gives none. The headset shows the waiting frame whose target lies closest to
    /// the display time of the frame that it submits. Frames with no target follow the newest
    /// frame.
    pub target_display_time: Option<Duration>,
    /// Optional OpenXR Application SpaceWarp (`XR_FB_space_warp`) parameters for this frame, or
    /// `None` when SpaceWarp is inactive.
    pub space_warp: Option<SpaceWarp>,
    /// Optional compositor sharpening (`XR_FB_composition_layer_settings`) applied when the
    /// runtime projects this frame onto the display, keeping zero-copy direct surface streams free
    /// of an intermediate GPU pass.
    pub sharpening: Sharpening,
}

impl StreamedViews {
    #[cfg_attr(
        all(target_arch = "wasm32", not(test)),
        expect(
            dead_code,
            reason = "a web page has no decoder, so no flat scene reads it"
        )
    )]
    // The views with unit orientations, if the headset's compositor can show them: the poses are
    // finite, the fields of view are proper, and each rectangle lies inside a picture of
    // `picture` pixels. A quaternion of a few percent off unit length is a rounding of the app.
    pub(crate) fn checked(self, picture: (u32, u32)) -> Result<Self, &'static str> {
        self.checked_stereo(picture, picture)
    }

    #[cfg_attr(
        all(target_arch = "wasm32", not(test)),
        expect(
            dead_code,
            reason = "a web page has no decoder, so no flat scene reads it"
        )
    )]
    // Like `checked`, when the left and right eyes come from separate decoded frames.
    pub(crate) fn checked_stereo(
        self,
        left_picture: (u32, u32),
        right_picture: (u32, u32),
    ) -> Result<Self, &'static str> {
        let space_warp = match self.space_warp {
            Some(sw) => Some(sw.checked()?),
            None => None,
        };
        Ok(Self {
            left: self.left.checked(left_picture)?,
            right: self.right.checked(right_picture)?,
            space_warp,
            ..self
        })
    }
}

impl StreamedView {
    #[cfg_attr(
        all(target_arch = "wasm32", not(test)),
        expect(
            dead_code,
            reason = "a web page has no decoder, so no flat scene reads it"
        )
    )]
    fn checked(mut self, picture: (u32, u32)) -> Result<Self, &'static str> {
        self.pose = checked_pose(self.pose)?;
        checked_fov(self.fov)?;
        checked_rect(self.rect, picture)?;
        if let Some(foveation) = &self.foveation {
            foveation.checked()?;
        }
        if let Some(super_resolution) = self.super_resolution {
            super_resolution.checked()?;
        }
        Ok(self)
    }

    #[cfg_attr(
        not(any(test, all(headset, target_os = "android"))),
        expect(dead_code, reason = "the headset backend calls it")
    )]
    // The size in pixels of the picture that the compositor receives: the super-resolution target
    // when active, else the full view of a foveated picture, else the rectangle itself.
    pub(crate) fn output_size(&self) -> (u32, u32) {
        if let Some(super_resolution) = self.super_resolution {
            return super_resolution.output_size;
        }
        self.foveation
            .map_or((self.rect.width, self.rect.height), |foveation| {
                foveation.full_size
            })
    }
}

#[cfg_attr(
    all(target_arch = "wasm32", not(test)),
    expect(
        dead_code,
        reason = "a web page has no decoder, so no flat scene reads it"
    )
)]
fn checked_pose(mut pose: Pose) -> Result<Pose, &'static str> {
    if !pose.position.iter().all(|v| v.is_finite()) {
        return Err("a pose has a position that is not finite");
    }
    let squared: f32 = pose.orientation.iter().map(|v| v * v).sum();
    if !squared.is_finite() || !(0.81..=1.21).contains(&squared) {
        return Err("a pose has an orientation that is far from a unit quaternion");
    }
    let length = squared.sqrt();
    pose.orientation = pose.orientation.map(|v| v / length);
    Ok(pose)
}

#[cfg_attr(
    all(target_arch = "wasm32", not(test)),
    expect(
        dead_code,
        reason = "a web page has no decoder, so no flat scene reads it"
    )
)]
fn checked_fov(fov: FieldOfView) -> Result<(), &'static str> {
    let FieldOfView {
        angle_left,
        angle_right,
        angle_up,
        angle_down,
    } = fov;
    let angles = [angle_left, angle_right, angle_up, angle_down];
    if !angles.iter().all(|angle| angle.abs() < MAX_ANGLE) {
        return Err("a field of view has an angle that is not finite or reaches 90 degrees");
    }
    if angle_left >= angle_right || angle_down >= angle_up {
        return Err("a field of view has no area");
    }
    Ok(())
}

#[cfg_attr(
    all(target_arch = "wasm32", not(test)),
    expect(
        dead_code,
        reason = "a web page has no decoder, so no flat scene reads it"
    )
)]
fn checked_rect(rect: CropRect, picture: (u32, u32)) -> Result<(), &'static str> {
    let CropRect {
        x,
        y,
        width,
        height,
    } = rect;
    let inside = x.checked_add(width).is_some_and(|right| right <= picture.0)
        && y.checked_add(height)
            .is_some_and(|bottom| bottom <= picture.1);
    if width == 0 || height == 0 || !inside {
        return Err("a rectangle is empty or lies outside the picture");
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests/streamed_view_tests.rs"]
mod tests;
