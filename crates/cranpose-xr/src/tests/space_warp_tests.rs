use super::*;

#[test]
fn space_warp_validates_clip_planes_and_pose() {
    assert!(SpaceWarp::new().checked().is_ok());
    assert!(SpaceWarp::skip().checked().is_ok());

    let bad_near = SpaceWarp {
        near_z: 0.0,
        ..SpaceWarp::new()
    };
    assert!(bad_near.checked().is_err());

    let inverted = SpaceWarp {
        near_z: 10.0,
        far_z: 5.0,
        ..SpaceWarp::new()
    };
    assert!(inverted.checked().is_err());

    let bad_pose = SpaceWarp {
        app_space_delta_pose: Pose {
            position: [0.0; 3],
            orientation: [0.0; 4],
        },
        ..SpaceWarp::new()
    };
    assert!(bad_pose.checked().is_err());
}

#[test]
fn static_camera_reprojection_produces_zero_motion() {
    let fov = FieldOfView {
        angle_left: -0.94,
        angle_right: 0.70,
        angle_up: 0.77,
        angle_down: -0.96,
    };
    let pose = Pose::IDENTITY;
    let h = reprojection_homography(&pose, &fov, &pose, &fov);
    for point in [[0.0, 0.0], [-0.5, 0.4], [0.8, -0.75]] {
        let prev = reproject_ndc(&h, point);
        assert!((prev[0] - point[0]).abs() < 1e-5, "{point:?} -> {prev:?}");
        assert!((prev[1] - point[1]).abs() < 1e-5, "{point:?} -> {prev:?}");
    }
}

#[test]
fn yaw_left_moves_center_world_ray_right_in_ndc() {
    // Symmetric 90-degree FOV (half-angle = 45 deg, tan = 1.0).
    let fov = FieldOfView::symmetric(std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2);
    let theta: f32 = 0.1; // +0.1 rad yaw left around +Y
    let prev_pose = Pose::IDENTITY;
    let curr_pose = Pose {
        position: [0.0; 3],
        orientation: [0.0, (theta * 0.5).sin(), 0.0, (theta * 0.5).cos()],
    };
    let h = reprojection_homography(&prev_pose, &fov, &curr_pose, &fov);
    let prev_ndc = reproject_ndc(&h, [0.0, 0.0]);
    let expected_prev_x = -theta.tan();
    assert!(
        (prev_ndc[0] - expected_prev_x).abs() < 1e-4,
        "expected prev_x={expected_prev_x}, got {}",
        prev_ndc[0]
    );
    assert!(prev_ndc[1].abs() < 1e-5);
    // Motion vector curr - prev is positive (+X, rightward on screen).
    let motion_x = 0.0 - prev_ndc[0];
    assert!(motion_x > 0.09);
}

#[test]
fn pitch_up_moves_center_world_ray_down_in_ndc() {
    let fov = FieldOfView::symmetric(std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2);
    let theta: f32 = 0.08; // +0.08 rad pitch up around +X
    let prev_pose = Pose::IDENTITY;
    let curr_pose = Pose {
        position: [0.0; 3],
        orientation: [(theta * 0.5).sin(), 0.0, 0.0, (theta * 0.5).cos()],
    };
    let h = reprojection_homography(&prev_pose, &fov, &curr_pose, &fov);
    let prev_ndc = reproject_ndc(&h, [0.0, 0.0]);
    let expected_prev_y = theta.tan();
    assert!(
        (prev_ndc[1] - expected_prev_y).abs() < 1e-4,
        "expected prev_y={expected_prev_y}, got {}",
        prev_ndc[1]
    );
    assert!(prev_ndc[0].abs() < 1e-5);
    // Motion vector curr - prev is negative (-Y, downward on screen).
    let motion_y = 0.0 - prev_ndc[1];
    assert!(motion_y < -0.07);
}
