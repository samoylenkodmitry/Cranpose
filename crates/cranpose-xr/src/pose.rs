//! A place and a turn in the room.

/// A place in meters and a turn as a unit quaternion, in OpenXR's axes: x to the right, y up and
/// z toward the viewer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// The place, in meters.
    pub position: [f32; 3],
    /// The turn as a unit quaternion: x, y, z, w.
    pub orientation: [f32; 4],
}

impl Default for Pose {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Pose {
    /// No offset and no turn.
    pub const IDENTITY: Self = Self {
        position: [0.0; 3],
        orientation: [0.0, 0.0, 0.0, 1.0],
    };

    /// The pose at `position` with no turn.
    pub const fn at(position: [f32; 3]) -> Self {
        Self {
            position,
            orientation: [0.0, 0.0, 0.0, 1.0],
        }
    }

    /// The pose at `position` whose front (`+z`) faces `target`, with `+y` aligned toward `up` as
    /// far as that facing allows.
    ///
    /// When `target` coincides with `position`, `+z` points along `[0.0, 0.0, 1.0]`. When `up` is
    /// zero or lies along the facing direction, `+y` falls back to `[0.0, 1.0, 0.0]` or
    /// `[0.0, 0.0, -1.0]`. Jetpack XR has no counterpart.
    pub fn facing(position: [f32; 3], target: [f32; 3], up: [f32; 3]) -> Self {
        let to_target = [
            target[0] - position[0],
            target[1] - position[1],
            target[2] - position[2],
        ];
        let z = normalize_or(to_target, [0.0, 0.0, 1.0]);
        let y = perpendicular_unit(up, z)
            .or_else(|| perpendicular_unit([0.0, 1.0, 0.0], z))
            .or_else(|| perpendicular_unit([0.0, 0.0, -1.0], z))
            .unwrap_or([0.0, 1.0, 0.0]);
        let x = cross(y, z);
        Self {
            position,
            orientation: turn_of_axes(x, y, z),
        }
    }

    /// Turns the direction `v` by this pose's turn.
    pub fn rotate(&self, v: [f32; 3]) -> [f32; 3] {
        rotate(self.orientation, v)
    }

    /// Turns the direction `v` back by this pose's turn.
    pub fn unrotate(&self, v: [f32; 3]) -> [f32; 3] {
        let [x, y, z, w] = self.orientation;
        rotate([-x, -y, -z, w], v)
    }

    /// The pose that undoes this pose: the frame that this pose is given in, given in this
    /// pose's own frame.
    pub fn inverse(&self) -> Self {
        let [x, y, z, w] = self.orientation;
        let orientation = [-x, -y, -z, w];
        let back = rotate(orientation, self.position);
        Self {
            position: back.map(|v| -v),
            orientation,
        }
    }

