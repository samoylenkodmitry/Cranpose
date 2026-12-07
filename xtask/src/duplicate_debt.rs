#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DuplicateDebt {
    pub(crate) family: &'static str,
    pub(crate) reason: &'static str,
}

pub(crate) const WORKSPACE_DUPLICATE_DEBT: &[DuplicateDebt] = &[
    DuplicateDebt {
        family: "hashbrown",
        reason: "gpu-allocator 0.28.0 (latest, and on upstream main) holds ^0.16 for wgpu-hal 30 while wgpu, AccessKit and indexmap are on ^0.17",
    },
    DuplicateDebt {
        family: "jni-sys",
        reason: "ndk 0.9.0 and ndk-sys 0.6.0 (latest) pin jni-sys ^0.3 while jni 0.22 is on ^0.4",
    },
    DuplicateDebt {
        family: "miniz_oxide",
        reason: "flate2 1.1.11 moved to ^0.9 while png 0.18.1 (latest) is still on ^0.8",
    },
    DuplicateDebt {
        family: "objc2",
        reason: "accesskit_macos 0.27 holds objc2 0.5 while winit-appkit 0.31.0-beta.4 is on 0.6 (AccessKit/accesskit#616)",
    },
    DuplicateDebt {
        family: "objc2-app-kit",
        reason: "follows the objc2 split via accesskit_macos 0.27",
    },
    DuplicateDebt {
        family: "objc2-foundation",
        reason: "follows the objc2 split via accesskit_macos 0.27",
    },
    DuplicateDebt {
        family: "syn",
        reason: "serde_derive, thiserror-impl 2, bytemuck_derive, wasm-bindgen-macro and async-recursion use syn 3 while jni-macros, num_enum_derive and zerocopy-derive use syn 2",
    },
    DuplicateDebt {
        family: "thiserror",
        reason: "ndk 0.9.0 (latest) pins thiserror ^1 while the workspace is on 2",
    },
    DuplicateDebt {
        family: "thiserror-impl",
        reason: "follows the thiserror split via ndk 0.9.0",
    },
    DuplicateDebt {
        family: "rustc-hash",
        reason: "fluent-bundle 0.16.0 and type-map 0.5.1 require rustc-hash 2.x (Askama 0.16 in UniFFI's all-features graph also requires 2.x), while cranpose-wgpu-core 30.0.24, naga 30.0.2, and naga-types 30.0.2 require 1.1.x; unifying these incompatible major-version constraints would require changing upstream dependencies",
    },
    DuplicateDebt {
        family: "x11rb",
        reason: "arboard 3.7.0 (latest) holds x11rb ^0.13 while winit-x11 0.31.0-beta.4 is on ^0.14",
    },
    DuplicateDebt {
        family: "x11rb-protocol",
        reason: "follows the x11rb split via arboard 3.7.0",
    },
    DuplicateDebt {
        family: "env_filter",
        reason: "android_logger 0.15.1 (latest) pins env_filter ^0.1 while env_logger 0.11 is past 1.0; since #2246 cranpose-xr turns on cranpose/android for its Android target, so the split is in the default graph too",
    },
    DuplicateDebt {
        family: "libloading",
        reason: "openxr 0.23, which #2246 brought with cranpose-xr, needs libloading ^0.9 and x11rb 0.14 follows it, while ash 0.38, khronos-egl 6, dlib 0.5 and the wgpu-hal fork stay on ^0.8",
    },
    DuplicateDebt {
        family: "mach2",
        reason: "cpal 0.18.2 (latest) holds mach2 ^0.6 while cranpose's Apple process_info is on 0.8",
    },
    DuplicateDebt {
        family: "quick-xml",
        reason: "wayland-scanner 0.31.11 (latest), a build-time proc macro of winit's Wayland backend, holds quick-xml ^0.41 while xtask is on 0.42",
    },
    DuplicateDebt {
        family: "system-deps",
        reason: "soup3-sys 0.9.0 (latest), under Wry's WebKitGTK, holds system-deps ^7 while the gtk-rs 0.19/0.22 sys crates are on 9; build scripts only",
    },
    DuplicateDebt {
        family: "windows-sys",
        reason: "cranpose, cranpose-xr, anstyle-query 1.1.6, anstyle-wincon 3.0.12 and dirs-sys 0.5.0 are on windows-sys 0.101 while winit-win32 0.31.0-beta.4, tokio, mio, socket2, arboard and gpu-allocator 0.28.0 (latest) are on 0.61; global-hotkey 0.11.0 under cranpose's global-shortcuts feature adds 0.59",
    },
    DuplicateDebt {
        family: "parking_lot",
        reason: "the wgpu fork holds parking_lot ^0.12, as upstream wgpu 31.0.1 (latest) does through wgpu-sync (gfx-rs/wgpu#11247), while cranpose-services, cranpose-audio and cranpose-media are on 0.13",
    },
    DuplicateDebt {
        family: "parking_lot_core",
        reason: "follows the parking_lot 0.12/0.13 split",
    },
    DuplicateDebt {
        family: "lock_api",
        reason: "follows the parking_lot 0.12/0.13 split",
    },
    DuplicateDebt {
        family: "windows-link",
        reason: "follows the windows-sys 0.61/0.101 split",
    },
];

pub(crate) const ALL_FEATURES_EXTRA_DUPLICATE_DEBT: &[DuplicateDebt] = &[DuplicateDebt {
    family: "target-lexicon",
    reason: "uniffi_parse_rs 0.33.0 (latest), in UniFFI's all-features graph, is on target-lexicon 0.13 while cfg-expr 0.17.2 under system-deps 7 and 9 holds 0.12",
}];
