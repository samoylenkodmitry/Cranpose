//! Live placement of an external surface updated outside composition.

use crate::{
    Pose,
    space::{PanelKind, PanelSlot, Space},
};

// Fields updated on an existing surface slot in a single space borrow, and remembered on the entry
// so later recompositions keep the frame-loop values.
#[derive(Clone, Copy, Default)]
pub(crate) struct SurfaceUpdate {
    pub(crate) pose: Option<Pose>,
    pub(crate) size: Option<[f32; 2]>,
    pub(crate) source_rect: Option<Option<[f32; 4]>>,
}

impl SurfaceUpdate {
    pub(crate) fn merge(&mut self, other: Self) {
        if other.pose.is_some() {
            self.pose = other.pose;
        }
        if other.size.is_some() {
            self.size = other.size;
        }
        if other.source_rect.is_some() {
            self.source_rect = other.source_rect;
        }
    }

    pub(crate) fn apply_source_rect(&self, kind: &mut PanelKind) {
        if let (PanelKind::Surface(picture), Some(rect)) = (kind, self.source_rect) {
            picture.source_rect = rect;
        }
    }

    pub(crate) fn apply(
        &self,
        slot: &mut PanelSlot,
        origin: Pose,
        carried: &mut Option<Pose>,
        follow_local: Option<&mut Pose>,
    ) {
        self.apply_source_rect(&mut slot.kind);
        if let Some(size) = self.size {
            slot.atlas = [slot.atlas[0], slot.atlas[1], size[0], size[1]];
            slot.room = size;
        }
        if let Some(pose) = self.pose {
            if let Some(local) = follow_local {
                *local = pose;
            }
            *carried = None;
            slot.pose = origin.then(&pose);
        }
    }
}

/// Handle that moves, resizes and crops a [`SpatialExternalSurface`](crate::SpatialExternalSurface)
/// or [`SpatialExternalSurfaceView`](crate::SpatialExternalSurfaceView) and reads its subspace's
/// live origin from a frame effect without recomposing or redrawing content panels.
///
/// Obtain one from [`SpatialExternalSurfaceScope::placement`](crate::SpatialExternalSurfaceScope::placement)
/// or [`SpatialExternalSurfaceViewScope::placement`](crate::SpatialExternalSurfaceViewScope::placement).
/// Changes apply on the current headset frame, hold across later recompositions, and become no-ops
/// once the composable leaves the composition. Jetpack XR has no counterpart.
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

    /// Returns the live origin in the room's frame of the subspace that holds this surface, or
    /// `None` once the surface has left the composition or while its following subspace has no
    /// place.
    pub fn subspace_origin(&self) -> Option<Pose> {
        self.space.surface_subspace_origin(self.id)
    }

    /// Sets the surface's pose in its subspace, its width and height in dp, and its normalized
    /// crop rectangle `[u0, v0, u1, v1]` in `[0.0, 1.0]` in one update without recomposing.
    ///
    /// Setting the pose ends any saved or active user carry. Changing the size updates the layer's
    /// display size and pointer hit area without resizing the swapchain declared on first
    /// composition, so `source_rect` still maps to that declared swapchain size.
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

    /// Sets the surface's pose in its subspace without recomposing, ending any saved or active
    /// user carry. The set pose holds across later recompositions.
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
    ///
    /// This updates the layer's display size and pointer hit area and holds across later
    /// recompositions, but does not resize the swapchain declared on first composition, so
    /// `source_rect` still maps to that declared swapchain size.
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
    /// for the whole picture, without recomposing. The set crop holds across later recompositions.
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
