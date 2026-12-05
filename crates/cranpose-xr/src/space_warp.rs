//! Application SpaceWarp (`XR_FB_space_warp`) configuration and camera reprojection math.

use crate::{FieldOfView, Pose};

/// Default near clip distance in meters reported to `XR_FB_space_warp`.
pub const DEFAULT_NEAR_Z: f32 = 0.1;

/// Default far clip distance in meters reported to `XR_FB_space_warp`.
pub const DEFAULT_FAR_Z: f32 = 100.0;

// Reference distance in meters where camera reprojection matches the written depth plane.
#[allow(
    dead_code,
    reason = "used by the Android OpenXR SpaceWarp pass and tests"
)]
pub(crate) const REFERENCE_PLANE_DEPTH: f32 = 2.0;

/// Per-frame parameters for OpenXR Application SpaceWarp (`XR_FB_space_warp`).
///
/// When attached to [`StreamedViews::space_warp`](crate::StreamedViews::space_warp) on a headset
/// that supports `XR_FB_space_warp`, the runtime runs a quarter-resolution motion-vector pass
/// between the previous and current decoded frames and submits `XrCompositionLayerSpaceWarpInfoFB`
/// so the compositor synthesizes intermediate display frames at half host frame rate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpaceWarp {
    /// Change in the app's reference space since the previous frame (typically [`Pose::IDENTITY`]
    /// unless the app teleported or recentered its world space).
    pub app_space_delta_pose: Pose,
    /// Near clip distance in meters for the motion-vector depth buffer.
    pub near_z: f32,
    /// Far clip distance in meters for the motion-vector depth buffer.
    pub far_z: f32,
    /// When `true`, sets `XR_COMPOSITION_LAYER_SPACE_WARP_INFO_FRAME_SKIP_BIT_FB` to skip
    /// extrapolation across a hard cut or discontinuity.
    pub skip_frame: bool,
}

impl Default for SpaceWarp {
    fn default() -> Self {
        Self::new()
    }
}

impl SpaceWarp {
    /// Creates SpaceWarp settings with identity space delta and default near/far clip planes.
    pub const fn new() -> Self {
        Self {
            app_space_delta_pose: Pose::IDENTITY,
            near_z: DEFAULT_NEAR_Z,
            far_z: DEFAULT_FAR_Z,
            skip_frame: false,
        }
    }

    /// Creates SpaceWarp settings that request skipping extrapolation on this frame (for example,
    /// on the first frame or across a scene cut).
    pub const fn skip() -> Self {
        Self {
            skip_frame: true,
            ..Self::new()
        }
    }

    #[cfg_attr(
        all(target_arch = "wasm32", not(test)),
        expect(
            dead_code,
            reason = "a web page has no decoder, so no flat scene reads it"
        )
    )]
    pub(crate) fn checked(mut self) -> Result<Self, &'static str> {
        if !self.near_z.is_finite()
            || !self.far_z.is_finite()
            || self.near_z <= 0.0
            || self.far_z <= self.near_z
        {
            return Err("space warp near_z and far_z must be finite with 0 < near_z < far_z");
        }
        if !self
            .app_space_delta_pose
            .position
            .iter()
            .all(|v| v.is_finite())
        {
            return Err("space warp app_space_delta_pose has a non-finite position");
        }
        let squared: f32 = self
            .app_space_delta_pose
            .orientation
            .iter()
            .map(|v| v * v)
            .sum();
        if !squared.is_finite() || !(0.81..=1.21).contains(&squared) {
            return Err("space warp app_space_delta_pose orientation is far from unit length");
        }
        let len = squared.sqrt();
        self.app_space_delta_pose.orientation =
            self.app_space_delta_pose.orientation.map(|v| v / len);
        Ok(self)
    }
}

// OpenGL ES hyperbolic depth in `[0, 1]` matching eye-space distance `distance` along `-Z`.
#[allow(
    dead_code,
    reason = "used by the Android OpenXR SpaceWarp pass and tests"
)]
pub(crate) fn gl_depth_for_distance(distance: f32, near_z: f32, far_z: f32) -> f32 {
    let d = distance.clamp(near_z, far_z);
    ((far_z / (far_z - near_z)) * (1.0 - near_z / d)).clamp(0.0, 1.0)
}

// Scale mapping `(1 / (d_prev / d) - 1)` to OpenGL NDC Z delta `curr_ndc_z - prev_ndc_z`.
#[allow(
    dead_code,
    reason = "used by the Android OpenXR SpaceWarp pass and tests"
)]
pub(crate) fn ndc_z_scale(distance: f32, near_z: f32, far_z: f32) -> f32 {
    let d = distance.clamp(near_z, far_z);
    (2.0 * far_z * near_z) / (d * (far_z - near_z))
}

