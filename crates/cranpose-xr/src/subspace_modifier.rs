//! The size, place and turn of a spatial composable.

use crate::{
    MovePolicy, PointSource, Pose, ResizeLimits, ResizePolicy,
    dock::Dock,
    pose::turn_degrees,
    space::{PointerReach, Shape},
};

/// Meters in one dp. In a subspace one dp is a millimeter, so a panel of 800 by 500 dp is 80 by
/// 50 centimeters.
pub const METERS_PER_DP: f32 = 0.001;

/// The size of a panel that names none, in dp.
pub const DEFAULT_PANEL_SIZE: [f32; 2] = [800.0, 500.0];

/// The width, height and depth of a volume that names none, in dp: a cube of half a meter.
pub const DEFAULT_VOLUME_SIZE: [f32; 3] = [500.0, 500.0, 500.0];

/// The size, place and turn of a spatial composable, in dp. Jetpack XR's `SubspaceModifier`.
///
/// ```
/// use cranpose_xr::SubspaceModifier;
///
/// let modifier = SubspaceModifier::new()
///     .size(800.0, 500.0)
///     .offset(0.0, 100.0, 0.0);
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct SubspaceModifier {
    size: [Option<f32>; 2],
    depth: Option<f32>,
    // The place in meters
    offset: [f32; 3],
    orientation: [f32; 4],
    move_policy: Option<MovePolicy>,
    resize: Option<(ResizeLimits, ResizePolicy)>,
    point_source: Option<PointSource>,
    dock: Dock,
    layer_priority: i32,
    curve_radius: Option<f32>,
    pointer_reach: PointerReach,
}

impl Default for SubspaceModifier {
    fn default() -> Self {
        Self::new()
    }
}

impl SubspaceModifier {
    /// No size, offset or turn.
    pub const fn new() -> Self {
        Self {
            size: [None; 2],
            depth: None,
            offset: [0.0; 3],
            orientation: [0.0, 0.0, 0.0, 1.0],
            move_policy: None,
            resize: None,
            point_source: None,
            dock: Dock::Free,
            layer_priority: 0,
            curve_radius: None,
            pointer_reach: PointerReach::Interactive,
        }
    }

    /// Sets the width, in dp.
    pub const fn width(mut self, width: f32) -> Self {
        self.size[0] = Some(width);
        self
    }

    /// Sets the height, in dp.
    pub const fn height(mut self, height: f32) -> Self {
        self.size[1] = Some(height);
        self
    }

    /// Sets the width and the height, in dp.
    pub const fn size(self, width: f32, height: f32) -> Self {
        self.width(width).height(height)
    }

    /// Sets the depth, in dp: how far a [`SpatialVolume`](crate::SpatialVolume) reaches back from
    /// its front face. A panel is flat and ignores it. Jetpack XR's `SubspaceModifier.depth`.
    pub const fn depth(mut self, depth: f32) -> Self {
        self.depth = Some(depth);
        self
    }

    /// Moves the content by `x` to the right, `y` up and `z` toward the viewer, in dp.
    pub const fn offset(mut self, x: f32, y: f32, z: f32) -> Self {
        self.offset = [x * METERS_PER_DP, y * METERS_PER_DP, z * METERS_PER_DP];
        self
    }

    /// Turns the content by `pitch` about its horizontal axis, `yaw` about its vertical axis and
    /// `roll` about the axis toward the viewer, in degrees. A positive yaw turns its face to the
    /// right.
    pub fn rotate(mut self, pitch: f32, yaw: f32, roll: f32) -> Self {
        self.orientation = turn_degrees(pitch, yaw, roll);
        self
    }

    /// Places the content at `pose` in its subspace, in meters. It replaces the offset and the
    /// turn of this modifier. A [`SpatialMoveEvent`](crate::SpatialMoveEvent) reports poses in
    /// this frame, so an app that saves the pose of its content restores it with this method.
    pub const fn with_pose(mut self, pose: Pose) -> Self {
        self.offset = pose.position;
        self.orientation = pose.orientation;
        self
    }

    /// Lets the user carry the content with a controller. A handle under the content grabs it. The
    /// place that the user gives replaces the place of this modifier until the content leaves
    /// the composition. Jetpack XR's `movable`.
    pub fn movable(self) -> Self {
        self.movable_with(MovePolicy::default())
    }

    /// Lets the user carry the content as [`movable`](Self::movable) does, and applies `policy`
    /// to the move: a callback that receives the pose of each step, and who sets the content's
    /// pose. Jetpack XR's `movable` with a `movePolicy`.
    pub fn movable_with(mut self, policy: MovePolicy) -> Self {
        self.move_policy = Some(policy);
        self
    }

    // What the content does when the user carries it, or `None` for content that stays.
    pub(crate) fn move_policy(&self) -> Option<&MovePolicy> {
        self.move_policy.as_ref()
    }

    /// Lets the user resize the content with a controller. A handle at the content's bottom right
    /// corner grabs it. The content's center stays where it is, and `policy` receives each size
    /// that the user gives. The app owns the size: the callback sets the state that feeds
    /// [`size`](Self::size). Jetpack XR's `resizable` with its default limits.
    ///
    /// Jetpack XR's `enabled` has no counterpart: an app that does not want the handle leaves the
    /// modifier out. Only a headset shows it.
    pub fn resizable(self, policy: ResizePolicy) -> Self {
        self.resizable_with(ResizeLimits::new(), policy)
    }

