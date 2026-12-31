//! Pure-Rust wire codecs between `CranposeMediaRoute.java` and `android/media_route.rs`.

use cranpose_services::{MediaRoute, MediaRouteError, MediaRouteKind, MediaRouteState};

const RESULT_OK: i32 = 0;
const RESULT_NOT_FOUND: i32 = 1;
const RESULT_UNSUPPORTED: i32 = 2;

pub(crate) fn decode_route_snapshot(raw: &str) -> MediaRouteState {
    let mut routes = Vec::new();
    for line in raw.lines() {
        let mut parts = line.splitn(5, '\t');
        let (Some(id), Some(kind_raw), Some(active_raw), Some(video_raw), Some(name)) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            continue;
        };
        if id.is_empty() || name.is_empty() {
            continue;
        }
        let kind = match kind_raw {
            "local_speaker" => MediaRouteKind::LocalSpeaker,
            "headphones" => MediaRouteKind::Headphones,
            "bluetooth" => MediaRouteKind::Bluetooth,
            "airplay" => MediaRouteKind::AirPlay,
            "cast" => MediaRouteKind::Cast,
            "external_display" => MediaRouteKind::ExternalDisplay,
            _ => MediaRouteKind::Other,
        };
        routes.push(MediaRoute {
            id: id.to_owned(),
            name: name.to_owned(),
            kind,
            active: active_raw == "1",
            supports_video: video_raw == "1",
        });
    }
    let active = routes.iter().find(|route| route.active).cloned();
    MediaRouteState {
        active,
        routes,
        picker_supported: true,
    }
}

pub(crate) fn decode_route_result(
    code: i32,
    route_id: Option<&str>,
) -> Result<(), MediaRouteError> {
    match code {
        RESULT_OK => Ok(()),
        RESULT_NOT_FOUND => Err(MediaRouteError::NotFound(
            route_id.unwrap_or_default().to_owned(),
        )),
        RESULT_UNSUPPORTED => Err(MediaRouteError::Unsupported),
        _ => Err(MediaRouteError::Failed(format!(
            "MediaRouter returned status {code}"
        ))),
    }
}

#[cfg(test)]
#[path = "tests/media_route_wire_tests.rs"]
mod tests;