// Column-major 3x3 homography mapping current-frame OpenGL ES NDC `[x, y, 1]` on the reference
// plane at distance `plane_depth` along `-Z` to previous-frame homogeneous clip coordinates
// `[x_prev, y_prev, w_prev]`, where `w_prev = d_prev / plane_depth`.
#[allow(
    dead_code,
    reason = "used by the Android OpenXR SpaceWarp pass and tests"
)]
pub(crate) fn reprojection_homography(
    prev_pose: &Pose,
    prev_fov: &FieldOfView,
    curr_pose: &Pose,
    curr_fov: &FieldOfView,
    plane_depth: f32,
) -> [f32; 9] {
    let [px, py, pz, pw] = prev_pose.orientation;
    let [cx, cy, cz, cw] = curr_pose.orientation;
    let q_prev_inv = [-px, -py, -pz, pw];
    // Relative rotation `conj(q_prev) * q_curr` transforming current eye rays into previous eye space.
    let q_rel = quat_mul(q_prev_inv, [cx, cy, cz, cw]);
    let rot = quat_to_mat3(q_rel);
    let k_curr = fov_unproject(curr_fov);
    let p_prev = fov_project(prev_fov);
    let mut rk = mat3_mul(rot, k_curr);
    let d = plane_depth.max(1e-3);
    let dp = [
        curr_pose.position[0] - prev_pose.position[0],
        curr_pose.position[1] - prev_pose.position[1],
        curr_pose.position[2] - prev_pose.position[2],
    ];
    let t_rel = mat3_vec(quat_to_mat3(q_prev_inv), dp);
    rk[6] += t_rel[0] / d;
    rk[7] += t_rel[1] / d;
    rk[8] += t_rel[2] / d;
    mat3_mul(p_prev, rk)
}

#[cfg(test)]
pub(crate) fn reproject_ndc(homography: &[f32; 9], ndc: [f32; 2]) -> [f32; 2] {
    let (xy, _) = reproject_ndc_and_w(homography, ndc);
    xy
}

#[cfg(test)]
pub(crate) fn reproject_ndc_and_w(homography: &[f32; 9], ndc: [f32; 2]) -> ([f32; 2], f32) {
    let x = homography[0] * ndc[0] + homography[3] * ndc[1] + homography[6];
    let y = homography[1] * ndc[0] + homography[4] * ndc[1] + homography[7];
    let w = (homography[2] * ndc[0] + homography[5] * ndc[1] + homography[8]).max(1e-5);
    ([x / w, y / w], w)
}

#[allow(
    dead_code,
    reason = "used by the Android OpenXR SpaceWarp pass and tests"
)]
fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

#[allow(
    dead_code,
    reason = "used by the Android OpenXR SpaceWarp pass and tests"
)]
fn quat_to_mat3([x, y, z, w]: [f32; 4]) -> [f32; 9] {
    let (xx, yy, zz) = (x * x, y * y, z * z);
    let (xy, xz, yz) = (x * y, x * z, y * z);
    let (wx, wy, wz) = (w * x, w * y, w * z);
    // Column-major 3x3 rotation matrix.
    [
        1.0 - 2.0 * (yy + zz),
        2.0 * (xy + wz),
        2.0 * (xz - wy),
        2.0 * (xy - wz),
        1.0 - 2.0 * (xx + zz),
        2.0 * (yz + wx),
        2.0 * (xz + wy),
        2.0 * (yz - wx),
        1.0 - 2.0 * (xx + yy),
    ]
}

#[allow(
    dead_code,
    reason = "used by the Android OpenXR SpaceWarp pass and tests"
)]
fn mat3_vec(m: [f32; 9], v: [f32; 3]) -> [f32; 3] {
    [
        m[0] * v[0] + m[3] * v[1] + m[6] * v[2],
        m[1] * v[0] + m[4] * v[1] + m[7] * v[2],
        m[2] * v[0] + m[5] * v[1] + m[8] * v[2],
    ]
}

#[allow(
    dead_code,
    reason = "used by the Android OpenXR SpaceWarp pass and tests"
)]
fn fov_unproject(fov: &FieldOfView) -> [f32; 9] {
    let (l, r) = (fov.angle_left.tan(), fov.angle_right.tan());
    let (d, u) = (fov.angle_down.tan(), fov.angle_up.tan());
    let (sx, cx) = (0.5 * (r - l), 0.5 * (r + l));
    let (sy, cy) = (0.5 * (u - d), 0.5 * (u + d));
    // Column-major: col0 = (sx, 0, 0), col1 = (0, sy, 0), col2 = (cx, cy, -1)
    [sx, 0.0, 0.0, 0.0, sy, 0.0, cx, cy, -1.0]
}

#[allow(
    dead_code,
    reason = "used by the Android OpenXR SpaceWarp pass and tests"
)]
fn fov_project(fov: &FieldOfView) -> [f32; 9] {
    let (l, r) = (fov.angle_left.tan(), fov.angle_right.tan());
    let (d, u) = (fov.angle_down.tan(), fov.angle_up.tan());
    let (sx, cx) = (0.5 * (r - l), 0.5 * (r + l));
    let (sy, cy) = (0.5 * (u - d), 0.5 * (u + d));
    let (inv_sx, inv_sy) = (1.0 / sx, 1.0 / sy);
    // Column-major: col0 = (1/sx, 0, 0), col1 = (0, 1/sy, 0), col2 = (cx/sx, cy/sy, -1)
    [
        inv_sx,
        0.0,
        0.0,
        0.0,
        inv_sy,
        0.0,
        cx * inv_sx,
        cy * inv_sy,
        -1.0,
    ]
}

#[allow(
    dead_code,
    reason = "used by the Android OpenXR SpaceWarp pass and tests"
)]
fn mat3_mul(a: [f32; 9], b: [f32; 9]) -> [f32; 9] {
    let mut out = [0.0; 9];
    for col in 0..3 {
        for row in 0..3 {
            out[col * 3 + row] =
                a[row] * b[col * 3] + a[3 + row] * b[col * 3 + 1] + a[6 + row] * b[col * 3 + 2];
        }
    }
    out
}

#[cfg(test)]
#[path = "tests/space_warp_tests.rs"]
mod tests;
