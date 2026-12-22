//! What no WebGL 2 device has.
//!
//! [`Device`](super::Device) asks these constants before it looks at its own
//! features. A check for one of them then fails while the build runs, and the
//! code behind the check does not reach the page.

use wgt::{DownlevelFlags, Features};

const FEATURES: Features = Features::TIMESTAMP_QUERY
    .union(Features::TIMESTAMP_QUERY_INSIDE_ENCODERS)
    .union(Features::TIMESTAMP_QUERY_INSIDE_PASSES)
    .union(Features::PIPELINE_STATISTICS_QUERY)
    .union(Features::MULTI_DRAW_INDIRECT_COUNT)
    .union(Features::EXTERNAL_TEXTURE)
    .union(Features::EXPERIMENTAL_MESH_SHADER);

const DOWNLEVEL_FLAGS: DownlevelFlags =
    DownlevelFlags::COMPUTE_SHADERS.union(DownlevelFlags::INDIRECT_EXECUTION);

#[inline(always)]
pub(super) fn any_feature(features: Features) -> bool {
    FEATURES.intersects(features)
}

#[inline(always)]
pub(super) fn any_downlevel_flag(flags: DownlevelFlags) -> bool {
    DOWNLEVEL_FLAGS.intersects(flags)
}

/// Takes them from what an adapter reports, so that an adapter and its devices
/// agree.
pub(crate) fn take_from(adapter: &mut hal::DynExposedAdapter) {
    adapter.features.remove(FEATURES);
    adapter.capabilities.downlevel.flags.remove(DOWNLEVEL_FLAGS);
}
