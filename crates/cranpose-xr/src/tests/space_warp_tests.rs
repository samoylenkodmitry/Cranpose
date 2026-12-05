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
    let h = reprojection_homography(&pose, &fov, &pose, &fov, REFERENCE_PLANE_DEPTH);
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
    let h = reprojection_homography(&prev_pose, &fov, &curr_pose, &fov, REFERENCE_PLANE_DEPTH);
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
    let h = reprojection_homography(&prev_pose, &fov, &curr_pose, &fov, REFERENCE_PLANE_DEPTH);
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

#[test]
fn lateral_and_forward_translation_match_reference_depth_plane() {
    let fov = FieldOfView::symmetric(std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2);
    let prev = Pose::IDENTITY;
    let d = REFERENCE_PLANE_DEPTH;

    // Moving right by +0.1 m shifts a stationary point at depth `d` left by -0.1 / d in NDC.
    let stepped_right = Pose {
        position: [0.1, 0.0, 0.0],
        orientation: [0.0, 0.0, 0.0, 1.0],
    };
    let h_lat = reprojection_homography(&prev, &fov, &stepped_right, &fov, d);
    let (prev_ndc, w_lat) = reproject_ndc_and_w(&h_lat, [0.0, 0.0]);
    assert!((prev_ndc[0] - 0.1 / d).abs() < 1e-5, "{prev_ndc:?}");
    assert!((w_lat - 1.0).abs() < 1e-5, "{w_lat}");
    assert!((0.0 - prev_ndc[0] + 0.1 / d).abs() < 1e-5);

    // Moving forward (-Z by 0.1 m) expands off-center points outward and reduces NDC depth.
    let stepped_forward = Pose {
        position: [0.0, 0.0, -0.1],
        orientation: [0.0, 0.0, 0.0, 1.0],
    };
    let h_fwd = reprojection_homography(&prev, &fov, &stepped_forward, &fov, d);
    let (prev_ndc, w_fwd) = reproject_ndc_and_w(&h_fwd, [0.5, 0.0]);
    let expected_w = (d + 0.1) / d;
    assert!((w_fwd - expected_w).abs() < 1e-5, "{w_fwd}");
    assert!(
        (prev_ndc[0] - 0.5 / expected_w).abs() < 1e-5,
        "{prev_ndc:?}"
    );
    let dz = ndc_z_scale(d, DEFAULT_NEAR_Z, DEFAULT_FAR_Z) * (1.0 / w_fwd - 1.0);
    assert!(
        dz < 0.0,
        "moving closer must yield negative NDC Z delta, got {dz}"
    );

    // Depth helper maps near -> 0, far -> 1, and 2 m to ~0.951.
    assert!(gl_depth_for_distance(DEFAULT_NEAR_Z, DEFAULT_NEAR_Z, DEFAULT_FAR_Z).abs() < 1e-6);
    assert!(
        (gl_depth_for_distance(DEFAULT_FAR_Z, DEFAULT_NEAR_Z, DEFAULT_FAR_Z) - 1.0).abs() < 1e-6
    );
    let gl_2m = gl_depth_for_distance(2.0, DEFAULT_NEAR_Z, DEFAULT_FAR_Z);
    assert!((gl_2m - 0.950_951).abs() < 1e-4, "{gl_2m}");
}
