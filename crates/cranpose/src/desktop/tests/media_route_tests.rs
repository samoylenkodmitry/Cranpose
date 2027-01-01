use cranpose_services::{MediaRouteKind, Screen, ScreenId};

use super::{RoutePickerSupport, build_desktop_routes};

#[test]
fn enumerates_local_and_attached_external_displays() {
    let screens = [
        Screen {
            id: ScreenId::new(1),
            x: 0.0,
            y: 0.0,
            width: 1512.0,
            height: 982.0,
            scale: 2.0,
        },
        Screen {
            id: ScreenId::new(42),
            x: 1512.0,
            y: 0.0,
            width: 3840.0,
            height: 2160.0,
            scale: 2.0,
        },
    ];
    let state = build_desktop_routes(&screens, Some("display-42"), RoutePickerSupport::Available);
    assert!(state.picker_supported);
    assert_eq!(state.routes.len(), 2);
    let active = state.active.expect("external display active");
    assert_eq!(active.id, "display-42");
    assert_eq!(active.kind, MediaRouteKind::ExternalDisplay);
    assert!(active.supports_video);
    assert!(active.name.contains("3840×2160"));
}
