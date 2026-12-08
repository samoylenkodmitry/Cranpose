use cranpose_ui::composable;

#[composable]
pub(crate) fn run_requested_test_screen() -> bool {
    match cranpose::launch_args().string("test_screen") {
        Some("accessibility_robot") => {
            super::accessibility_robot::AccessibilityRobotScreen();
            true
        }
        #[cfg(all(feature = "ios", target_os = "ios"))]
        Some("gpu_recovery_robot") => {
            super::gpu_recovery_robot::GpuRecoveryRobotScreen();
            true
        }
        _ => false,
    }
}
