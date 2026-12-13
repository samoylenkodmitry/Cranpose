#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_vendor = "apple"),
    not(target_os = "windows"),
    not(target_os = "android"),
    not(target_os = "zkvm")
))]
mod pass;
#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_vendor = "apple"),
    not(target_os = "windows"),
    not(target_os = "android"),
    not(target_os = "zkvm")
))]
mod rects;
mod spec;
#[cfg(not(all(
    not(target_arch = "wasm32"),
    not(target_vendor = "apple"),
    not(target_os = "windows"),
    not(target_os = "android"),
    not(target_os = "zkvm")
)))]
mod stub;

#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_vendor = "apple"),
    not(target_os = "windows"),
    not(target_os = "android"),
    not(target_os = "zkvm")
))]
pub(crate) use pass::AnvFastClear;
pub(crate) use spec::PreClearPass;
#[cfg(not(all(
    not(target_arch = "wasm32"),
    not(target_vendor = "apple"),
    not(target_os = "windows"),
    not(target_os = "android"),
    not(target_os = "zkvm")
)))]
pub(crate) use stub::AnvFastClear;
