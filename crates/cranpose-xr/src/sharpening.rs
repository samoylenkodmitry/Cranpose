//! Whether the headset's compositor sharpens a surface's pictures.

/// Whether the headset's compositor sharpens the pictures of a
/// [`SpatialExternalSurface`](crate::SpatialExternalSurface) as it samples them onto the display's
/// pixels. Jetpack XR has no such API: it leaves the choice to the system.
///
/// Sharpening raises the contrast of edges, which counters the blur of a picture that the display
/// shows larger than its own pixels. An OpenXR runtime with `XR_FB_composition_layer_settings` takes
/// `Normal` and `Quality` as its normal and quality sharpening. Meta's runtime makes `Normal` a
/// filter of three taps and `Quality` its single pass of super resolution. On a Quest 3, `Normal`
/// kept more contrast in small text of a picture of 1920 pixels on about 2250 display pixels, and
/// that text changed more from frame to frame as the head moved. A picture with more pixels than
/// the display gives the surface showed the same with and without either sharpening. Both cost the
/// compositor 0.2 to 0.6 ms of GPU time for a surface of 1500 to 2250 display pixels across. A
/// surface may ask for sharpening and super sampling (see
/// [`SuperSamplingPattern`](crate::SuperSamplingPattern)) at once. On a runtime without the
/// extension, every choice shows the picture as `None` does.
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