    /// The pose `child`, given in this pose's frame, in the frame this pose is given in.
    pub fn then(&self, child: &Self) -> Self {
        let moved = self.rotate(child.position);
        Self {
            position: [
                self.position[0] + moved[0],
                self.position[1] + moved[1],
                self.position[2] + moved[2],
            ],
            orientation: multiply(self.orientation, child.orientation),
        }
    }
}

// The pose `share` of the way from `from` to `to`: the place on the straight line between them and
// the turn on the shorter arc between them. A share of 0 gives `from` and a share of 1 gives `to`.
pub(crate) fn toward(from: &Pose, to: &Pose, share: f32) -> Pose {
    let position = [0, 1, 2]
        .map(|axis| from.position[axis] + (to.position[axis] - from.position[axis]) * share);
    // A quaternion and its negation are the same turn. The blend takes the one nearer to `from`, so
    // it runs along the shorter arc.
    let dot: f32 = from
        .orientation
        .iter()
        .zip(to.orientation)
        .map(|(a, b)| a * b)
        .sum();
    let sign = if dot < 0.0 { -1.0 } else { 1.0 };
    let blend = [0, 1, 2, 3]
        .map(|i| from.orientation[i] + (sign * to.orientation[i] - from.orientation[i]) * share);
    let length = blend.iter().map(|v| v * v).sum::<f32>().sqrt();
    let orientation = if length > f32::EPSILON {
        blend.map(|v| v / length)
    } else {
        to.orientation
    };
    Pose {
        position,
        orientation,
    }
}

// The pitch, the yaw and the roll of `pose` in degrees, in the room's axes: the pitch of the forward
// axis above the level, its heading about the vertical axis and the roll of the up axis about the
// forward axis. The heading of a pose that points nearly straight up or down is 0.
pub(crate) fn pitch_yaw_roll_degrees(pose: &Pose) -> [f32; 3] {
    let ahead = pose.rotate([0.0, 0.0, -1.0]);
    let right = pose.rotate([1.0, 0.0, 0.0]);
    let up = pose.rotate([0.0, 1.0, 0.0]);
    [
        ahead[1].clamp(-1.0, 1.0).asin().to_degrees(),
        heading_degrees(pose).unwrap_or(0.0),
        right[1].atan2(up[1]).to_degrees(),
    ]
}

// The turn by `pitch` about x, then `yaw` about y, then `roll` about z, as seen from the turned
// frame, all in degrees: a head that turns left by yaw, then nods by pitch.
pub(crate) fn turn_degrees(pitch: f32, yaw: f32, roll: f32) -> [f32; 4] {
    let about = |axis: [f32; 3], degrees: f32| {
        let (sin, cos) = (degrees.to_radians() / 2.0).sin_cos();
        [axis[0] * sin, axis[1] * sin, axis[2] * sin, cos]
    };
    multiply(
        multiply(about([0.0, 1.0, 0.0], yaw), about([1.0, 0.0, 0.0], pitch)),
        about([0.0, 0.0, 1.0], roll),
    )
}

// A forward axis whose level part is shorter than this is too steep to give a heading: about 6
// degrees from the vertical.
const STEEP: f32 = 0.1;

// The turn about the vertical axis, in degrees, that takes the direction straight ahead (-z) to
// where `pose` points, seen from above. `None` while `pose` points nearly straight up or down.
pub(crate) fn heading_degrees(pose: &Pose) -> Option<f32> {
    let ahead = pose.rotate([0.0, 0.0, -1.0]);
    let level = ahead[0].hypot(ahead[2]);
    (level >= STEEP).then(|| (-ahead[0]).atan2(-ahead[2]).to_degrees())
}

// The unit quaternion x, y, z, w of the turn that takes the x, y and z axes to `x`, `y` and
// `z`, which are unit vectors at right angles with `x` cross `y` equal to `z`.
pub(crate) fn turn_of_axes(x: [f32; 3], y: [f32; 3], z: [f32; 3]) -> [f32; 4] {
    // The turn's matrix has these axes as its columns: m[row][column]
    let m = [[x[0], y[0], z[0]], [x[1], y[1], z[1]], [x[2], y[2], z[2]]];
    let trace = m[0][0] + m[1][1] + m[2][2];
    // Each branch divides by the largest of w, x, y and z, which keeps the division exact
    if trace > 0.0 {
        let s = 2.0 * (trace + 1.0).sqrt();
        [
            (m[2][1] - m[1][2]) / s,
            (m[0][2] - m[2][0]) / s,
            (m[1][0] - m[0][1]) / s,
            0.25 * s,
        ]
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = 2.0 * (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt();
        [
            0.25 * s,
            (m[0][1] + m[1][0]) / s,
            (m[0][2] + m[2][0]) / s,
            (m[2][1] - m[1][2]) / s,
        ]
    } else if m[1][1] > m[2][2] {
        let s = 2.0 * (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt();
        [
            (m[0][1] + m[1][0]) / s,
            0.25 * s,
            (m[1][2] + m[2][1]) / s,
            (m[0][2] - m[2][0]) / s,
        ]
    } else {
        let s = 2.0 * (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt();
        [
            (m[0][2] + m[2][0]) / s,
            (m[1][2] + m[2][1]) / s,
            0.25 * s,
            (m[1][0] - m[0][1]) / s,
        ]
    }
}

fn multiply(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize_or(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let sq = dot(v, v);
    if sq > 1e-12 {
        let inv = 1.0 / sq.sqrt();
        [v[0] * inv, v[1] * inv, v[2] * inv]
    } else {
        fallback
    }
}

fn perpendicular_unit(v: [f32; 3], axis: [f32; 3]) -> Option<[f32; 3]> {
    let v_sq = dot(v, v);
    if v_sq <= 1e-12 {
        return None;
    }
    let along = dot(v, axis);
    let perp = [
        v[0] - axis[0] * along,
        v[1] - axis[1] * along,
        v[2] - axis[2] * along,
    ];
    let sq = dot(perp, perp);
    (sq > 1e-8 * v_sq).then(|| {
        let inv = 1.0 / sq.sqrt();
        [perp[0] * inv, perp[1] * inv, perp[2] * inv]
    })
}

fn rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let u = [q[0], q[1], q[2]];
    let w = q[3];
    // v + 2w(u x v) + 2 u x (u x v)
    let t = cross(u, v);
    let t2 = cross(u, t);
    [
        v[0] + 2.0 * (w * t[0] + t2[0]),
        v[1] + 2.0 * (w * t[1] + t2[1]),
        v[2] + 2.0 * (w * t[2] + t2[2]),
    ]
}

#[cfg(test)]
#[path = "tests/pose_tests.rs"]
mod tests;
