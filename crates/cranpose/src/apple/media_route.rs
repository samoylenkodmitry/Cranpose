#![expect(
    unsafe_code,
    reason = "Objective-C queries to AVAudioSession currentRoute and AirPlay route picker"
)]

//! iOS media output route discovery (`AVAudioSession.currentRoute`) and system
//! AirPlay picker presentation (`AVRoutePickerView`).

use std::sync::Arc;

#[cfg(feature = "video")]
use cranpose_services::publish_media_route_state;
use cranpose_services::{
    MediaRoute, MediaRouteBackend, MediaRouteError, MediaRouteKind, MediaRouteState,
    set_platform_media_route,
};
use dispatch2::DispatchQueue;
use objc2::{
    MainThreadMarker, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};
use objc2_avf_audio::AVAudioSession;
use objc2_ui_kit::{UIControl, UIControlEvents, UIView};

fn classify_port(port_type: &str) -> (MediaRouteKind, bool) {
    match port_type {
        "AirPlay" => (MediaRouteKind::AirPlay, true),
        "HDMI" | "DisplayPort" | "Thunderbolt" => (MediaRouteKind::ExternalDisplay, true),
        "BluetoothA2DPOutput" | "BluetoothHFP" | "BluetoothLE" => {
            (MediaRouteKind::Bluetooth, false)
        }
        "Headphones" | "HeadsetMic" | "LineOut" => (MediaRouteKind::Headphones, false),
        "Speaker" | "Receiver" => (MediaRouteKind::LocalSpeaker, false),
        _ => (MediaRouteKind::Other, false),
    }
}

fn picker_class() -> Option<&'static AnyClass> {
    AnyClass::get(c"AVRoutePickerView")
}

pub(crate) fn snapshot_route_state() -> MediaRouteState {
    // SAFETY: `AVAudioSession::sharedInstance` and `currentRoute` are read-only
    // Foundation/AVFAudio queries valid from any thread.
    let outputs = unsafe { AVAudioSession::sharedInstance().currentRoute().outputs() };
    let mut routes = Vec::with_capacity(outputs.count());
    for idx in 0..outputs.count() {
        let port = outputs.objectAtIndex(idx);
        // SAFETY: `port` is a valid retained `AVAudioSessionPortDescription`.
        let (uid, name, port_type) = unsafe {
            (
                port.UID().to_string(),
                port.portName().to_string(),
                port.portType().to_string(),
            )
        };
        let (kind, supports_video) = classify_port(&port_type);
        let id = if uid.is_empty() {
            format!("ios-output-{idx}")
        } else {
            uid
        };
        let label = if name.is_empty() { port_type } else { name };
        routes.push(MediaRoute {
            id,
            name: label,
            kind,
            active: idx == 0,
            supports_video,
        });
    }
    let active = routes.first().cloned();
    MediaRouteState {
        active,
        routes,
        picker_supported: picker_class().is_some(),
    }
}

#[cfg(feature = "video")]
pub(crate) fn refresh_route_state() {
    publish_media_route_state(snapshot_route_state());
}

fn present_airplay_picker(_mtm: MainThreadMarker) {
    let Some(cls) = picker_class() else {
        return;
    };
    // SAFETY: Allocates and initializes a standard `AVRoutePickerView` on the
    // main thread (proven by `_mtm`) and forwards a tap to its embedded button
    // so UIKit presents the system AirPlay output sheet.
    unsafe {
        let alloc: *mut AnyObject = msg_send![cls, alloc];
        if alloc.is_null() {
            return;
        }
        let raw: *mut UIView = msg_send![alloc, init];
        let Some(picker) = Retained::from_raw(raw) else {
            return;
        };
        let subviews = picker.subviews();
        for idx in 0..subviews.count() {
            let subview = subviews.objectAtIndex(idx);
            if let Ok(control) = subview.downcast::<UIControl>() {
                control.sendActionsForControlEvents(UIControlEvents::TouchUpInside);
                break;
            }
        }
    }
}

struct IosMediaRoute;

impl MediaRouteBackend for IosMediaRoute {
    fn supports_route_picker(&self) -> bool {
        picker_class().is_some()
    }

    fn current_state(&self) -> MediaRouteState {
        snapshot_route_state()
    }

    fn show_route_picker(&self) -> Result<(), MediaRouteError> {
        if picker_class().is_none() {
            return Err(MediaRouteError::Unsupported);
        }
        if let Some(mtm) = MainThreadMarker::new() {
            present_airplay_picker(mtm);
        } else {
            DispatchQueue::main().exec_async(|| {
                if let Some(mtm) = MainThreadMarker::new() {
                    present_airplay_picker(mtm);
                }
            });
        }
        Ok(())
    }
}

pub(crate) fn register() {
    set_platform_media_route(Arc::new(IosMediaRoute));
}
