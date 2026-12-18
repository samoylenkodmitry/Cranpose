#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_vendor = "apple"),
    not(target_os = "windows"),
    not(target_os = "android"),
    not(target_os = "zkvm")
))]
#[path = "anv_fast_clear/pass.rs"]
mod imp;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
#[path = "anv_fast_clear/web_pass.rs"]
mod imp;
#[cfg(not(any(
    all(target_arch = "wasm32", target_os = "unknown"),
    all(
        not(target_arch = "wasm32"),
        not(target_vendor = "apple"),
        not(target_os = "windows"),
        not(target_os = "android"),
        not(target_os = "zkvm")
    )
)))]
#[path = "anv_fast_clear/stub.rs"]
mod imp;
#[cfg(any(
    all(target_arch = "wasm32", target_os = "unknown"),
    all(
        not(target_arch = "wasm32"),
        not(target_vendor = "apple"),
        not(target_os = "windows"),
        not(target_os = "android"),
        not(target_os = "zkvm")
    )
))]
mod rects;
mod spec;
#[cfg(any(test, all(target_arch = "wasm32", target_os = "unknown")))]
mod web_detect;

pub(crate) use imp::AnvFastClear;
pub(crate) use spec::PreClearPass;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub(crate) use web_detect::adapter_has_anv_fast_clear_bug;
