use std::sync::{Arc, Mutex};

use crate::{
    HomeShortcutBackend, HomeShortcutError, HomeShortcutOutcome, HomeShortcutRequest,
    clear_platform_home_shortcut, home_shortcut_supported, pin_home_shortcut,
    registry::test_service_guard, set_platform_home_shortcut,
};

struct StubHomeShortcut {
    supported: bool,
    outcome: HomeShortcutOutcome,
    received: Mutex<Vec<HomeShortcutRequest>>,
}

impl HomeShortcutBackend for StubHomeShortcut {
    fn supports_home_shortcut(&self) -> bool {
        self.supported
    }

    fn pin_shortcut(
        &self,
        request: &HomeShortcutRequest,
    ) -> Result<HomeShortcutOutcome, HomeShortcutError> {
        self.received.lock().unwrap().push(request.clone());
        Ok(self.outcome)
    }
}

#[test]
fn without_backend_reports_unsupported() {
    let _guard = test_service_guard();
    clear_platform_home_shortcut();
    assert!(!home_shortcut_supported());
    assert_eq!(
        pin_home_shortcut(HomeShortcutRequest::new(
            "bot_wallet",
            "Wallet",
            "https://t.me/wallet/start"
        )),
        Err(HomeShortcutError::Unsupported)
    );
}

#[test]
fn rejects_invalid_fields_and_unsafe_uri_schemes_before_calling_backend() {
    let _guard = test_service_guard();
    let backend = Arc::new(StubHomeShortcut {
        supported: true,
        outcome: HomeShortcutOutcome::Pinned,
        received: Mutex::new(Vec::new()),
    });
    set_platform_home_shortcut(Arc::clone(&backend) as _);

    assert!(matches!(
        pin_home_shortcut(HomeShortcutRequest::new("", "App", "https://example.org")),
        Err(HomeShortcutError::InvalidRequest(_))
    ));
    assert!(matches!(
        pin_home_shortcut(HomeShortcutRequest::new("id", "   ", "https://example.org")),
        Err(HomeShortcutError::InvalidRequest(_))
    ));
    assert!(matches!(
        pin_home_shortcut(HomeShortcutRequest::new("id", "App", "javascript:alert(1)")),
        Err(HomeShortcutError::InvalidRequest(_))
    ));
    assert!(matches!(
        pin_home_shortcut(HomeShortcutRequest::new("id", "App", "file:///etc/passwd")),
        Err(HomeShortcutError::InvalidRequest(_))
    ));
    assert!(matches!(
        pin_home_shortcut(HomeShortcutRequest::new(
            "id",
            "App",
            "https://example.org/a\nb"
        )),
        Err(HomeShortcutError::InvalidRequest(_))
    ));
    assert!(backend.received.lock().unwrap().is_empty());
}

#[test]
fn normalizes_and_forwards_valid_web_and_deeplink_shortcuts() {
    let _guard = test_service_guard();
    let backend = Arc::new(StubHomeShortcut {
        supported: true,
        outcome: HomeShortcutOutcome::PendingConfirmation,
        received: Mutex::new(Vec::new()),
    });
    set_platform_home_shortcut(Arc::clone(&backend) as _);
    assert!(home_shortcut_supported());

    let png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let outcome = pin_home_shortcut(
        HomeShortcutRequest::new(" mini-app ", " Mini App ", " tg://resolve?domain=demo ")
            .with_icon_png(png.clone()),
    )
    .expect("valid request succeeds");
    assert_eq!(outcome, HomeShortcutOutcome::PendingConfirmation);

    let received = backend.received.lock().unwrap();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].id, "mini-app");
    assert_eq!(received[0].label, "Mini App");
    assert_eq!(received[0].uri, "tg://resolve?domain=demo");
    assert_eq!(received[0].icon_png.as_deref(), Some(png.as_slice()));
}
