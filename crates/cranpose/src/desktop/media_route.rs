//! Desktop media output routing: enumerates attached external screens via
//! `cranpose_services::screens()` and opens macOS Sound/AirPlay output settings
//! when requested.

use std::sync::{Arc, Mutex};

use cranpose_services::{
    MediaRoute, MediaRouteBackend, MediaRouteError, MediaRouteKind, MediaRouteState, Screen,
    screens, set_platform_media_route,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RoutePickerSupport {
    Available,
    Unavailable,
}

pub(crate) fn build_desktop_routes(
    attached: &[Screen],
    selected_id: Option<&str>,
    picker: RoutePickerSupport,
) -> MediaRouteState {
    let mut routes = vec![MediaRoute {
        id: "desktop-local".into(),
        name: "This Computer".into(),
        kind: MediaRouteKind::LocalSpeaker,
        active: false,
        supports_video: true,
    }];
    for (idx, screen) in attached.iter().skip(1).enumerate() {
        routes.push(MediaRoute {
            id: format!("display-{}", screen.id.get()),
            name: format!(
                "External Display {} ({:.0}×{:.0})",
                idx + 1,
                screen.width.max(0.0).round(),
                screen.height.max(0.0).round(),
            ),
            kind: MediaRouteKind::ExternalDisplay,
            active: false,
            supports_video: true,
        });
    }
    let matched = selected_id.filter(|id| routes.iter().any(|route| route.id == *id));
    let active_id = matched.unwrap_or("desktop-local");
    for route in &mut routes {
        route.active = route.id == active_id;
    }
    let active = routes.iter().find(|route| route.active).cloned();
    MediaRouteState {
        active,
        routes,
        picker_supported: picker == RoutePickerSupport::Available,
    }
}

struct DesktopMediaRoute {
    selected: Mutex<Option<String>>,
}

impl MediaRouteBackend for DesktopMediaRoute {
    fn supports_route_picker(&self) -> bool {
        cfg!(target_os = "macos")
    }

    fn current_state(&self) -> MediaRouteState {
        let selected = self.selected.lock().ok().and_then(|guard| guard.clone());
        let picker = if self.supports_route_picker() {
            RoutePickerSupport::Available
        } else {
            RoutePickerSupport::Unavailable
        };
        build_desktop_routes(&screens(), selected.as_deref(), picker)
    }

    fn show_route_picker(&self) -> Result<(), MediaRouteError> {
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("/usr/bin/open")
                .arg("x-apple.systempreferences:com.apple.Sound-Settings.extension")
                .spawn()
                .map_err(|err| MediaRouteError::Failed(err.to_string()))?;
            Ok(())
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(MediaRouteError::Unsupported)
        }
    }

    fn select_route(&self, route_id: &str) -> Result<(), MediaRouteError> {
        let state = self.current_state();
        if !state.routes.iter().any(|route| route.id == route_id) {
            return Err(MediaRouteError::NotFound(route_id.to_owned()));
        }
        if let Ok(mut guard) = self.selected.lock() {
            *guard = Some(route_id.to_owned());
        }
        Ok(())
    }
}

pub(crate) fn register() {
    set_platform_media_route(Arc::new(DesktopMediaRoute {
        selected: Mutex::new(None),
    }));
}

#[cfg(test)]
#[path = "tests/media_route_tests.rs"]
mod tests;
