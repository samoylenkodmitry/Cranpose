use wasm_bindgen::{JsCast, JsValue};

use super::navigator;
use crate::haptics::{HapticEffect, HapticFeedback, HapticPattern, Haptics};

pub(crate) struct WebHaptics;

fn vibrate_navigator(navigator: &web_sys::Navigator, pattern: &JsValue) {
    let Ok(value) = js_sys::Reflect::get(navigator.as_ref(), &JsValue::from_str("vibrate")) else {
        return;
    };
    let Some(vibrate) = value.dyn_ref::<js_sys::Function>() else {
        return;
    };
    let _ = vibrate.call1(navigator.as_ref(), pattern);
}

impl Haptics for WebHaptics {
    fn perform(&self, feedback: HapticFeedback) {
        let duration_ms = match feedback {
            HapticFeedback::ImpactLight | HapticFeedback::Selection => 8,
            HapticFeedback::ImpactMedium => 15,
            HapticFeedback::ImpactHeavy => 25,
            HapticFeedback::Success => 12,
            HapticFeedback::Warning => 20,
            HapticFeedback::Error => 35,
        };
        if let Some(navigator) = navigator() {
            vibrate_navigator(&navigator, &JsValue::from_f64(f64::from(duration_ms)));
        }
    }

    fn vibrate(&self, duration_ms: u32, _amplitude: u8) {
        if duration_ms == 0 {
            return;
        }
        if let Some(navigator) = navigator() {
            vibrate_navigator(&navigator, &JsValue::from_f64(f64::from(duration_ms)));
        }
    }

    fn play_pattern(&self, pattern: &HapticPattern) {
        let Some(navigator) = navigator() else {
            return;
        };
        let timings = js_sys::Array::new();
        for step in pattern.timings_ms() {
            timings.push(&JsValue::from_f64(f64::from(*step)));
        }
        vibrate_navigator(&navigator, timings.as_ref());
    }

    fn perform_effect(&self, effect: HapticEffect) {
        self.perform(effect.closest_feedback());
    }

    fn cancel(&self) {
        if let Some(navigator) = navigator() {
            vibrate_navigator(&navigator, &JsValue::from_f64(0.0));
        }
    }

    fn has_amplitude_control(&self) -> bool {
        false
    }
}
