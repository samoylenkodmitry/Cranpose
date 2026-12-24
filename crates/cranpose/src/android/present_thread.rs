// Whether a device's frames present on a thread of their own: four cores or
// more leave a core for the present thread while the UI prepares the next
// frame. The CRANPOSE_PRESENT_THREAD diagnostic decides when it pins a mode.

use crate::present_thread_setting::PresentThreadSetting;

pub(crate) fn uses_present_thread(
    setting: Option<PresentThreadSetting>,
    available_cores: usize,
) -> bool {
    match setting {
        Some(PresentThreadSetting::Thread) => true,
        Some(PresentThreadSetting::Inline) => false,
        Some(PresentThreadSetting::Auto) | None => available_cores >= 4,
    }
}

// The rule on this device. The device loss drill loses the device within a
// frame of the present thread, so it runs with one on any device.
#[cfg(target_os = "android")]
pub(crate) fn presents_on_thread() -> bool {
    if crate::gpu_loss::LossDrill::asked() {
        return true;
    }
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    uses_present_thread(PresentThreadSetting::read(), cores)
}

#[cfg(test)]
#[path = "tests/present_thread_tests.rs"]
mod tests;
