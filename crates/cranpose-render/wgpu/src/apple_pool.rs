// Drains Objective-C autoreleased objects created during `body` on Apple
// hosts so Metal drawables, command encoders and descriptors release at the
// end of each frame or worker job instead of living until an outer run loop
// or thread exit.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) fn drain_after<R>(body: impl FnOnce() -> R) -> R {
    objc2::rc::autoreleasepool(|_| body())
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
pub(crate) fn drain_after<R>(body: impl FnOnce() -> R) -> R {
    body()
}
