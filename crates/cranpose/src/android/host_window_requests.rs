use std::time::Instant;

use cranpose_ui::{Point, Size};

use super::{
    activity_window_layout::{self, ActivityWindowLayout},
    jni::{clear_pending_android_jni_exception, with_android_activity_env},
    overlay_window,
};
use crate::{android_host_window, app_launcher::AndroidOverlayWindowOptions};

#[derive(Clone, Copy)]
pub(super) struct PendingHostWindowSizeRequest {
    pub(super) state: Option<android_host_window::AndroidHostWindowState>,
    pub(super) requested: Size,
    pub(super) requested_at: Instant,
}

fn dispatch_android_surface_size_request(
    app: &android_activity::AndroidApp,
    requested: Size,
    position: Point,
    density: f32,
    overlay_options: Option<AndroidOverlayWindowOptions>,
) -> Result<(), String> {
    let requested =
        android_host_window::validate_logical_size(requested).map_err(|error| error.to_string())?;
    if overlay_options.is_some() {
        return overlay_window::update_android_overlay_window_bounds(
            app, position, requested, density,
        );
    }

    let (width_px, height_px) =
        android_host_window::logical_to_physical_window_size(requested, density);
    activity_window_layout::set(app, ActivityWindowLayout::Exact(width_px, height_px))
}

// Asks for the size that the app starts with. Only a window that shares the
// display takes one.
pub(super) fn request_initial_host_window_size(
    app: &android_activity::AndroidApp,
    requested: Option<Size>,
    density: f32,
    pending_confirmation: &mut Option<PendingHostWindowSizeRequest>,
) {
    let Some(requested) = requested else {
        return;
    };
    let (width, height) = (requested.width, requested.height);
    if !android_activity_in_multi_window_mode(app) {
        log::info!(
            "Ignoring initial window size {width:.1}x{height:.1} dp: fullscreen Android activities keep the display-sized edge-to-edge surface; size requests apply in multi-window/freeform modes"
        );
        return;
    }
    match dispatch_android_surface_size_request(app, requested, Point::ZERO, density, None) {
        Ok(()) => {
            *pending_confirmation = Some(PendingHostWindowSizeRequest {
                state: None,
                requested,
                requested_at: Instant::now(),
            });
            log::info!("Requested initial Android host-window size {width:.1}x{height:.1} dp");
        }
        Err(error) => log::warn!("Initial Android host-window size request failed: {error}"),
    }
}

fn android_activity_in_multi_window_mode(app: &android_activity::AndroidApp) -> bool {
    use jni::{jni_sig, jni_str};

    with_android_activity_env(app, |env, activity| {
        env.call_method(
            &activity,
            jni_str!("isInMultiWindowMode"),
            jni_sig!("()Z"),
            &[],
        )
        .and_then(jni::JValueOwned::z)
        .map_err(|error| {
            clear_pending_android_jni_exception(env);
            format!("failed to query Android multi-window mode: {error}")
        })
    })
    .unwrap_or_else(|error| {
        log::warn!("{error}");
        false
    })
}

pub(super) fn dispatch_registered_android_surface_size_request(
    app: &android_activity::AndroidApp,
    host_window_registry: &android_host_window::AndroidHostWindowRegistry,
    density: f32,
    overlay_options: Option<AndroidOverlayWindowOptions>,
    last_dispatched: &mut Option<(android_host_window::AndroidHostWindowState, u64, u64)>,
    pending_confirmation: &mut Option<PendingHostWindowSizeRequest>,
) {
    let Some(request) =
        android_host_window::latest_android_host_window_request(host_window_registry)
    else {
        if overlay_options.is_none() && last_dispatched.take().is_some() {
            *pending_confirmation = None;
            if let Err(message) = activity_window_layout::set(app, ActivityWindowLayout::System) {
                log::warn!("Failed to restore Android window layout: {message}");
            }
        }
        return;
    };
    let dispatch_key = (
        request.state,
        request.size_revision,
        if overlay_options.is_some() {
            request.position_revision
        } else {
            0
        },
    );
    if *last_dispatched == Some(dispatch_key) {
        return;
    }

    let position = overlay_options
        .filter(|_| request.position_revision == 0)
        .map_or(request.position, |options| {
            Point::new(options.x as f32, options.y as f32)
        });
    request.state.mark_pending(request.size);
    match dispatch_android_surface_size_request(
        app,
        request.size,
        position,
        density,
        overlay_options,
    ) {
        Ok(()) => {
            *last_dispatched = Some(dispatch_key);
            *pending_confirmation = Some(PendingHostWindowSizeRequest {
                state: Some(request.state),
                requested: request.size,
                requested_at: Instant::now(),
            });
            let target = if overlay_options.is_some() {
                "Android overlay surface"
            } else {
                "Android host-window"
            };
            if overlay_options.is_some() {
                log::info!(
                    "Requested {target} bounds {:.1}x{:.1} dp at {:.1},{:.1} dp",
                    request.size.width,
                    request.size.height,
                    position.x,
                    position.y
                );
            } else {
                log::info!(
                    "Requested {target} size {:.1}x{:.1} dp",
                    request.size.width,
                    request.size.height
                );
            }
        }
        Err(message) => {
            *last_dispatched = Some(dispatch_key);
            request.state.mark_dispatch_failed(request.size, message);
        }
    }
}

pub(super) fn confirm_android_host_window_request(
    pending_confirmation: &mut Option<PendingHostWindowSizeRequest>,
    actual_size: Size,
) {
    let Some(pending) = *pending_confirmation else {
        return;
    };

    if android_host_window::sizes_match(pending.requested, actual_size) {
        if let Some(state) = pending.state {
            state.mark_applied(pending.requested, actual_size);
        }
        *pending_confirmation = None;
        return;
    }

    if pending.requested_at.elapsed() >= android_host_window::HOST_WINDOW_CONFIRMATION_TIMEOUT {
        if let Some(state) = pending.state {
            state.mark_unsupported(pending.requested, actual_size);
        }
        log::info!(
            "Android surface size request {:.1}x{:.1} dp was not honored; actual is {:.1}x{:.1} dp",
            pending.requested.width,
            pending.requested.height,
            actual_size.width,
            actual_size.height
        );
        *pending_confirmation = None;
    }
}
