use winit::dpi::PhysicalSize;

use super::{TargetSize, plan_transition};
use crate::PlayerDisplayMode;

#[test]
fn pip_and_fullscreen_preserve_original_normal_window_size_until_restored() {
    let normal = PhysicalSize::new(1280, 720);

    let to_pip = plan_transition(
        PlayerDisplayMode::Normal,
        PlayerDisplayMode::PictureInPicture,
        normal,
        None,
    );
    assert!(!to_pip.fullscreen);
    assert!(to_pip.always_on_top);
    assert_eq!(to_pip.target_size, Some(TargetSize::PipLogical));
    assert_eq!(to_pip.saved_normal_size, Some(normal));

    // Switching straight from PiP to Fullscreen must NOT overwrite saved normal size with PiP's 400x240.
    let to_fs = plan_transition(
        PlayerDisplayMode::PictureInPicture,
        PlayerDisplayMode::Fullscreen,
        PhysicalSize::new(400, 240),
        to_pip.saved_normal_size,
    );
    assert!(to_fs.fullscreen);
    assert!(!to_fs.always_on_top);
    assert_eq!(to_fs.target_size, None);
    assert_eq!(to_fs.saved_normal_size, Some(normal));

    // Returning to Normal restores the original 1280x720 window size and clears always-on-top.
    let to_normal = plan_transition(
        PlayerDisplayMode::Fullscreen,
        PlayerDisplayMode::Normal,
        PhysicalSize::new(2560, 1440),
        to_fs.saved_normal_size,
    );
    assert!(!to_normal.fullscreen);
    assert!(!to_normal.always_on_top);
    assert_eq!(to_normal.target_size, Some(TargetSize::Physical(normal)));
    assert_eq!(to_normal.saved_normal_size, None);
}
