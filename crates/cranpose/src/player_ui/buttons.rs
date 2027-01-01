//! Glass buttons that drive a player.

use cranpose_liquid::{
    GlassButton, GlassButtonLabel, GlassButtonSize, GlassButtonSpec, GlassIconButton, icons,
};
use cranpose_services::Player;
use cranpose_ui::{Modifier, composable};

use super::controls::{
    rememberMuteButtonState, rememberPlayPauseButtonState, rememberPlaybackSpeedState,
};

/// The speeds that a [`PlaybackSpeedButton`] of a video goes through.
pub const VIDEO_SPEEDS: &[f32] = &[0.5, 1.0, 1.5, 2.0];
/// The speeds that a [`PlaybackSpeedButton`] of speech or music goes through.
pub const AUDIO_SPEEDS: &[f32] = &[1.0, 1.5, 2.0];

/// A round button that plays and pauses.
#[composable]
pub fn PlayPauseButton(player: Player, modifier: Modifier, spec: GlassButtonSpec, diameter: f32) {
    let state = rememberPlayPauseButtonState(&player);
    let (label, icon) = if state.show_play() {
        ("Play", icons::PLAY)
    } else {
        ("Pause", icons::PAUSE)
    };
    GlassIconButton(
        modifier.content_description(label),
        spec,
        diameter,
        move || state.on_click(),
        icon,
    );
}

/// A round button that turns the sound off and on.
#[composable]
pub fn MuteButton(player: Player, modifier: Modifier, spec: GlassButtonSpec, diameter: f32) {
    let state = rememberMuteButtonState(&player);
    let (label, icon) = if state.is_muted() {
        ("Unmute", icons::VOLUME_OFF)
    } else {
        ("Mute", icons::VOLUME_UP)
    };
    GlassIconButton(
        modifier.content_description(label),
        spec,
        diameter,
        move || state.on_click(),
        icon,
    );
}

/// A button with the speed of playback. Each tap takes the next of `speeds`.
#[composable]
pub fn PlaybackSpeedButton(
    player: Player,
    modifier: Modifier,
    spec: GlassButtonSpec,
    speeds: &'static [f32],
) {
    let state = rememberPlaybackSpeedState(&player);
    let speed = state.playback_speed();
    let spec = spec.with_size(GlassButtonSize::Small);
    let label_spec = spec.clone();
    GlassButton(
        modifier,
        spec,
        move || state.update_playback_speed(speed_after(speed, speeds)),
        move || GlassButtonLabel(format!("{speed}\u{d7}").into(), label_spec.clone()),
    );
}

fn speed_after(speed: f32, speeds: &[f32]) -> f32 {
    let faster = speeds.iter().find(|step| **step > speed + 0.05);
    faster.or_else(|| speeds.first()).copied().unwrap_or(1.0)
}
