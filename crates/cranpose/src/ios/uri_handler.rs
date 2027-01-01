#![expect(unsafe_code, reason = "Objective-C messages to UIKit")]

use std::rc::Rc;

use cranpose_services::{
    ExternalBrowser, UriHandler, UriHandlerError, set_platform_uri_handler, validate_browser_id,
    validate_external_uri, validate_web_uri,
};
use objc2::{MainThreadMarker, rc::Retained, runtime::AnyObject};
use objc2_foundation::{NSDictionary, NSString, NSURL};
use objc2_ui_kit::UIApplication;

struct IosBrowserSpec {
    id: &'static str,
    display_name: &'static str,
    probe_url: &'static str,
}

const IOS_ALTERNATE_BROWSERS: [IosBrowserSpec; 5] = [
    IosBrowserSpec {
        id: "chrome",
        display_name: "Google Chrome",
        probe_url: "googlechromes://",
    },
    IosBrowserSpec {
        id: "firefox",
        display_name: "Firefox",
        probe_url: "firefox://open-url?url=https://example.com",
    },
    IosBrowserSpec {
        id: "brave",
        display_name: "Brave",
        probe_url: "brave://open-url?url=https://example.com",
    },
    IosBrowserSpec {
        id: "edge",
        display_name: "Microsoft Edge",
        probe_url: "microsoft-edge-https://example.com",
    },
    IosBrowserSpec {
        id: "opera",
        display_name: "Opera",
        probe_url: "opera-https://example.com",
    },
];

fn percent_encode_url(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 16);
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn strip_scheme_prefix<'a>(uri: &'a str, scheme: &str) -> Option<&'a str> {
    let prefix_len = scheme.len();
    uri.get(..prefix_len)
        .filter(|prefix| prefix.eq_ignore_ascii_case(scheme))
        .map(|_| &uri[prefix_len..])
}

fn rewrite_ios_browser_url(uri: &str, browser_id: &str) -> Result<String, UriHandlerError> {
    match browser_id {
        "safari" => Ok(uri.to_owned()),
        "chrome" => {
            if let Some(rest) = strip_scheme_prefix(uri, "https://") {
                Ok(format!("googlechromes://{rest}"))
            } else if let Some(rest) = strip_scheme_prefix(uri, "http://") {
                Ok(format!("googlechrome://{rest}"))
            } else {
                Err(UriHandlerError::UnsupportedScheme(uri.to_owned()))
            }
        }
        "firefox" => Ok(format!(
            "firefox://open-url?url={}",
            percent_encode_url(uri)
        )),
        "brave" => Ok(format!("brave://open-url?url={}", percent_encode_url(uri))),
        "edge" => {
            if let Some(rest) = strip_scheme_prefix(uri, "https://") {
                Ok(format!("microsoft-edge-https://{rest}"))
            } else if let Some(rest) = strip_scheme_prefix(uri, "http://") {
                Ok(format!("microsoft-edge-http://{rest}"))
            } else {
                Err(UriHandlerError::UnsupportedScheme(uri.to_owned()))
            }
        }
        "opera" => {
            if let Some(rest) = strip_scheme_prefix(uri, "https://") {
                Ok(format!("opera-https://{rest}"))
            } else if let Some(rest) = strip_scheme_prefix(uri, "http://") {
                Ok(format!("opera-http://{rest}"))
            } else {
                Err(UriHandlerError::UnsupportedScheme(uri.to_owned()))
            }
        }
        other => Err(UriHandlerError::UnknownBrowser(other.to_owned())),
    }
}

pub(crate) fn open_settings(url: fn() -> &'static NSString) {
    let open = move || {
        if let Err(error) = open_nsurl(url()) {
            log::warn!("application settings unavailable: {error}");
        }
    };
    if MainThreadMarker::new().is_some() {
        open();
    } else {
        dispatch2::DispatchQueue::main().exec_async(open);
    }
}

fn open_nsurl(uri: &NSString) -> Result<(), UriHandlerError> {
    let Some(mtm) = MainThreadMarker::new() else {
        return Err(UriHandlerError::OpenFailed(
            "opening a URL must run on the main thread".into(),
        ));
    };
    let url = NSURL::URLWithString(uri)
        .ok_or_else(|| UriHandlerError::OpenFailed(format!("invalid URL: {uri}")))?;

    let app = UIApplication::sharedApplication(mtm);
    let options: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::new();
    // SAFETY: opening a URL with empty options and no completion handler on
    // the main thread; UIKit chooses the destination.
    unsafe { app.openURL_options_completionHandler(&url, &options, None) };
    Ok(())
}

pub(crate) fn register() {
    set_platform_uri_handler(Rc::new(IosUriHandler));
}

struct IosUriHandler;

impl UriHandler for IosUriHandler {
    fn open_uri(&self, uri: &str) -> Result<(), UriHandlerError> {
        validate_external_uri(uri)?;
        open_nsurl(&NSString::from_str(uri))
    }

    fn available_browsers(&self) -> Vec<ExternalBrowser> {
        let mut out = vec![ExternalBrowser {
            id: "safari".into(),
            display_name: "Safari".into(),
            is_default: true,
        }];
        let Some(mtm) = MainThreadMarker::new() else {
            return out;
        };
        let app = UIApplication::sharedApplication(mtm);
        for spec in &IOS_ALTERNATE_BROWSERS {
            let probe = NSString::from_str(spec.probe_url);
            let Some(url) = NSURL::URLWithString(&probe) else {
                continue;
            };
            if app.canOpenURL(&url) {
                out.push(ExternalBrowser {
                    id: spec.id.to_owned(),
                    display_name: spec.display_name.to_owned(),
                    is_default: false,
                });
            }
        }
        out
    }

    fn open_uri_in_browser(&self, uri: &str, browser_id: &str) -> Result<(), UriHandlerError> {
        validate_web_uri(uri)?;
        let id = validate_browser_id(browser_id)?;
        let rewritten = rewrite_ios_browser_url(uri, id)?;
        open_nsurl(&NSString::from_str(&rewritten))
    }
}
