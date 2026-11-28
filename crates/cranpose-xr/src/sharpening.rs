//! Whether the headset's compositor sharpens a surface's pictures.

/// Whether the headset's compositor sharpens the pictures of a
/// [`SpatialExternalSurface`](crate::SpatialExternalSurface) as it samples them onto the display's
/// pixels. Jetpack XR has no such API: it leaves the choice to the system.
///
/// Sharpening raises the contrast of edges, which counters the blur of a picture that the display
/// shows larger than its own pixels. An OpenXR runtime with `XR_FB_composition_layer_settings` takes
/// `Normal` and `Quality` as its normal and quality sharpening. Meta's runtime makes `Normal` a
/// filter of three taps and `Quality` its single pass of super resolution. Both cost the
/// compositor's GPU time for every display pixel that the surface covers. A surface may ask for
/// sharpening and super sampling (see [`SuperSamplingPattern`](crate::SuperSamplingPattern)) at
/// once. On a runtime without the extension, every choice shows the picture as `None` does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Sharpening {
    /// The compositor's plain sampling.
    #[default]
    None,
    /// The compositor's cheaper sharpening.
    Normal,
    /// The compositor's better and costlier sharpening.
    Quality,
}
