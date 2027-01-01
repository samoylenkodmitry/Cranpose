//! A paused decoder that follows the held position without seeking the active player.

use cranpose_core::{DisposableEffect, LaunchedEffect, rememberKeyed};
use cranpose_services::{AudioRole, Player, platform_player_factory};
use cranpose_ui::{Color, ContentScale, Modifier, RoundedCornerShape, Size, composable};

use super::{
    frame::{ContentFrame, rememberPresentationState},
    playback::{PlaybackNotice, PlaybackStatus, rememberPlaybackStatus},
    timeline::PlaybackTimeline,
};

const MAX_WIDTH: f32 = 160.0;
const CORNER: f32 = 8.0;

#[composable]
pub(super) fn ScrubPreview(player: &Player, timeline: &PlaybackTimeline, viewport: Size) {
    let Size { width, height } = viewport;
    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
        return;
    }
    let Some(item) = player.current_media_item() else {
        return;
    };
    let Some(preview) = rememberKeyed((player.id(), item), |_| {
        // Decoder limits can prevent a second player. Keep the time label in that case.
        Player::builder()
            .with_backend_factory(platform_player_factory()?)
            .with_audio_role(AudioRole::Muted)
            .build()
            .ok()
    }) else {
        return;
    };
    let handle = preview.clone();
    DisposableEffect(preview.id(), move |scope| {
        scope.on_dispose(move || handle.release())
    });

    let status = rememberPlaybackStatus(&preview);
    if status == PlaybackStatus::Failed {
        return;
    }
    let target = timeline.position();
    let decoder = preview.clone();
    let source = player.clone();
    LaunchedEffect((preview.id(), target), async move |_| {
        if decoder.media_item_count() == 0 {
            let Some(item) = source.current_media_item() else {
                return;
            };
            decoder.set_muted(true);
            decoder.set_media_items(vec![item], 0, target);
            decoder.prepare();
        } else {
            decoder.seek_to(target);
        }
    });

    let aspect = rememberPresentationState(player)
        .aspect_ratio()
        .unwrap_or(16.0 / 9.0);
    let w = MAX_WIDTH.min(width * 0.5).min(height * 0.5 * aspect);
    let h = w / aspect;
    let travel = (width - w) * 0.5;
    let x = ((timeline.fraction() - 0.5) * width).clamp(-travel, travel);
    ContentFrame(
        preview,
        Modifier::empty()
            .offset(x, (height - h) * 0.5)
            .size(Size::new(w, h))
            .content_description("Video preview")
            .border(
                1.0,
                Color::WHITE.with_alpha(0.65),
                RoundedCornerShape::uniform(CORNER),
            )
            .rounded_corners(CORNER)
            .clip_to_bounds()
            .background(Color::BLACK),
        ContentScale::Fit,
        || PlaybackNotice(PlaybackStatus::Loading),
    );
}
