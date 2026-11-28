//! How the headset's compositor samples a surface's pictures onto the display's pixels.

/// How the headset's compositor samples the pictures of a
/// [`SpatialExternalSurface`](crate::SpatialExternalSurface) onto the display's pixels. Jetpack
/// XR's `SuperSamplingPattern`.
///
/// When a picture has more pixels than the display gives the surface, one sample for each display
/// pixel skips some of the picture's pixels: fine lines and small text flicker as the head moves.
/// Super sampling averages several samples for each display pixel. It steadies such detail and
/// softens it. On a Quest 3, lines two pixels wide of a picture shown at 0.4 display pixels to a
/// picture pixel kept 1 to 3 % of their contrast with `Pentagon` and 4 to 9 % with `None`. Super
/// sampling costs the compositor's GPU time for every display pixel that the surface covers.
///
/// An OpenXR runtime with `XR_FB_composition_layer_settings` takes `Pentagon` as its quality super
/// sampling: a filter of four samples with no change from frame to frame. On a runtime without
/// the extension, both patterns take one sample.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SuperSamplingPattern {
    /// Several samples for each display pixel. Jetpack XR's default.
    #[default]
    Pentagon,
    /// One sample for each display pixel.
    None,
}
