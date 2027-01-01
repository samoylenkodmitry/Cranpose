#![deny(missing_docs)]
//! Shared runtime and native-language bindings for embedding Cranpose in native views.
#![doc = include_str!("../README.md")]

mod content;
mod session;
mod worker;

use content::NativeContext;
pub use content::{NativeContent, NativeView, SendToHost};
pub use cranpose::{
    WebView, WebViewController, WebViewEvent, WebViewWithController, rememberWebViewController,
};
pub use session::{
    FrameListener, NativeError, NativeEvent, NativeFrame, NativeSession, NativeSlot, TouchPhase,
};

uniffi::setup_scaffolding!();
