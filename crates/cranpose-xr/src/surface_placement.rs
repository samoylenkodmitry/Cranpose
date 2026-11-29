//! Live placement of an external surface updated outside composition.

use crate::{Pose, space::Space};

// Fields updated on an existing surface slot in a single space borrow.
#[derive(Default)]
pub(crate) struct SurfaceUpdate {
    pub(crate) pose: Option<Pose>,
    pub(crate) size: Option<[f32; 2]>,
    pub(crate) source_rect: Option<Option<[f32; 4]>>,
}

/// Handle that moves, resizes and crops a [`SpatialExternalSurface`](crate::SpatialExternalSurface)
/// or [`SpatialExternalSurfaceView`](crate::SpatialExternalSurfaceView) from a frame effect
/// without recomposing or redrawing content panels.
///
/// Obtain one from [`SpatialExternalSurfaceScope::placement`](crate::SpatialExternalSurfaceScope::placement)
/// or [`SpatialExternalSurfaceViewScope::placement`](crate::SpatialExternalSurfaceViewScope::placement).
/// Changes apply on the current headset frame and become no-ops once the composable leaves the
/// composition. Jetpack XR has no counterpart.
#[derive(Clone)]
pub struct SurfacePlacement {
    space: Space,
    id: u64,
}

impl PartialEq for SurfacePlacement {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.space == other.space
    }
}

impl SurfacePlacement {
    pub(crate) fn new(space: Space, id: u64) -> Self {
        Self { space, id }
    }

    /// Sets the surface's pose in its subspace, its width and height in dp, and its normalized
    /// crop rectangle `[u0, v0, u1, v1]` in `[0.0, 1.0]` in one update without recomposing.
    pub fn set(&self, pose: Pose, size_dp: [f32; 2], source_rect: Option<[f32; 4]>) {
        self.space.update_surface(
            self.id,
            SurfaceUpdate {
                pose: Some(pose),
                size: Some(size_dp),
                source_rect: Some(source_rect),
            },
        );
    }

    /// Sets the surface's pose in its subspace without recomposing.
    pub fn set_pose(&self, pose: Pose) {
        self.space.update_surface(
            self.id,
            SurfaceUpdate {
                pose: Some(pose),
                ..SurfaceUpdate::default()
            },
        );
    }

    /// Sets the surface's width and height in dp without recomposing.
    pub fn set_size(&self, width_dp: f32, height_dp: f32) {
        self.space.update_surface(
            self.id,
            SurfaceUpdate {
                size: Some([width_dp, height_dp]),
                ..SurfaceUpdate::default()
            },
        );
    }

    /// Sets the surface's normalized crop rectangle `[u0, v0, u1, v1]` in `[0.0, 1.0]`, or `None`
    /// for the whole picture, without recomposing.
    pub fn set_source_rect(&self, source_rect: Option<[f32; 4]>) {
        self.space.update_surface(
            self.id,
            SurfaceUpdate {
                source_rect: Some(source_rect),
                ..SurfaceUpdate::default()
            },
        );
    }
}