    /// Lets the user resize the content as [`resizable`](Self::resizable) does, within `limits`:
    /// a smallest and a largest size, and whether the proportions stay. Jetpack XR's `resizable`
    /// with its `minimumSize`, `maximumSize` and `maintainAspectRatio`.
    pub fn resizable_with(mut self, limits: ResizeLimits, policy: ResizePolicy) -> Self {
        self.resize = Some((limits, policy));
        self
    }

    // The limits and the callback of a resize that the user makes, or `None` for content whose
    // size stays.
    pub(crate) fn resize(&self) -> Option<(ResizeLimits, &ResizePolicy)> {
        self.resize
            .as_ref()
            .map(|(limits, policy)| (*limits, policy))
    }

    /// Makes the content a source of `source`. The sound comes from the pose of the content, which
    /// is the center of a panel or a volume. It follows the content when the user carries it. A
    /// sound that stands at no content is a [`SpatialPointSource`](crate::SpatialPointSource).
    ///
    /// Jetpack XR plays a sound at an entity. `SpatialSoundPool.play` takes the entity that the
    /// sound comes from. Jetpack XR has no modifier for it.
    pub const fn point_source(mut self, source: PointSource) -> Self {
        self.point_source = Some(source);
        self
    }

    /// Sets how strongly a [`SpatialPanel`](crate::SpatialPanel) holds a layer of the headset's
    /// compositor of its own. The default is 0.
    ///
    /// A runtime takes a limited number of layers in a frame: a Quest 3 takes 16. When a frame
    /// has more, the projection layer of the 3D content draws the pictures of the lowest rank, so
    /// every panel still shows. The text of those panels shows softer. The handles go there
    /// first. Then a panel of a lower priority goes there before a panel of a higher one. Among
    /// panels of one priority, a panel that a hand points at keeps its layer before one that no
    /// hand points at. Then a nearer panel keeps its layer before a farther one. A surface keeps
    /// its layers before every panel, because only the compositor shows what its producer writes.
    /// So this modifier does nothing to a surface or a volume.
    ///
    /// Jetpack XR has no counterpart: Android XR gives each panel a layer of its own.
    pub const fn layer_priority(mut self, priority: i32) -> Self {
        self.layer_priority = priority;
        self
    }

    /// Bends a panel or a surface onto a cylinder of `radius` dp around the viewer.
    ///
    /// A dp is a millimeter, so a radius of 1500 centers the cylinder 1.5 m in front of the
    /// panel's center along its front normal, and the panel's width is arc length along the
    /// cylinder. A radius that is not positive or not finite leaves the panel flat. A runtime
    /// without cylinder layers shows the panel flat. Outside a headset the modifier has no effect.
    ///
    /// Inside a [`SpatialCurvedRow`](crate::SpatialCurvedRow), this modifier sets the panel's own
    /// cylinder radius while keeping its placement along the row. Jetpack XR has no per-panel
    /// curve modifier.
    pub const fn curved(mut self, radius: f32) -> Self {
        self.curve_radius = Some(radius);
        self
    }

    /// Lets controller rays and direct fingertip touches pass straight through this spatial
    /// composable to whatever stands behind it.
    ///
    /// The composable still draws normally in the headset's compositor, so a cursor ring, HUD
    /// indicator, or decorative overlay placed in front of an interactive surface does not block
    /// hover or clicks on the surface behind it. Outside a headset this modifier has no effect.
    /// Jetpack XR has no counterpart.
    pub const fn pointer_passthrough(mut self) -> Self {
        self.pointer_reach = PointerReach::Passthrough;
        self
    }

    // Whether controller rays and direct touches interact with or pass through this content.
    pub(crate) const fn pointer_reach(&self) -> PointerReach {
        self.pointer_reach
    }

    // The shape this modifier asks for, or `None` when it leaves the shape to its parent.
    pub(crate) fn curve_shape(&self) -> Option<Shape> {
        self.curve_radius.map(Shape::from_radius_dp)
    }

    // How strongly the content holds a layer of its own.
    pub(crate) const fn priority(&self) -> i32 {
        self.layer_priority
    }

    // The sound that the content is a source of, if the modifier made it one.
    pub(crate) const fn attached_point_source(&self) -> Option<PointSource> {
        self.point_source
    }

    #[cfg_attr(
        not(any(test, headset)),
        expect(dead_code, reason = "the keyboard of a headset calls it")
    )]
    // Makes the content stand below the panel of the focused text field, as the keyboard does. The
    // modifier's offset and turn do not place it.
    pub(crate) const fn below_field(mut self) -> Self {
        self.dock = Dock::BelowField;
        self
    }

    // Where the content stands in relation to the panel of the focused text field.
    pub(crate) const fn dock(&self) -> Dock {
        self.dock
    }

    /// The size in dp, with `fallback` for what the modifier leaves out.
    pub fn size_or(&self, fallback: [f32; 2]) -> [f32; 2] {
        [
            self.size[0].unwrap_or(fallback[0]),
            self.size[1].unwrap_or(fallback[1]),
        ]
    }

    /// The width, height and depth in dp, with `fallback` for what the modifier leaves out.
    pub fn size_3d_or(&self, fallback: [f32; 3]) -> [f32; 3] {
        let [width, height] = self.size_or([fallback[0], fallback[1]]);
        [width, height, self.depth.unwrap_or(fallback[2])]
    }

    // The width, height and depth that the modifier sets, in dp, and `None` for a side it leaves
    // out.
    #[cfg(feature = "gltf")]
    pub(crate) fn size_limits(&self) -> [Option<f32>; 3] {
        [self.size[0], self.size[1], self.depth]
    }

    /// The pose this modifier gives in its parent's frame, in meters.
    pub fn pose(&self) -> Pose {
        Pose {
            position: self.offset,
            orientation: self.orientation,
        }
    }
}
