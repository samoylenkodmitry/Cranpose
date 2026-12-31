use std::cell::RefCell;

use cranpose_core::CompositionLocalProvider;

use super::*;
use crate::run_test_composition;

struct TestUriHandler;

impl UriHandler for TestUriHandler {
    fn open_uri(&self, _uri: &str) -> Result<(), UriHandlerError> {
        Ok(())
    }
}

#[test]
fn default_uri_handler_can_be_created() {
    let handler = default_uri_handler();
    assert_eq!(Rc::strong_count(&handler), 1);
}

#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(feature = "uri-native")
))]
#[test]
fn default_uri_handler_reports_disabled_native_uri_feature() {
    let error = default_uri_handler()
        .open_uri("https://example.com")
        .expect_err("native URI opening should be feature-gated");

    assert!(matches!(
        error,
        UriHandlerError::UnsupportedFeature {
            feature: "uri-native",
            ..
        }
    ));
}

#[test]
fn local_uri_handler_can_be_overridden() {
    let local = local_uri_handler();
    let default_handler = default_uri_handler();
    let custom_handler: UriHandlerRef = Rc::new(TestUriHandler);
    let captured = Rc::new(RefCell::new(None));

    {
        let captured = Rc::clone(&captured);
        let custom_handler = Rc::clone(&custom_handler);
        let local_for_provider = local.clone();
        let local_for_read = local.clone();
        run_test_composition(move || {
            let captured = Rc::clone(&captured);
            let custom_handler = Rc::clone(&custom_handler);
            let local_for_read = local_for_read.clone();
            CompositionLocalProvider(
                vec![local_for_provider.provides(custom_handler)],
                move || {
                    let current = local_for_read.current();
                    *captured.borrow_mut() = Some(current);
                },
            );
        });
    }

    let current = Rc::clone(captured.borrow().as_ref().expect("handler captured"));
    assert!(Rc::ptr_eq(&current, &custom_handler));
    assert!(!Rc::ptr_eq(&current, &default_handler));
}

#[test]
fn provide_uri_handler_sets_current_handler() {
    let local = local_uri_handler();
    let captured = Rc::new(RefCell::new(None));

    {
        let captured = Rc::clone(&captured);
        let local = local.clone();
        run_test_composition(move || {
            let captured = Rc::clone(&captured);
            let local = local.clone();
            ProvideUriHandler(move || {
                let current = local.current();
                *captured.borrow_mut() = Some(current);
            });
        });
    }

    assert!(captured.borrow().is_some());
}

#[test]
fn disallowed_uri_schemes_are_rejected() {
    clear_platform_uri_handler();
    for bad in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "cmd://calc",
        "ftp://example.com/file",
        "https://example.com/\r\nInjected",
        "https://",
        "not a uri",
    ] {
        assert!(
            matches!(
                default_uri_handler().open_uri(bad),
                Err(UriHandlerError::UnsupportedScheme(_))
            ),
            "expected UnsupportedScheme for {bad:?}"
        );
    }

    for good in [
        "https://example.com/path?q=1",
        "http://localhost:8080/demo",
        "mailto:user@example.com",
    ] {
        validate_external_uri(good).unwrap_or_else(|err| panic!("{good} failed: {err}"));
    }
}

struct MultiBrowserHandler {
    opened: RefCell<Vec<(String, String)>>,
}

impl UriHandler for MultiBrowserHandler {
    fn open_uri(&self, uri: &str) -> Result<(), UriHandlerError> {
        validate_external_uri(uri)?;
        self.opened
            .borrow_mut()
            .push(("default".to_owned(), uri.to_owned()));
        Ok(())
    }

    fn available_browsers(&self) -> Vec<ExternalBrowser> {
        vec![
            ExternalBrowser {
                id: "com.apple.Safari".into(),
                display_name: "Safari".into(),
                is_default: true,
            },
            ExternalBrowser {
                id: "org.mozilla.firefox".into(),
                display_name: "Firefox".into(),
                is_default: false,
            },
        ]
    }

    fn open_uri_in_browser(&self, uri: &str, browser_id: &str) -> Result<(), UriHandlerError> {
        validate_web_uri(uri)?;
        let id = validate_browser_id(browser_id)?;
        if !self.available_browsers().iter().any(|b| b.id == id) {
            return Err(UriHandlerError::UnknownBrowser(id.to_owned()));
        }
        self.opened
            .borrow_mut()
            .push((id.to_owned(), uri.to_owned()));
        Ok(())
    }
}

#[test]
fn external_browser_discovery_and_launch_validate_inputs_and_delegate() {
    clear_platform_uri_handler();
    assert!(available_external_browsers().is_empty());
    assert!(matches!(
        open_uri_in_browser("https://example.com", "firefox"),
        Err(UriHandlerError::UnsupportedPlatform(_))
    ));
    assert!(matches!(
        open_uri_in_browser("mailto:user@example.com", "firefox"),
        Err(UriHandlerError::UnsupportedScheme(_))
    ));
    assert!(matches!(
        open_uri_in_browser("https://example.com", "   "),
        Err(UriHandlerError::UnknownBrowser(_))
    ));

    let handler = Rc::new(MultiBrowserHandler {
        opened: RefCell::new(Vec::new()),
    });
    set_platform_uri_handler(Rc::clone(&handler) as _);

    let browsers = available_external_browsers();
    assert_eq!(browsers.len(), 2);
    assert_eq!(browsers[1].display_name, "Firefox");

    open_uri_in_browser("https://cranpose.dev/docs", "org.mozilla.firefox")
        .expect("open in firefox");
    assert_eq!(
        *handler.opened.borrow(),
        vec![(
            "org.mozilla.firefox".to_owned(),
            "https://cranpose.dev/docs".to_owned()
        )]
    );
    assert!(matches!(
        open_uri_in_browser("https://cranpose.dev/docs", "missing.browser"),
        Err(UriHandlerError::UnknownBrowser(_))
    ));

    clear_platform_uri_handler();
}
