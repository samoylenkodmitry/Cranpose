use std::{cell::RefCell, rc::Rc};

use cranpose_core::remember;
use cranpose_ui::{Modifier, composable};

use crate::native_view::NativeViewHost;

/// An event from an embedded browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebViewEvent {
    /// A page finished loading. In browsers this reports the requested URL:
    /// cross-origin navigation and HTTP status are not exposed by iframe events.
    Loaded(String),
    /// Creating the view or requesting navigation failed.
    Failed(String),
    /// The embedded page posted a string message to the Cranpose host via
    /// `window.cranpose.postMessage(message)` (or `window.parent.postMessage` on Web).
    Message(String),
}

#[derive(Default)]
struct ControllerState {
    binding: Option<(NativeViewHost, u64)>,
    pending: Vec<String>,
}

/// Imperative handle for evaluating JavaScript inside a mounted [`WebViewWithController`].
///
/// Scripts submitted before the native view mounts are buffered in FIFO order
/// and delivered as soon as the view attaches. Calls after unmount are ignored.
#[derive(Clone, Default)]
pub struct WebViewController {
    inner: Rc<RefCell<ControllerState>>,
}

impl PartialEq for WebViewController {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }
}

impl WebViewController {
    /// Creates an unbound controller; pass it to [`WebViewWithController`] to bind it.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Evaluates a JavaScript snippet inside the embedded page.
    ///
    /// On Web (cross-origin `iframe`), the string is delivered via
    /// `iframe.contentWindow.postMessage(payload, "*")`.
    pub fn eval_js(&self, script: impl Into<String>) {
        let script = script.into();
        if script.is_empty() {
            return;
        }
        let binding = self.inner.borrow().binding.clone();
        if let Some((host, id)) = binding {
            if host.send_command(id, script) {
                return;
            }
            self.inner.borrow_mut().binding = None;
            return;
        }
        self.inner.borrow_mut().pending.push(script);
    }

    fn bind(&self, host: &NativeViewHost, id: u64) {
        let pending = {
            let mut state = self.inner.borrow_mut();
            state.binding = Some((host.clone(), id));
            std::mem::take(&mut state.pending)
        };
        for script in pending {
            if !host.send_command(id, script) {
                break;
            }
        }
    }
}

/// Remembers a [`WebViewController`] across recompositions.
#[composable]
pub fn rememberWebViewController() -> WebViewController {
    remember(WebViewController::new).with(Clone::clone)
}

/// Embeds a website inside the component's layout bounds.
///
/// Enable Cranpose's `webview` feature for application hosts, or register a
/// `WebViewFactory` when embedding a component in Android/UIKit. The URL loads
/// only when it changes; unrelated recompositions preserve the document.
/// Desktop uses the system WebView (WebKit, WebView2 or WebKitGTK), Android uses
/// WebView, iOS uses WKWebView, and browsers use an iframe. Browser sites must
/// permit framing. Linux requires WebKitGTK 4.1 and X11 or XWayland.
///
/// Native views appear above Cranpose drawing. Use axis-aligned bounds without
/// ancestor transforms or rounded clips, and remove the view before displaying
/// an overlapping Cranpose popup. See [`crate::native_view::NativeViewLayout`].
#[composable]
pub fn WebView(url: &str, modifier: Modifier, on_event: impl Fn(WebViewEvent) + 'static) {
    crate::native_view::mount_native_view_with_script(
        crate::native_view::current_host(),
        "web",
        url,
        "",
        modifier,
        move |event| dispatch_event(event, &on_event),
    );
}

/// Embeds a website with an optional initialization script and imperative
/// [`WebViewController`] for bidirectional JavaScript messaging.
///
/// On desktop, iOS, and Android, `window.cranpose.postMessage(payload)` is
/// injected automatically and delivers [`WebViewEvent::Message`], while
/// `init_script` executes before page scripts on document load. On Web,
/// messages posted from the embedded iframe via `window.parent.postMessage`
/// arrive as [`WebViewEvent::Message`].
#[composable]
pub fn WebViewWithController(
    url: &str,
    controller: &WebViewController,
    init_script: &str,
    modifier: Modifier,
    on_event: impl Fn(WebViewEvent) + 'static,
) {
    let host = crate::native_view::current_host();
    let id = crate::native_view::mount_native_view_with_script(
        host.clone(),
        "web",
        url,
        init_script,
        modifier,
        move |event| dispatch_event(event, &on_event),
    );
    controller.bind(&host, id);
}

fn dispatch_event(event: &str, on_event: &impl Fn(WebViewEvent)) {
    if let Some(url) = event.strip_prefix("loaded:") {
        on_event(WebViewEvent::Loaded(url.to_owned()));
    } else if let Some(message) = event.strip_prefix("message:") {
        on_event(WebViewEvent::Message(message.to_owned()));
    } else if let Some(message) = event.strip_prefix("error:") {
        on_event(WebViewEvent::Failed(message.to_owned()));
    }
}
