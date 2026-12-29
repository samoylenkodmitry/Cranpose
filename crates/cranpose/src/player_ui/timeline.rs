//! The time line of a player: where playback is, how much is here and where the finger holds it.

use std::{fmt::Write as _, time::Duration};

use cranpose_animation::{animateFloatAsState, spring};
use cranpose_core::{MutableState, mutableStateOf, rememberKeyed};
use cranpose_liquid::liquid_colors;
use cranpose_services::Player;
use cranpose_ui::{
    Box, BoxSpec, Brush, Color, CornerRadii, DrawScope, Modifier, Point, Rect, Size, composable,
    widgets::{Slider, SliderSpec},
};

use super::progress::{ProgressStateWithTickInterval, rememberProgressStateWithTickInterval};

const TICK: Duration = Duration::from_millis(160);
const SLIDER_HEIGHT: f32 = 24.0;
const REST_THICKNESS: f32 = 5.0;
// The bar of the iOS player grows under the finger.
const HELD_THICKNESS: f32 = 10.0;

/// The time line of a player.
///
/// A finger holds the shown position with [`hold_at`](Self::hold_at). The player seeks one time,
/// when the finger lets go, so a stream does not load every place under the finger.
#[derive(Clone, PartialEq)]
pub struct PlaybackTimeline {
    progress: ProgressStateWithTickInterval,
    held: MutableState<Option<f32>>,
    stated: Option<Duration>,
}

impl PlaybackTimeline {
    /// The length of the item. It is the stated length until the player knows its own.
    pub fn duration(&self) -> Option<Duration> {
        self.progress.duration().or(self.stated)
    }

    /// The shown position: the place under the finger, or else the place of playback.
    pub fn position(&self) -> Duration {
        match (self.held.value(), self.duration()) {
            (Some(held), Some(duration)) => duration.mul_f32(held),
            _ => self.progress.current_position(),
        }
    }

    /// The shown position from 0.0 to 1.0.
    pub fn fraction(&self) -> f32 {
        self.held
            .value()
            .or_else(|| self.progress.fraction())
            .unwrap_or(0.0)
    }

    /// The end of the loaded part from 0.0 to 1.0.
    pub fn buffered_fraction(&self) -> f32 {
        self.progress.buffered_fraction().unwrap_or(0.0)
    }

    /// Whether the item lets the user seek.
    pub fn is_seekable(&self) -> bool {
        self.progress.is_seekable()
    }

    /// Whether a finger holds the position.
    pub fn is_held(&self) -> bool {
        self.held.value().is_some()
    }

    /// Shows the place at `fraction` while the finger stays on the time line.
    pub fn hold_at(&self, fraction: f32) {
        self.held.set(Some(fraction.clamp(0.0, 1.0)));
    }

    /// Seeks to the held place and goes on with playback.
    pub fn release(&self) {
        if let Some(held) = self.held.value() {
            self.progress.seek_to_fraction(held);
        }
        self.held.set(None);
    }

    /// The position and the length as text, such as `1:05 / 12:40`.
    pub fn label(&self) -> String {
        let mut label = String::new();
        write_time(&mut label, self.position());
        if let Some(duration) = self.duration() {
            label.push_str(" / ");
            write_time(&mut label, duration);
        }
        label
    }
}

fn write_time(out: &mut String, time: Duration) {
    let seconds = time.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    let written = if hours > 0 {
        write!(out, "{hours}:{minutes:02}:{seconds:02}")
    } else {
        write!(out, "{minutes}:{seconds:02}")
    };
    written.expect("a string takes text");
}

/// Remembers the [`PlaybackTimeline`] of `player`. `stated_duration` is the length that the app
/// knows before the player reads the item.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberPlaybackTimeline(
    player: &Player,
    stated_duration: Option<Duration>,
) -> PlaybackTimeline {
    let progress = rememberProgressStateWithTickInterval(player, TICK);
    rememberKeyed((player.id(), stated_duration), |_| PlaybackTimeline {
        progress,
        held: mutableStateOf(None),
        stated: stated_duration.filter(|duration| !duration.is_zero()),
    })
}

/// The colors of a [`ProgressSlider`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProgressSliderColors {
    /// The part before the shown position.
    pub played: Color,
    /// The loaded part after the shown position.
    pub buffered: Color,
    /// The rest of the bar.
    pub track: Color,
}

impl ProgressSliderColors {
    /// The colors of the [`LiquidTheme`](cranpose_liquid::LiquidTheme) around the caller.
    pub fn of_theme() -> Self {
        let colors = liquid_colors();
        Self {
            played: colors.accent,
            buffered: colors.tertiary_label,
            track: colors.tertiary_fill,
        }
    }
}

/// The bar of a player. It shows the loaded part and grows under the finger as the bar of the iOS
/// player does. A tap or a drag moves the position.
#[composable]
pub fn ProgressSlider(
    timeline: PlaybackTimeline,
    modifier: Modifier,
    colors: ProgressSliderColors,
) {
    let (held, released) = (timeline.clone(), timeline.clone());
    let (fraction, buffered) = (timeline.fraction(), timeline.buffered_fraction());
    let thickness = animateFloatAsState(
        if timeline.is_held() {
            HELD_THICKNESS
        } else {
            REST_THICKNESS
        },
        spring(0.8, 500.0),
        "the bar of a player",
    );
    Slider(
        modifier
            .height(SLIDER_HEIGHT)
            .content_description("Position"),
        fraction,
        move |next| held.hold_at(next),
        move || released.release(),
        SliderSpec::new().enabled(timeline.is_seekable()),
        move |_| {
            Box(
                Modifier::empty().fill_max_size().draw_behind(move |scope| {
                    let thickness = thickness.value();
                    draw_part(scope, thickness, 1.0, colors.track);
                    draw_part(scope, thickness, buffered, colors.buffered);
                    draw_part(scope, thickness, fraction, colors.played);
                }),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

fn draw_part(scope: &mut dyn DrawScope, thickness: f32, fraction: f32, color: Color) {
    let size = scope.size();
    let width = size.width * fraction.clamp(0.0, 1.0);
    if width <= 0.0 {
        return;
    }
    // A short part keeps round ends, so it is never narrower than it is high.
    let bar = Size::new(width.max(thickness).min(size.width), thickness);
    scope.draw_round_rect_at(
        Rect::from_origin_size(Point::new(0.0, (size.height - thickness) * 0.5), bar),
        Brush::solid(color),
        CornerRadii::uniform(thickness * 0.5),
    );
}
