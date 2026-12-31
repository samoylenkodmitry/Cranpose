//! Lazy Web Remote Playback API backend (`HTMLMediaElement.remote`).
//!
//! Keeps zero fields in [`super::PageState`] so pages that never call
//! `media_route` link zero bytes of this module.

use std::sync::Arc;

use js_sys::{Function, Reflect};
use wasm_bindgen::{JsCast, JsValue};

use crate::media_route::{
    MediaRoute, MediaRouteBackend, MediaRouteBackendRef, MediaRouteError, MediaRouteKind,
    MediaRouteState,
};

pub(crate) fn backend() -> Option<MediaRouteBackendRef> {
    Some(Arc::new(WebMediaRoute))
}

struct WebMediaRoute;

impl MediaRouteBackend for WebMediaRoute {
    fn supports_route_picker(&self) -> bool {
        remote_playback_handle().is_some()
    }

    fn current_state(&self) -> MediaRouteState {
        let Some(remote) = remote_playback_handle() else {
            return MediaRouteState::default();
        };
        let state = Reflect::get(&remote, &JsValue::from_str("state"))
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_default();
        let remote_active = matches!(state.as_str(), "connected" | "connecting");
        let local = MediaRoute {
            id: "browser-local".into(),
            name: "This Browser".into(),
            kind: MediaRouteKind::LocalSpeaker,
            active: !remote_active,
            supports_video: true,
        };
        let mut routes = vec![local.clone()];
        let active = if remote_active {
            let cast = MediaRoute {
                id: "remote-playback".into(),
                name: "Remote Screen".into(),
                kind: MediaRouteKind::Cast,
                active: true,
                supports_video: true,
            };
            routes.push(cast.clone());
            Some(cast)
        } else {
            Some(local)
        };
        MediaRouteState {
            active,
            routes,
            picker_supported: true,
        }
    }

    fn show_route_picker(&self) -> Result<(), MediaRouteError> {
        let remote = remote_playback_handle().ok_or(MediaRouteError::Unsupported)?;
        let prompt = Reflect::get(&remote, &JsValue::from_str("prompt"))
            .ok()
            .and_then(|v| v.dyn_into::<Function>().ok())
            .ok_or(MediaRouteError::Unsupported)?;
        prompt
            .call0(&remote)
            .map_err(|_| MediaRouteError::Failed("RemotePlayback.prompt() rejected".into()))?;
        Ok(())
    }
}

fn remote_playback_handle() -> Option<JsValue> {
    let doc = web_sys::window()?.document()?;
    let media = doc.query_selector("video, audio").ok().flatten()?;
    let remote = Reflect::get(media.as_ref(), &JsValue::from_str("remote")).ok()?;
    if remote.is_undefined() || remote.is_null() {
        return None;
    }
    let prompt = Reflect::get(&remote, &JsValue::from_str("prompt")).ok()?;
    prompt.is_function().then_some(remote)
}
