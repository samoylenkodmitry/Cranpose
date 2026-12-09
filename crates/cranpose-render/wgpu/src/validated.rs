//! What a native device makes under an error scope, with the validation error
//! it reported.

// What `create` made on `device`, or the validation error wgpu reported for
// it; `Err(None)` when the device has not reported yet. A native device
// reports the error as it creates, so the scope's result is ready when popped.
pub(crate) fn validated<T>(
    device: &wgpu::Device,
    create: impl FnOnce() -> T,
) -> Result<T, Option<wgpu::Error>> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let made = create();
    let mut popped = std::pin::pin!(scope.pop());
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    match popped.as_mut().poll(&mut context) {
        std::task::Poll::Ready(None) => Ok(made),
        std::task::Poll::Ready(Some(error)) => Err(Some(error)),
        std::task::Poll::Pending => Err(None),
    }
}
