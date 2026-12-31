use std::rc::Rc;

use cranpose_services::{
    ExternalBrowser, UriHandler, UriHandlerError, set_platform_uri_handler, validate_browser_id,
    validate_external_uri, validate_web_uri,
};
use jni::{
    jni_sig, jni_str,
    objects::{JObject, JString, JValue},
};

use super::{
    external_browsers_wire::{decode_browser_list, decode_open_result},
    jni::{CachedClass, call_cranpose_class},
};

static EXTERNAL_BROWSERS_CLASS: CachedClass =
    CachedClass::new("dev/cranpose/android/CranposeExternalBrowsers");

struct AndroidUriHandler {
    app: android_activity::AndroidApp,
}

impl AndroidUriHandler {
    fn open_with_package(&self, uri: &str, package: Option<&str>) -> Result<(), UriHandlerError> {
        let code = call_cranpose_class(
            &self.app,
            &EXTERNAL_BROWSERS_CLASS,
            |env, activity, class| {
                let j_uri = env.new_string(uri)?;
                let j_pkg: JObject<'_> = match package {
                    Some(pkg) => env.new_string(pkg)?.into(),
                    None => JObject::null(),
                };
                env.call_static_method(
                    class,
                    jni_str!("cranposeOpenUri"),
                    jni_sig!("(Landroid/app/Activity;Ljava/lang/String;Ljava/lang/String;)I"),
                    &[
                        JValue::Object(activity),
                        JValue::Object(&j_uri),
                        JValue::Object(&j_pkg),
                    ],
                )
                .and_then(jni::JValueOwned::i)
            },
        );
        match code {
            Ok(status) => decode_open_result(status, package),
            Err(error) => Err(UriHandlerError::OpenFailed(error)),
        }
    }
}

impl UriHandler for AndroidUriHandler {
    fn open_uri(&self, uri: &str) -> Result<(), UriHandlerError> {
        validate_external_uri(uri)?;
        self.open_with_package(uri, None)
    }

    fn available_browsers(&self) -> Vec<ExternalBrowser> {
        let raw = call_cranpose_class(
            &self.app,
            &EXTERNAL_BROWSERS_CLASS,
            |env, activity, class| {
                let value = env
                    .call_static_method(
                        class,
                        jni_str!("cranposeListExternalBrowsers"),
                        jni_sig!("(Landroid/app/Activity;)Ljava/lang/String;"),
                        &[JValue::Object(activity)],
                    )?
                    .l()?;
                if value.is_null() {
                    return Ok(String::new());
                }
                JString::cast_local(env, value)?.try_to_string(env)
            },
        );
        raw.map_or_else(|_| Vec::new(), |text| decode_browser_list(&text))
    }

    fn open_uri_in_browser(&self, uri: &str, browser_id: &str) -> Result<(), UriHandlerError> {
        validate_web_uri(uri)?;
        let id = validate_browser_id(browser_id)?;
        self.open_with_package(uri, Some(id))
    }
}

pub(crate) fn register(app: android_activity::AndroidApp) {
    set_platform_uri_handler(Rc::new(AndroidUriHandler { app }));
}
