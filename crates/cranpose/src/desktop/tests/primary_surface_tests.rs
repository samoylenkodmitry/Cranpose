use super::{ResizeAction, ResizeReason, surface_resize_action};

#[test]
fn same_size_surface_resized_skips_redundant_reconfigure() {
    assert_eq!(
        surface_resize_action(Some((1280, 820)), (1280, 820), ResizeReason::SurfaceResized),
        ResizeAction::Ignore,
        "an initial X11 ConfigureNotify at the already-configured extent must not recreate the swapchain"
    );
}

#[test]
fn collapse_to_zero_and_restore_to_same_size_reconfigures_surface() {
    assert_eq!(
        surface_resize_action(Some((1280, 820)), (0, 0), ResizeReason::SurfaceResized),
        ResizeAction::Collapse
    );
    assert_eq!(
        surface_resize_action(None, (1280, 820), ResizeReason::SurfaceResized),
        ResizeAction::ReconfigureSurface,
        "restoring from a 0x0 minimize must reconfigure even when returning to the prior extent"
    );
}

#[test]
fn scale_factor_change_updates_viewport_without_swapchain_rebuild_at_same_extent() {
    assert_eq!(
        surface_resize_action(
            Some((1280, 820)),
            (1280, 820),
            ResizeReason::ScaleFactorChanged,
        ),
        ResizeAction::UpdateViewport,
        "a scale factor change with unchanged physical pixels still updates the logical viewport"
    );
    assert_eq!(
        surface_resize_action(
            Some((1280, 820)),
            (2560, 1640),
            ResizeReason::ScaleFactorChanged,
        ),
        ResizeAction::ReconfigureSurface,
        "a scale factor change with new physical pixels reconfigures the swapchain"
    );
}
