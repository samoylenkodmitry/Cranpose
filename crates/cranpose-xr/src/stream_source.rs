//! What a streamed scene gives the headset's backend.

use std::rc::Rc;

use cranpose::DecodedFrames;

use crate::{StreamStats, StreamedViews};

// Whether a streamed scene decodes both eyes in one frame or one eye per decoder.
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
