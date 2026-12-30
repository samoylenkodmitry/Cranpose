//! The browser's geographic position through `navigator.geolocation`.
//!
//! Browsers prompt for geolocation permission lazily on the first
//! `getCurrentPosition` or `watchPosition` call, and only inside a secure
//! context (`https://` or `localhost`).

use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use wasm_bindgen::{JsCast, JsValue, closure::Closure};

use crate::location::{
    LocationAccuracy, LocationError, LocationFix, LocationPermission, LocationProvider,
    LocationProviderRef, LocationReading, LocationStatus, publish_location,
    publish_location_permission,
};

const NOT_ASKED: u8 = 0;
const GRANTED: u8 = 1;
const DENIED: u8 = 2;

static PERMISSION: AtomicU8 = AtomicU8::new(NOT_ASKED);

pub(crate) struct Watcher {
    watch_id: f64,
    _on_success: Closure<dyn FnMut(JsValue)>,
    _on_error: Closure<dyn FnMut(JsValue)>,
}

pub(crate) fn provider() -> Option<LocationProviderRef> {
    geolocation()?;
    Some(Arc::new(WebLocation))
}

fn geolocation() -> Option<JsValue> {
    let nav = super::navigator()?;
    let geo = js_sys::Reflect::get(&nav, &JsValue::from_str("geolocation")).ok()?;
    (!geo.is_undefined() && !geo.is_null()).then_some(geo)
}

fn js_f64(target: &JsValue, key: &str) -> Option<f64> {
    js_sys::Reflect::get(target, &JsValue::from_str(key))
        .ok()
        .and_then(|v| v.as_f64())
        .filter(|v| v.is_finite())
}

fn parse_position(pos: &JsValue) -> Option<LocationFix> {
    let coords = js_sys::Reflect::get(pos, &JsValue::from_str("coords")).ok()?;
    let latitude = js_f64(&coords, "latitude")?;
    let longitude = js_f64(&coords, "longitude")?;
    let fix = LocationFix {
        latitude,
        longitude,
        horizontal_accuracy_m: js_f64(&coords, "accuracy").map(|v| v as f32),
        altitude_m: js_f64(&coords, "altitude"),
        heading_deg: js_f64(&coords, "heading").map(|v| v as f32),
        speed_mps: js_f64(&coords, "speed").map(|v| v as f32),
        timestamp_ms: js_f64(pos, "timestamp")
            .filter(|&v| v >= 0.0)
            .map_or_else(crate::clock::unix_time_ms, |v| v as u64),
    };
    fix.is_valid().then_some(fix)
}

fn make_options(accuracy: LocationAccuracy) -> js_sys::Object {
    let opts = js_sys::Object::new();
    let _ = js_sys::Reflect::set(
        &opts,
        &JsValue::from_str("enableHighAccuracy"),
        &JsValue::from_bool(accuracy == LocationAccuracy::Fine),
    );
    let _ = js_sys::Reflect::set(
        &opts,
        &JsValue::from_str("maximumAge"),
        &JsValue::from_f64(if accuracy == LocationAccuracy::Fine {
            5_000.0
        } else {
            30_000.0
        }),
    );
    opts
}

fn handle_error(err: &JsValue) {
    // GeolocationPositionError.PERMISSION_DENIED == 1
    if js_f64(err, "code").is_some_and(|code| code as i32 == 1) {
        PERMISSION.store(DENIED, Ordering::Release);
        publish_location_permission(false);
    }
}

struct WebLocation;

impl LocationProvider for WebLocation {
    fn available(&self) -> bool {
        geolocation().is_some()
    }

    fn permission(&self) -> LocationPermission {
        match PERMISSION.load(Ordering::Acquire) {
            GRANTED => LocationPermission::Granted,
            DENIED => LocationPermission::Denied,
            _ => LocationPermission::NotAsked,
        }
    }

    fn request_permission(&self) {
        let Some(geo) = geolocation() else {
            return;
        };
        let Ok(func) = js_sys::Reflect::get(&geo, &JsValue::from_str("getCurrentPosition"))
            .and_then(JsCast::dyn_into::<js_sys::Function>)
        else {
            return;
        };
        let on_success = Closure::once_into_js(move |pos: JsValue| {
            PERMISSION.store(GRANTED, Ordering::Release);
            publish_location_permission(true);
            if let Some(fix) = parse_position(&pos) {
                publish_location(LocationReading {
                    status: LocationStatus::Live,
                    fix: Some(fix),
                });
            }
        });
        let on_error = Closure::once_into_js(move |err: JsValue| {
            handle_error(&err);
        });
        let opts = make_options(LocationAccuracy::Coarse);
        let _ = func.call3(&geo, &on_success, &on_error, &opts);
    }

    fn start(&self, accuracy: LocationAccuracy) -> Result<(), LocationError> {
        let geo = geolocation().ok_or(LocationError::Unavailable)?;
        self.stop();
        let func: js_sys::Function =
            js_sys::Reflect::get(&geo, &JsValue::from_str("watchPosition"))
                .and_then(JsCast::dyn_into)
                .map_err(|_| LocationError::Unavailable)?;
        let on_success = Closure::wrap(Box::new(move |pos: JsValue| {
            PERMISSION.store(GRANTED, Ordering::Release);
            if let Some(fix) = parse_position(&pos) {
                publish_location(LocationReading {
                    status: LocationStatus::Live,
                    fix: Some(fix),
                });
            }
        }) as Box<dyn FnMut(JsValue)>);
        let on_error = Closure::wrap(Box::new(move |err: JsValue| {
            handle_error(&err);
        }) as Box<dyn FnMut(JsValue)>);
        let opts = make_options(accuracy);
        let watch_id = func
            .call3(
                &geo,
                on_success.as_ref().unchecked_ref(),
                on_error.as_ref().unchecked_ref(),
                &opts,
            )
            .ok()
            .and_then(|v| v.as_f64())
            .ok_or_else(|| LocationError::Failed("watchPosition failed".into()))?;
        crate::thread_state::with(|state| {
            *state.page.location.borrow_mut() = Some(Watcher {
                watch_id,
                _on_success: on_success,
                _on_error: on_error,
            });
        });
        Ok(())
    }

    fn stop(&self) {
        let prev = crate::thread_state::with(|state| state.page.location.borrow_mut().take());
        if let Some(watcher) = prev
            && let Some(geo) = geolocation()
            && let Ok(clear) = js_sys::Reflect::get(&geo, &JsValue::from_str("clearWatch"))
                .and_then(JsCast::dyn_into::<js_sys::Function>)
        {
            let _ = clear.call1(&geo, &JsValue::from_f64(watcher.watch_id));
        }
    }
}
