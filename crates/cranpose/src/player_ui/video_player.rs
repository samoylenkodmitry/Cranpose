//! A video with its controls.

use std::{rc::Rc, time::Duration};

use cranpose_liquid::{
    GlassButtonSpec, LiquidTheme, LiquidThemeSpec, SchemeMode, liquid_colors, liquid_typography,
};
use cranpose_services::Player;
use cranpose_ui::{
    Alignment, Box, BoxSpec, Column, ColumnSpec, ContentScale, Key, KeyEventType,
    LinearArrangement, Modifier, Row, RowSpec, Text, TextWithOptions, UnhandledKeyEvents,
    VerticalAlignment, composable,
};

use super::{
    buttons::{MuteButton, PlayPauseButton, PlaybackSpeedButton, VIDEO_SPEEDS},
    controls::{rememberMuteButtonState, rememberPlayPauseButtonState},
    frame::ContentFrame,
    lifecycle::KeepScreenOnWhilePlaying,
    playback::{ONE_LINE, PlaybackNotice, rememberPlaybackStatus},
    timeline::{PlaybackTimeline, ProgressSlider, ProgressSliderColors, rememberPlaybackTimeline},
};

const GAP: f32 = 12.0;

/// What a [`VideoPlayer`] shows besides the video.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoPlayerSpec {
    /// The name of the video in the line at the top.
    pub title: String,
    /// How the picture fills its place.
    pub content_scale: ContentScale,
    /// The length that the app knows before the player reads the video.
    pub stated_duration: Option<Duration>,
}

impl VideoPlayerSpec {
    /// A video with `title` that shows its whole picture.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            content_scale: ContentScale::Fit,
            stated_duration: None,
        }
    }
}

/// A video with a title line, a time line and glass buttons for a dark ground.
///
/// A tap on the picture and the space bar pause the video. The M key turns the sound off. The
/// screen stays on while the video plays. `shutter` covers the picture until the first frame.
/// `actions` puts the buttons of the app at the end of the title line. The accent color comes from
/// the [`LiquidTheme`] around the caller.
#[composable]
pub fn VideoPlayer(
    player: Player,
    modifier: Modifier,
    spec: VideoPlayerSpec,
    shutter: impl Fn() + 'static,
    actions: impl Fn() + 'static,
) {
    KeepScreenOnWhilePlaying(player.clone());
    PlayerKeys(player.clone());
    let timeline = rememberPlaybackTimeline(&player, spec.stated_duration);
    let theme = LiquidThemeSpec::system_with_accent(SchemeMode::Dark, liquid_colors().accent);
    let shutter: Rc<dyn Fn()> = Rc::new(shutter);
    let actions: Rc<dyn Fn()> = Rc::new(actions);
    LiquidTheme(theme, move || {
        Column(
            modifier,
            ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(GAP)),
            move || {
                let actions = Rc::clone(&actions);
                TitleLine(spec.title.clone(), move || actions());
                let shutter = Rc::clone(&shutter);
                Picture(
                    player.clone(),
                    Modifier::empty().fill_max_width().weight(1.0),
                    spec.content_scale,
                    move || shutter(),
                );
                Transport(player.clone(), timeline.clone());
            },
        );
    });
}

#[composable]
fn PlayerKeys(player: Player) {
    let play_pause = rememberPlayPauseButtonState(&player);
    let mute = rememberMuteButtonState(&player);
    UnhandledKeyEvents(move |event| {
        if event.type_() != KeyEventType::KeyDown {
            return false;
        }
        match event.key() {
            Key::Spacebar => play_pause.on_click(),
            Key::M => mute.on_click(),
            _ => return false,
        }
        true
    });
}

#[composable]
fn TitleLine(title: String, actions: impl Fn() + 'static) {
    Row(
        Modifier::empty().fill_max_width(),
        RowSpec::new()
            .horizontal_arrangement(LinearArrangement::SpacedBy(GAP))
            .vertical_alignment(VerticalAlignment::CenterVertically),
        move || {
            let mut style = liquid_typography().headline;
            style.span_style.color = Some(liquid_colors().label);
            TextWithOptions(
                title.clone(),
                Modifier::empty().weight(1.0),
                style,
                ONE_LINE,
            );
            actions();
        },
    );
}

#[composable]
fn Picture(
    player: Player,
    modifier: Modifier,
    content_scale: ContentScale,
    shutter: impl Fn() + 'static,
) {
    let status = rememberPlaybackStatus(&player);
    let play_pause = rememberPlayPauseButtonState(&player);
    let shutter: Rc<dyn Fn()> = Rc::new(shutter);
    Box(
        modifier
            .rounded_corners(GAP)
            .clip_to_bounds()
            .clickable(move |_| play_pause.on_click()),
        BoxSpec::new().content_alignment(Alignment::CENTER),
        move || {
            let shutter = Rc::clone(&shutter);
            ContentFrame(
                player.clone(),
                Modifier::empty().fill_max_size(),
                content_scale,
                move || shutter(),
            );
            PlaybackNotice(status);
        },
    );
}

#[composable]
fn Transport(player: Player, timeline: PlaybackTimeline) {
    ProgressSlider(
        timeline.clone(),
        Modifier::empty().fill_max_width(),
        ProgressSliderColors::of_theme(),
    );
    Row(
        Modifier::empty().fill_max_width(),
        RowSpec::new()
            .horizontal_arrangement(LinearArrangement::SpacedBy(GAP))
            .vertical_alignment(VerticalAlignment::CenterVertically),
        move || {
            let glass = GlassButtonSpec::glass().with_content_color(liquid_colors().label);
            PlayPauseButton(
                player.clone(),
                Modifier::empty(),
                GlassButtonSpec::prominent(),
                44.0,
            );
            let mut style = liquid_typography().subheadline;
            style.span_style.color = Some(liquid_colors().label);
            Text(timeline.label(), Modifier::empty().weight(1.0), style);
            PlaybackSpeedButton(
                player.clone(),
                Modifier::empty(),
                glass.clone(),
                VIDEO_SPEEDS,
            );
            MuteButton(player.clone(), Modifier::empty(), glass, 36.0);
        },
    );
}
