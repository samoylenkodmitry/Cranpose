//! How the headset's compositor samples a surface's pictures onto the display's pixels.

/// How the headset's compositor samples the pictures of a
/// [`SpatialExternalSurface`](crate::SpatialExternalSurface) onto the display's pixels. Jetpack
/// XR's `SuperSamplingPattern`.
///
/// A picture with more pixels than the display gives the surface loses lines one pixel wide when
/// the compositor takes one sample for each display pixel: small text runs together and flickers
/// as the head moves. Super sampling takes several samples for each display pixel. It costs the
/// compositor's GPU time for every display pixel that the surface covers.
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
