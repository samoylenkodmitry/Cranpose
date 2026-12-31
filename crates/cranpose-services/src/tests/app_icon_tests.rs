use std::sync::{Arc, Mutex};

use cranpose_core::State;

use super::{
    AppIconBackend, AppIconError, AppIconOutcome, AppIconState, active_app_icon, app_icon_state,
    app_icon_supported, available_app_icons, clear_platform_app_icon, observe_app_icon,
    publish_app_icon_state, rememberAppIconState, reset_app_icon, set_app_icon,
    set_platform_app_icon,
};
use crate::registry::test_service_guard;

struct StubAppIcon {
    supported: bool,
    available: Vec<String>,
    outcome: AppIconOutcome,
    active: Mutex<Option<String>>,
    requests: Mutex<Vec<Option<String>>>,
}

impl StubAppIcon {
    fn new(available: &[&str], outcome: AppIconOutcome) -> Self {
        Self {
            supported: true,
            available: available.iter().map(|s| (*s).to_owned()).collect(),
            outcome,
            active: Mutex::new(None),
            requests: Mutex::new(Vec::new()),
        }
    }
}

impl AppIconBackend for StubAppIcon {
    fn supports_app_icon(&self) -> bool {
        self.supported
    }

    fn active_icon(&self) -> Option<String> {
        self.active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn available_icons(&self) -> Vec<String> {
        self.available.clone()
    }

    fn set_icon(&self, icon: Option<&str>) -> Result<AppIconOutcome, AppIconError> {
        if let Some(name) = icon
            && !self.available.iter().any(|known| known == name)
        {
            return Err(AppIconError::UnknownIcon(name.to_owned()));
        }
        self.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(icon.map(str::to_owned));
        if self.outcome == AppIconOutcome::Applied {
            *self
                .active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = icon.map(str::to_owned);
        }
        Ok(self.outcome)
    }
}

#[test]
fn unsupported_when_no_platform_backend_is_registered() {
    let _guard = test_service_guard();
    clear_platform_app_icon();
    assert!(!app_icon_supported());
    assert_eq!(active_app_icon(), None);
    assert!(available_app_icons().is_empty());
    assert_eq!(
        set_app_icon(Some("Midnight")),
        Err(AppIconError::Unsupported)
    );
    assert_eq!(reset_app_icon(), Err(AppIconError::Unsupported));
}

#[test]
fn immediate_switch_and_reset_update_state_and_notify_observers() {
    let _guard = test_service_guard();
    let backend = Arc::new(StubAppIcon::new(
        &["Midnight", "Aurora"],
        AppIconOutcome::Applied,
    ));
    set_platform_app_icon(Arc::clone(&backend) as _);

    let seen = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
    let seen_sink = Arc::clone(&seen);
    let _obs = observe_app_icon(move |state| {
        seen_sink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(state.active);
    });

    assert!(app_icon_supported());
    assert_eq!(available_app_icons(), vec!["Midnight", "Aurora"]);
    assert_eq!(
        set_app_icon(Some("Unknown")),
        Err(AppIconError::UnknownIcon("Unknown".into()))
    );
    assert_eq!(set_app_icon(Some("Midnight")), Ok(AppIconOutcome::Applied));
    assert_eq!(active_app_icon().as_deref(), Some("Midnight"));
    assert_eq!(reset_app_icon(), Ok(AppIconOutcome::Applied));
    assert_eq!(active_app_icon(), None);

    let log = seen
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(log.as_slice(), &[Some("Midnight".into()), None]);
}

#[test]
fn pending_confirmation_updates_composable_state_when_os_publishes_completion() {
    let _guard = test_service_guard();
    let backend = Arc::new(StubAppIcon::new(
        &["Sunset"],
        AppIconOutcome::PendingConfirmation,
    ));
    set_platform_app_icon(Arc::clone(&backend) as _);

    let captured = std::rc::Rc::new(std::cell::RefCell::new(None::<State<AppIconState>>));
    let capture_slot = std::rc::Rc::clone(&captured);
    let composition = crate::run_test_composition(move || {
        let state = rememberAppIconState();
        *capture_slot.borrow_mut() = Some(state);
    });

    let state = (*captured.borrow()).expect("rememberAppIconState captured");
    assert_eq!(state.value().active, None);

    // PendingConfirmation leaves active icon unchanged until OS callback publishes completion.
    assert_eq!(
        set_app_icon(Some("Sunset")),
        Ok(AppIconOutcome::PendingConfirmation)
    );
    composition.runtime_handle().drain_ui();
    assert_eq!(state.value().active, None);

    publish_app_icon_state(Some("Sunset".into()));
    composition.runtime_handle().drain_ui();
    assert_eq!(state.value().active.as_deref(), Some("Sunset"));
    assert!(state.value().supported);
    assert_eq!(app_icon_state().active.as_deref(), Some("Sunset"));
}
