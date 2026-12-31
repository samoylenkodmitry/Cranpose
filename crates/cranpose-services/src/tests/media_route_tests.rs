use std::sync::{Arc, Mutex};

use crate::{
    MediaRoute, MediaRouteBackend, MediaRouteError, MediaRouteKind, MediaRouteState,
    clear_platform_media_route, media_route_picker_supported, media_route_state,
    observe_media_routes, publish_media_route_state, registry::test_service_guard,
    select_media_route, set_platform_media_route, show_media_route_picker,
};

struct StubMediaRoutes {
    routes: Mutex<Vec<MediaRoute>>,
    picker_opens: Mutex<u32>,
}

impl StubMediaRoutes {
    fn sample() -> Self {
        Self {
            routes: Mutex::new(vec![
                MediaRoute {
                    id: "local".into(),
                    name: "Built-in Speaker".into(),
                    kind: MediaRouteKind::LocalSpeaker,
                    active: true,
                    supports_video: false,
                },
                MediaRoute {
                    id: "living-room-tv".into(),
                    name: "Living Room Apple TV".into(),
                    kind: MediaRouteKind::AirPlay,
                    active: false,
                    supports_video: true,
                },
            ]),
            picker_opens: Mutex::new(0),
        }
    }
}

impl MediaRouteBackend for StubMediaRoutes {
    fn supports_route_picker(&self) -> bool {
        true
    }

    fn current_state(&self) -> MediaRouteState {
        let routes = self.routes.lock().unwrap().clone();
        let active = routes.iter().find(|r| r.active).cloned();
        MediaRouteState {
            active,
            routes,
            picker_supported: true,
        }
    }

    fn show_route_picker(&self) -> Result<(), MediaRouteError> {
        *self.picker_opens.lock().unwrap() += 1;
        Ok(())
    }

    fn select_route(&self, route_id: &str) -> Result<(), MediaRouteError> {
        let mut routes = self.routes.lock().unwrap();
        let found = routes.iter().any(|r| r.id == route_id);
        if found {
            for route in routes.iter_mut() {
                route.active = route.id == route_id;
            }
        }
        drop(routes);
        if found {
            Ok(())
        } else {
            Err(MediaRouteError::NotFound(route_id.to_owned()))
        }
    }
}

#[test]
fn without_backend_reports_empty_state_and_unsupported() {
    let _guard = test_service_guard();
    clear_platform_media_route();
    assert!(!media_route_picker_supported());
    assert_eq!(media_route_state(), MediaRouteState::default());
    assert_eq!(show_media_route_picker(), Err(MediaRouteError::Unsupported));
    assert_eq!(
        select_media_route("living-room-tv"),
        Err(MediaRouteError::Unsupported)
    );
}

#[test]
fn selecting_and_publishing_routes_notifies_observers() {
    let _guard = test_service_guard();
    let backend = Arc::new(StubMediaRoutes::sample());
    set_platform_media_route(Arc::clone(&backend) as _);

    assert!(media_route_picker_supported());
    let seen = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
    let seen_sink = Arc::clone(&seen);
    let _observer = observe_media_routes(move |state| {
        seen_sink
            .lock()
            .unwrap()
            .push(state.active.map(|route| route.id));
    });

    show_media_route_picker().expect("picker opens");
    assert_eq!(*backend.picker_opens.lock().unwrap(), 1);

    assert_eq!(
        select_media_route("missing"),
        Err(MediaRouteError::NotFound("missing".into()))
    );

    select_media_route("living-room-tv").expect("switch to AirPlay");
    let active = media_route_state().active.expect("active route");
    assert_eq!(active.id, "living-room-tv");
    assert!(active.kind.is_remote());
    assert!(active.supports_video);

    publish_media_route_state(MediaRouteState {
        active: None,
        routes: Vec::new(),
        picker_supported: true,
    });
    assert_eq!(
        *seen.lock().unwrap(),
        vec![Some("living-room-tv".into()), None]
    );
}
