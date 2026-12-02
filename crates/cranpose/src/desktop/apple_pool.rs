// Drains Objective-C autoreleased objects created during `body` on macOS so
// Metal drawables, command encoders and AppKit temporaries release at the end
// of each frame instead of waiting for the outer run loop.
#[cfg(target_os = "macos")]
pub(crate) fn drain_after<R>(body: impl FnOnce() -> R) -> R {
    objc2::rc::autoreleasepool(|_| body())
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn drain_after<R>(body: impl FnOnce() -> R) -> R {
    body()
}
