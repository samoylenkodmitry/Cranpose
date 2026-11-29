use super::*;

fn close(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5)
}

#[test]
fn a_yaw_of_ninety_degrees_turns_forward_to_the_left() {
    let pose = Pose {
        position: [0.0; 3],
        orientation: turn_degrees(0.0, 90.0, 0.0),
    };
    assert!(close(pose.rotate([0.0, 0.0, -1.0]), [-1.0, 0.0, 0.0]));
    assert!(close(pose.unrotate([-1.0, 0.0, 0.0]), [0.0, 0.0, -1.0]));
}

#[test]
fn a_positive_pitch_turns_forward_up() {
    let pose = Pose {
        position: [0.0; 3],
        orientation: turn_degrees(30.0, 0.0, 0.0),
    };
    let forward = pose.rotate([0.0, 0.0, -1.0]);
    assert!(forward[1] > 0.49 && forward[1] < 0.51);
}

#[test]
fn a_child_pose_moves_with_its_parent_turn() {
    let parent = Pose {
        position: [1.0, 0.0, 0.0],
        orientation: turn_degrees(0.0, 90.0, 0.0),
    };
    let child = parent.then(&Pose::at([0.0, 0.0, -2.0]));
    assert!(close(child.position, [-1.0, 0.0, 0.0]));
    assert!(close(child.rotate([0.0, 0.0, -1.0]), [-1.0, 0.0, 0.0]));
}

#[test]
fn facing_turns_front_toward_target_from_any_side() {
    let center = [0.1, 0.9, -1.0];
    let offsets = [
        [0.0, 0.0, 1.5],
        [0.0, 0.0, -1.5],
        [-1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.3, -0.5, -0.4],
        [0.0, 1.2, 0.0],
        [0.0, -1.2, 0.0],
    ];
    for offset in offsets {
        let target = [
            center[0] + offset[0],
            center[1] + offset[1],
            center[2] + offset[2],
        ];
        let pose = Pose::facing(center, target, [0.0, 1.0, 0.0]);
        assert_eq!(pose.position, center);
        let len = dot(offset, offset).sqrt();
        let expected_z = offset.map(|v| v / len);
        let x = pose.rotate([1.0, 0.0, 0.0]);
        let y = pose.rotate([0.0, 1.0, 0.0]);
        let z = pose.rotate([0.0, 0.0, 1.0]);
        assert!(close(z, expected_z), "{offset:?}: {z:?}");
        assert!(dot(y, offset).abs() < 1e-5, "{offset:?}: {y:?}");
        assert!((dot(y, y) - 1.0).abs() < 1e-5, "{offset:?}: {y:?}");
        assert!(close(cross(x, y), z), "right-handed basis for {offset:?}");
    }
}

#[test]
fn facing_aligns_top_with_the_given_up_direction() {
    let center = [0.1, 0.9, -1.0];
    for offset in [[0.0, 0.0, 1.5], [0.0, 0.0, -1.5], [1.0, 0.4, 0.0]] {
        let target = [
            center[0] + offset[0],
            center[1] + offset[1],
            center[2] + offset[2],
        ];
        let top = Pose::facing(center, target, [0.0, 1.0, 0.0]).rotate([0.0, 1.0, 0.0]);
        assert!(top[1] > 0.9, "{offset:?}: {top:?}");
    }

    // A tilted up hint rolls the pose so +y matches the hint perpendicular to the facing direction.
    let tilted = Pose::facing([0.0, 0.0, -1.0], [0.0, 0.0, 0.0], [1.0, 1.0, 0.0]);
    let s = std::f32::consts::FRAC_1_SQRT_2;
    assert!(close(tilted.rotate([0.0, 0.0, 1.0]), [0.0, 0.0, 1.0]));
    assert!(close(tilted.rotate([0.0, 1.0, 0.0]), [s, s, 0.0]));
    assert!(close(tilted.rotate([1.0, 0.0, 0.0]), [s, -s, 0.0]));
}

#[test]
fn facing_handles_coincident_target_and_degenerate_up() {
    let center = [0.1, 0.9, -1.0];
    let same = Pose::facing(center, center, [0.0, 1.0, 0.0]);
    assert!(close(same.rotate([0.0, 0.0, 1.0]), [0.0, 0.0, 1.0]));
    assert!(close(same.rotate([0.0, 1.0, 0.0]), [0.0, 1.0, 0.0]));

    // Zero up and up parallel to facing both produce a valid orthonormal basis.
    for bad_up in [[0.0, 0.0, 0.0], [0.0, 0.0, 1.0]] {
        let pose = Pose::facing([0.0, 0.0, -1.0], [0.0, 0.0, 0.0], bad_up);
        assert!(close(pose.rotate([0.0, 0.0, 1.0]), [0.0, 0.0, 1.0]));
        assert!(close(pose.rotate([0.0, 1.0, 0.0]), [0.0, 1.0, 0.0]));
    }
}
