use std::sync::{Mutex, MutexGuard, PoisonError};

use cranpose_platform_android::SurfaceBorder;

// The activity tells the border on its own thread before it tells of the
// surface, so the loop finds here the border of the surface it handles.
static BORDER: Mutex<SurfaceBorder> = Mutex::new(SurfaceBorder::Exact { left: 0, top: 0 });

fn border() -> MutexGuard<'static, SurfaceBorder> {
    BORDER.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn set(told: SurfaceBorder) {
    *border() = told;
}

pub(super) fn offset_px(app: &android_activity::AndroidApp) -> (f64, f64) {
    app.native_window().map_or((0.0, 0.0), |window| {
        border().offset_px(window.width(), window.height())
    })
}
