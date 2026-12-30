//! Geographic location on Android through `CranposeLocation`, carried only
//! when the build script declares `Use::location`.

use std::sync::Arc;

use cranpose_services::{
    LocationAccuracy, LocationError, LocationFix, LocationPermission, LocationProvider,
    LocationReading, LocationStatus, publish_location, set_platform_location,
};
use jni::{
    EnvUnowned, Outcome, jni_sig, jni_str,
    objects::{JClass, JString, JValue},
    sys::jint,
};

use super::jni::{CachedClass, call_cranpose_activity_method, call_cranpose_class, natives};
use crate::capabilities::Backend;

static LOCATION_CLASS: CachedClass = CachedClass::with_natives(
    "dev/cranpose/android/CranposeLocation",
    natives! {
        fn native_on_location(payload: JString, status: jint);
    },
);

// Runtime location permissions handled by `CranposeLocation`.
pub(crate) const LOCATION_PERMISSIONS: [&str; 2] = [
    "android.permission.ACCESS_FINE_LOCATION",
    "android.permission.ACCESS_COARSE_LOCATION",
];

#[doc(hidden)]
pub const LOCATION: Backend = Backend::new(|host| {
    if let Some(app) = host.activity() {
        set_platform_location(Arc::new(AndroidLocation { app }));
    }
});

struct AndroidLocation {
    app: android_activity::AndroidApp,
}

impl LocationProvider for AndroidLocation {
    fn available(&self) -> bool {
        call_cranpose_class(&self.app, &LOCATION_CLASS, |env, activity, class| {
            env.call_static_method(
                class,
                jni_str!("cranposeLocationAvailable"),
                jni_sig!("(Landroid/content/Context;)Z"),
                &[JValue::Object(activity)],
            )
            .and_then(jni::JValueOwned::z)
        })
        .unwrap_or(false)
    }

    fn permission(&self) -> LocationPermission {
        let answer = call_cranpose_class(&self.app, &LOCATION_CLASS, |env, activity, class| {
            env.call_static_method(
                class,
                jni_str!("cranposeLocationPermission"),
                jni_sig!("(Landroid/app/Activity;)I"),
                &[JValue::Object(activity)],
            )
            .and_then(jni::JValueOwned::i)
        });
        match answer {
            Ok(1) => LocationPermission::Granted,
            Ok(2) => LocationPermission::Denied,
            Ok(_) => LocationPermission::NotAsked,
            Err(_) => LocationPermission::Denied,
        }
    }

    fn request_permission(&self) {
        let _ = call_cranpose_activity_method(
            &self.app,
            &LOCATION_CLASS,
            jni_str!("cranposeLocationRequestPermission"),
        );
    }

    fn start(&self, accuracy: LocationAccuracy) -> Result<(), LocationError> {
        let fine = matches!(accuracy, LocationAccuracy::Fine);
        call_cranpose_class(&self.app, &LOCATION_CLASS, |env, activity, class| {
            env.call_static_method(
                class,
                jni_str!("cranposeLocationStart"),
                jni_sig!("(Landroid/app/Activity;Z)V"),
                &[JValue::Object(activity), JValue::Bool(fine)],
            )
            .map(|_| ())
        })
        .map_err(LocationError::Failed)
    }

    fn stop(&self) {
        let _ = call_cranpose_activity_method(
            &self.app,
            &LOCATION_CLASS,
            jni_str!("cranposeLocationStop"),
        );
    }
}

fn native_on_location<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    payload: JString<'local>,
    status: jint,
) {
    let decoded = env.with_env(|env| payload.try_to_string(env));
    let Outcome::Ok(payload) = decoded.into_outcome() else {
        return;
    };
    publish_location(reading(&payload, status));
    super::services::wake_native_loop();
}

fn reading(payload: &str, status: i32) -> LocationReading {
    if status != 1 {
        return LocationReading {
            status: LocationStatus::Acquiring,
            fix: None,
        };
    }
    let mut parts = payload.split('\t');
    let (Some(lat), Some(lon), Some(acc), Some(alt), Some(head), Some(speed), Some(ts)) = (
        parts.next().and_then(|s| s.parse::<f64>().ok()),
        parts.next().and_then(|s| s.parse::<f64>().ok()),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return LocationReading {
            status: LocationStatus::Acquiring,
            fix: None,
        };
    };
    let fix = LocationFix {
        latitude: lat,
        longitude: lon,
        horizontal_accuracy_m: acc
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0),
        altitude_m: alt.parse::<f64>().ok().filter(|v| v.is_finite()),
        heading_deg: head.parse::<f32>().ok().filter(|v| v.is_finite()),
        speed_mps: speed
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0),
        timestamp_ms: ts.parse::<u64>().unwrap_or(0),
    };
    if fix.is_valid() {
        LocationReading {
            status: LocationStatus::Live,
            fix: Some(fix),
        }
    } else {
        LocationReading {
            status: LocationStatus::Acquiring,
            fix: None,
        }
    }
}

#[cfg(test)]
#[path = "tests/location_tests.rs"]
mod tests;
