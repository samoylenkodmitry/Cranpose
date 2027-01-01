use cranpose_services::{MediaRouteError, MediaRouteKind};

use super::{decode_route_result, decode_route_snapshot};

#[test]
fn decodes_android_media_router_snapshot_and_results() {
    let raw = "route-0\tlocal_speaker\t0\t0\tPhone Speaker\n\
               route-1\tcast\t1\t1\tLiving Room TV\n\
               route-2\texternal_display\t0\t1\tHDMI Monitor\n";
    let state = decode_route_snapshot(raw);
    assert!(state.picker_supported);
    assert_eq!(state.routes.len(), 3);
    let active = state.active.expect("active cast route");
    assert_eq!(active.id, "route-1");
    assert_eq!(active.name, "Living Room TV");
    assert_eq!(active.kind, MediaRouteKind::Cast);
    assert!(active.supports_video);
    assert_eq!(state.routes[2].kind, MediaRouteKind::ExternalDisplay);

    assert_eq!(decode_route_result(0, None), Ok(()));
    assert_eq!(
        decode_route_result(1, Some("route-9")),
        Err(MediaRouteError::NotFound("route-9".into()))
    );
    assert_eq!(
        decode_route_result(2, None),
        Err(MediaRouteError::Unsupported)
    );
    assert!(matches!(
        decode_route_result(3, None),
        Err(MediaRouteError::Failed(_))
    ));
}
