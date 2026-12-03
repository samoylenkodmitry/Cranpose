fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Makepad loads libEGL via dlopen(RTLD_LOCAL), so MangoHud's EGL hook
    // (inject_egl.cpp) cannot resolve eglGetProcAddress via RTLD_NEXT and
    // returns NULL for eglGetPlatformDisplayEXT. Keeping libEGL in DT_NEEDED
    // places it in global symbol scope after LD_PRELOAD MangoHud.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-arg=-Wl,--no-as-needed");
        println!("cargo:rustc-link-arg=-lEGL");
        println!("cargo:rustc-link-arg=-Wl,--as-needed");
    }
}
