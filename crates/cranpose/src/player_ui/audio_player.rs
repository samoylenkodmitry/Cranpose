//! A bar that plays one sound.

use std::{rc::Rc, time::Duration};

use cranpose_liquid::{GlassButtonSpec, liquid_colors, liquid_typography};
use cranpose_services::Player;
use cranpose_ui::{
    Alignment, Box, BoxSpec, Column, ColumnSpec, LinearArrangement, Modifier, Row, RowSpec, Text,
    TextWithOptions, VerticalAlignment, composable, widgets::CircularProgressIndicator,
};

use super::{
    buttons::{AUDIO_SPEEDS, PlayPauseButton, PlaybackSpeedButton},
    playback::{FAILURE, ONE_LINE, PlaybackStatus, rememberPlaybackStatus},
    timeline::{PlaybackTimeline, ProgressSlider, ProgressSliderColors, rememberPlaybackTimeline},
};

const BUTTON: f32 = 36.0;
const RING: f32 = 42.0;

/// What an [`AudioPlayerBar`] shows about the sound.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioPlayerSpec {
    /// The name of the sound.
    pub title: String,
    /// The performer or the speaker.
    pub artist: Option<String>,
    /// The length that the app knows before the player reads the sound.
    pub stated_duration: Option<Duration>,
}

/// A bar with the name of a sound, its time line and its buttons.
///
/// The app gives the ground of the bar with `modifier` and its own buttons with `actions`. The
/// colors come from the [`LiquidTheme`](cranpose_liquid::LiquidTheme) around the caller.
#[composable]
pub fn AudioPlayerBar(
    player: Player,
    modifier: Modifier,
    spec: AudioPlayerSpec,
    actions: impl Fn() + 'static,
) {
    let timeline = rememberPlaybackTimeline(&player, spec.stated_duration);
    let status = rememberPlaybackStatus(&player);
    let actions: Rc<dyn Fn()> = Rc::new(actions);
    Row(
        modifier.fill_max_width().padding_symmetric(12.0, 6.0),
        RowSpec::new()
            .horizontal_arrangement(LinearArrangement::SpacedBy(10.0))
            .vertical_alignment(VerticalAlignment::CenterVertically),
        move || {
            LoadingPlayButton(player.clone(), status);
            Description(spec.clone(), timeline.clone(), status);
            PlaybackSpeedButton(
                player.clone(),
                Modifier::empty(),
                GlassButtonSpec::plain(),
                AUDIO_SPEEDS,
            );
            actions();
        },
    );
}

// A ring turns around the button while the player waits.
#[composable]
fn LoadingPlayButton(player: Player, status: PlaybackStatus) {
    Box(
        Modifier::empty().size_points(RING, RING),
        BoxSpec::new().content_alignment(Alignment::CENTER),
        move || {
            PlayPauseButton(
                player.clone(),
                Modifier::empty(),
                GlassButtonSpec::prominent(),
                BUTTON,
            );
            if status == PlaybackStatus::Loading {
                CircularProgressIndicator(
                    Modifier::empty()
                        .size_points(RING, RING)
                        .content_description("Loading"),
                    liquid_colors().accent,
                    2.5,
                );
            }
        },
    );
}

#[composable]
fn Description(spec: AudioPlayerSpec, timeline: PlaybackTimeline, status: PlaybackStatus) {
    Column(
        Modifier::empty().weight(1.0),
        ColumnSpec::new(),
        move || {
            NameAndTime(spec.clone(), timeline.clone(), status);
            ProgressSlider(
                timeline.clone(),
                Modifier::empty().fill_max_width(),
                ProgressSliderColors::of_theme(),
            );
        },
    );
}

#[composable]
fn NameAndTime(spec: AudioPlayerSpec, timeline: PlaybackTimeline, status: PlaybackStatus) {
    Row(
        Modifier::empty().fill_max_width(),
        RowSpec::new()
            .horizontal_arrangement(LinearArrangement::SpacedBy(8.0))
            .vertical_alignment(VerticalAlignment::CenterVertically),
        move || {
            let (colors, typography) = (liquid_colors(), liquid_typography());
            let mut name = typography.footnote;
            name.span_style.color = Some(colors.label);
            let title = match &spec.artist {
                Some(artist) => format!("{} \u{2014} {artist}", spec.title),
                None => spec.title.clone(),
            };
            TextWithOptions(title, Modifier::empty().weight(1.0), name, ONE_LINE);
            let mut time = typography.caption1;
            time.span_style.color = Some(colors.secondary_label);
            let label = if status == PlaybackStatus::Failed {
                FAILURE.to_string()
            } else {
                timeline.label()
            };
            Text(label, Modifier::empty(), time);
        },
    );
}
