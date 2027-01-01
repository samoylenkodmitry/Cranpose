//! Playback of one item and its state for the user.

use std::time::Duration;

use cranpose_core::LaunchedEffect;
use cranpose_liquid::{LiquidActivityIndicator, LiquidActivityIndicatorSize, liquid_typography};
use cranpose_services::{
    MediaItem, Player, PlayerState, RepeatMode, rememberPlayerError, rememberPlayerState,
};
use cranpose_ui::{
    Color, Modifier, Text, composable,
    text::{TextOptions, TextOverflow},
};

/// How an item plays with [`PlayMedia`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MediaPlayback {
    /// One time, with sound.
    #[default]
    Once,
    /// Again and again without sound, as an animated picture does.
    Loop,
}

/// Plays `item` on `player` from its start. A different `item` takes its place.
#[composable]
pub fn PlayMedia(player: Player, item: MediaItem, playback: MediaPlayback) {
    PlayMediaAt(player, item, playback, Duration::ZERO);
}

/// Starts the item at a saved position. Changing the item, mode or starting
/// position opens a new playback request. Use [`Player::seek_to`] to move
/// within the current request.
#[composable]
pub fn PlayMediaAt(player: Player, item: MediaItem, playback: MediaPlayback, position: Duration) {
    LaunchedEffect(
        (player.id(), item.clone(), playback, position),
        async move |_| {
            let (repeat, muted) = match playback {
                MediaPlayback::Once => (RepeatMode::Off, false),
                MediaPlayback::Loop => (RepeatMode::One, true),
            };
            player.set_repeat_mode(repeat);
            player.set_muted(muted);
            // A prepared player opens a replacement directly in set_media_items.
            let idle = player.playback_state() == PlayerState::Idle;
            player.set_media_items(vec![item], 0, position);
            if idle {
                player.prepare();
            }
            player.play();
        },
    );
}

/// What a player shows about its item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackStatus {
    /// The player waits for the bytes at its position.
    Loading,
    /// The item plays, or it can play.
    Ready,
    /// The item does not play. The player holds the reason in
    /// [`rememberPlayerError`](cranpose_services::rememberPlayerError).
    Failed,
}

/// Remembers the [`PlaybackStatus`] of `player`.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberPlaybackStatus(player: &Player) -> PlaybackStatus {
    let state = rememberPlayerState(player).value();
    if rememberPlayerError(player).value().is_some() {
        return PlaybackStatus::Failed;
    }
    match state {
        PlayerState::Idle | PlayerState::Buffering => PlaybackStatus::Loading,
        PlayerState::Ready | PlayerState::Ended => PlaybackStatus::Ready,
    }
}

/// Shows a spinner while the player waits and a line of text when the item does not play.
#[composable]
pub fn PlaybackNotice(status: PlaybackStatus) {
    match status {
        PlaybackStatus::Loading => LiquidActivityIndicator(
            Modifier::empty().content_description("Loading"),
            LiquidActivityIndicatorSize::Large,
            Some(Color::WHITE),
        ),
        PlaybackStatus::Failed => {
            let mut style = liquid_typography().subheadline;
            style.span_style.color = Some(Color::WHITE);
            Text(
                FAILURE,
                Modifier::empty()
                    .background(Color::BLACK.with_alpha(0.6))
                    .rounded_corners(12.0)
                    .padding_symmetric(14.0, 8.0),
                style,
            );
        }
        PlaybackStatus::Ready => {}
    }
}

pub(super) const ONE_LINE: TextOptions = TextOptions {
    overflow: TextOverflow::Ellipsis,
    soft_wrap: false,
    max_lines: Some(1),
    min_lines: 1,
};

pub(super) const FAILURE: &str = "This item does not play here";
