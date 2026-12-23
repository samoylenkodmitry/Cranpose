use cranpose_core::{ApplierHandle, MemoryApplier};

/// Runs `run` on a handle of `applier`, for a test that owns its applier.
pub(crate) fn hosted<R>(
    applier: &mut MemoryApplier,
    run: impl FnOnce(&ApplierHandle<MemoryApplier>) -> R,
) -> R {
    let handle = ApplierHandle::new(std::mem::take(applier));
    let result = run(&handle);
    *applier = handle
        .try_into_inner()
        .unwrap_or_else(|(_, err)| panic!("standalone applier disposal failed: {err}"));
    result
}
