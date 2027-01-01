//! Media3-aligned Compose UI layer: [`ContentFrame`], [`rememberPlayer`], presentation shutter
//! state, unstyled event-driven control state holders, track/cue state, and lifecycle/display-mode
//! hooks. [`VideoPlayer`] and [`AudioPlayerBar`] are whole players of glass controls.

mod audio_player;
mod buttons;
mod controls;
mod feed;
mod frame;
mod lifecycle;
mod playback;
mod progress;
mod scrub_preview;
mod sync;
mod timeline;
mod tracks_cues;
mod video_player;

pub use audio_player::{AudioPlayerBar, AudioPlayerSpec};
pub use buttons::{AUDIO_SPEEDS, MuteButton, PlayPauseButton, PlaybackSpeedButton, VIDEO_SPEEDS};
pub use controls::{
    MuteButtonState, NextButtonState, PlayPauseButtonState, PlaybackSpeedState,
    PreviousButtonState, RepeatButtonState, SeekBackButtonState, SeekForwardButtonState,
    ShuffleButtonState, rememberMuteButtonState, rememberNextButtonState,
    rememberPlayPauseButtonState, rememberPlaybackSpeedState, rememberPreviousButtonState,
    rememberRepeatButtonState, rememberSeekBackButtonState, rememberSeekForwardButtonState,
    rememberShuffleButtonState,
};
pub use feed::rememberPlayerPool;
pub use frame::{
    ContentFrame, PresentationState, rememberPlayer, rememberPlayerWith, rememberPresentationState,
};
pub use lifecycle::{
    DisplayModeError, FullscreenButtonState, KeepScreenOnWhilePlaying, PictureInPictureButtonState,
    PlayerDisplayCapabilities, PlayerDisplayController, PlayerDisplayMode,
    PlayerDisplayModeObserver, PlayerLifecycleEffect, PlayerLifecyclePolicy,
    clear_platform_player_display_controller, observe_player_display_mode,
    player_display_capabilities, player_display_mode, publish_player_display_mode,
    rememberFullscreenButtonState, rememberPictureInPictureButtonState, rememberPlayerDisplayMode,
    request_player_display_mode, set_platform_player_display_controller,
};
pub use playback::{
    MediaPlayback, PlayMedia, PlayMediaAt, PlaybackNotice, PlaybackStatus, rememberPlaybackStatus,
};
pub use progress::{
    ProgressStateWithTickInterval, rememberProgressStateWithTickCount,
    rememberProgressStateWithTickInterval,
};
pub use timeline::{
    PlaybackTimeline, ProgressSlider, ProgressSliderColors, rememberPlaybackTimeline,
};
pub use tracks_cues::{CuesState, TracksState, rememberCuesState, rememberTracksState};
pub use video_player::{VideoPlayer, VideoPlayerSpec};
