use cranpose_services::{CameraFrame, FrameFormat};

#[test]
fn landscape_camera_crops_before_turning_and_preserves_the_center() {
    let bytes = (0..8).flat_map(|x| [x, x, x]).collect();
    let frame = CameraFrame::new(4, 2, FrameFormat::Rgb8, 90, 1, bytes).expect("RGB frame");
    let square = frame.square_rgba8(8).expect("upright square");
    assert_eq!((square.width, square.height), (2, 2));
    assert_eq!(square.rgba, [5, 1, 6, 2].map(|x| [x, x, x, 255]).concat());
    assert!(frame.square_rgba8(0).is_none());
}

#[test]
fn a_bounded_camera_frame_has_the_same_colors_as_the_full_viewfinder() {
    let bytes = (0..16)
        .chain([128, 128, 142, 103, 99, 88, 86, 147])
        .collect();
    let frame = CameraFrame::new(4, 4, FrameFormat::Nv12, 0, 1, bytes).expect("NV12 frame");
    let full = frame.upright_rgba8();
    let small = frame.square_rgba8(2).expect("thumbnail");
    assert_eq!(small.rgba.len(), 16);
    for (pixel, index) in small.rgba.as_chunks::<4>().0.iter().zip([5, 7, 13, 15]) {
        assert_eq!(pixel, &full.rgba[index * 4..index * 4 + 4]);
    }
    let rgba = CameraFrame::new(4, 4, FrameFormat::Rgba8, 0, 1, full.rgba).expect("RGBA frame");
    assert_eq!(rgba.square_rgba8(2), Some(small));
}
