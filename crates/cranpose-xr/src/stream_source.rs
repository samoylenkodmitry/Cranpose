//! What a streamed scene gives the headset's backend.

use std::rc::Rc;

use cranpose::{DecodedFrames, ExternalSurface};

use crate::{CompressedFrames, StreamStats, StreamedViews};

// Whether a streamed scene decodes into `AHardwareBuffer` frames or straight into OpenXR Android
// surface swapchains (`XR_KHR_android_surface_swapchain`) with zero GPU copy pass.
#[cfg_attr(
    all(target_arch = "wasm32", not(test)),
    expect(
        dead_code,
        reason = "a web page has no decoder, so no flat scene reads it"
    )
)]
pub(crate) enum StreamFrames {
    // One decoder outputs a single frame holding both eyes.
    Combined(DecodedFrames),
    // Two decoders output `[left, right]` eye frames tagged with matching metadata.
    Stereo([DecodedFrames; 2]),
    // GPU-compressed 11-bit Khronos `EAC-NV12` frames holding both eyes side by side.
    Compressed(
        #[cfg_attr(
            not(all(headset, target_os = "android")),
            expect(
                dead_code,
                reason = "only Android OpenXR uploads compressed EAC-NV12 frames"
            )
        )]
        CompressedFrames,
    ),
    // One decoder renders straight into a single OpenXR Android surface swapchain holding both eyes.
    Direct {
        #[cfg_attr(
            not(all(headset, target_os = "android")),
            expect(
                dead_code,
                reason = "only Android OpenXR creates direct surface swapchains"
            )
        )]
        size: (u32, u32),
        #[cfg_attr(
            not(all(headset, target_os = "android")),
            expect(
                dead_code,
                reason = "only Android OpenXR creates direct surface swapchains"
            )
        )]
        on_surface: Rc<dyn Fn(ExternalSurface)>,
        #[cfg_attr(
            not(all(headset, target_os = "android")),
            expect(
                dead_code,
                reason = "only Android OpenXR creates direct surface swapchains"
            )
        )]
        frames: Option<DecodedFrames>,
    },
    // Two decoders render straight into `[left, right]` OpenXR Android surface swapchains.
    DirectStereo {
        #[cfg_attr(
            not(all(headset, target_os = "android")),
            expect(
                dead_code,
                reason = "only Android OpenXR creates direct surface swapchains"
            )
        )]
        eye_size: (u32, u32),
        #[cfg_attr(
            not(all(headset, target_os = "android")),
            expect(
                dead_code,
                reason = "only Android OpenXR creates direct surface swapchains"
            )
        )]
        on_surfaces: Rc<dyn Fn([ExternalSurface; 2])>,
        #[cfg_attr(
            not(all(headset, target_os = "android")),
            expect(
                dead_code,
                reason = "only Android OpenXR creates direct surface swapchains"
            )
        )]
        frames: Option<[DecodedFrames; 2]>,
    },
}

// The frames of a scene and the function that says each frame's views.
#[cfg_attr(
    all(target_arch = "wasm32", not(test)),
    expect(
        dead_code,
        reason = "a web page has no decoder, so no flat scene reads it"
    )
)]
pub(crate) struct StreamSource {
    pub(crate) frames: StreamFrames,
    pub(crate) views: Rc<dyn Fn(u64) -> StreamedViews>,
    pub(crate) stats: StreamStats,
}
