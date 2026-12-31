//! A video with its controls.

use std::{rc::Rc, time::Duration};

use cranpose_core::{LaunchedEffect, MutableState, rememberKeyed, rememberMutableStateOf};
use cranpose_liquid::{
    GlassButton, GlassButtonLabel, GlassButtonSize, GlassButtonSpec, LiquidTheme, LiquidThemeSpec,
    SchemeMode, liquid_colors, liquid_typography,
};
use cranpose_services::{Player, PlayerCommand};
use cranpose_ui::{
    Alignment, Box, BoxSpec, BoxWithConstraints, BoxWithConstraintsScope, Color, Column,
    ColumnSpec, ContentScale, Key, KeyEventType, LinearArrangement, Modifier, Point, Row, RowSpec,
    Size, Text, TextWithOptions, UnhandledKeyEvents, VerticalAlignment, ZoomState, composable,
};

use super::{
    buttons::{MuteButton, PlayPauseButton, PlaybackSpeedButton, VIDEO_SPEEDS},
    controls::{PlayPauseButtonState, rememberMuteButtonState, rememberPlayPauseButtonState},
    frame::ContentFrame,
    lifecycle::KeepScreenOnWhilePlaying,
    playback::{ONE_LINE, PlaybackNotice, rememberPlaybackStatus},
    scrub_preview::ScrubPreview,
    timeline::{PlaybackTimeline, ProgressSlider, ProgressSliderColors, rememberPlaybackTimeline},
};

const GAP: f32 = 12.0;
const DEFAULT_SEEK_STEP: Duration = Duration::from_secs(10);
const SEEK_BADGE_NANOS: u64 = 700_000_000;
const EDGE_FRACTION: f32 = 0.35;
const ZOOM_RESET_THRESHOLD: f32 = 1.01;

/// What a [`VideoPlayer`] shows besides the video.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoPlayerSpec {
    /// The name of the video in the line at the top.
    pub title: String,
    /// How the picture fills its place.
    pub content_scale: ContentScale,
    /// The length that the app knows before the player reads the video.
    pub stated_duration: Option<Duration>,
    /// How far a double tap on the left or right edge, or an arrow key, jumps.
    /// `None` disables jump-seeking. Defaults to 10 seconds.
    pub seek_step: Option<Duration>,
    /// Whether pinch-to-zoom and pan are enabled on the picture. Defaults to `true`.
    pub zoomable: bool,
    /// Shows the frame under the finger during a seek. Off by default.
    pub scrub_preview: bool,
}

impl VideoPlayerSpec {
    /// A video with `title` that shows its whole picture.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            content_scale: ContentScale::Fit,
            stated_duration: None,
            seek_step: Some(DEFAULT_SEEK_STEP),
            zoomable: true,
            scrub_preview: false,
        }
    }

    /// Sets how far an edge double-tap or arrow key jumps. `None` disables jump-seeking.
    pub fn with_seek_step(mut self, seek_step: Option<Duration>) -> Self {
        self.seek_step = seek_step.filter(|step| !step.is_zero());
        self
    }

    /// Enables a thumbnail while the user holds the slider. The platform opens a
    /// second, silent decoder for the same item for the duration of the gesture.
    /// A remote URI can incur additional network traffic.
    pub fn with_scrub_preview(mut self, enabled: bool) -> Self {
        self.scrub_preview = enabled;
        self
    }

    /// Enables or disables pinch-to-zoom and pan on the picture.
    pub fn with_zoomable(mut self, zoomable: bool) -> Self {
        self.zoomable = zoomable;
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SeekDirection {
    Back,
    Forward,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct SeekFeedback {
    serial: u64,
    direction: SeekDirection,
    accumulated: Duration,
}

#[derive(Clone, Copy, PartialEq)]
struct PictureInteraction {
    content_scale: ContentScale,
    seek_step: Option<Duration>,
    zoomable: bool,
    seek_feedback: MutableState<Option<SeekFeedback>>,
}

/// A video with a title line, a time line and glass buttons for a dark ground.
///
/// A tap on the picture and the space bar pause the video. Double-tapping the left or right edge
/// (or pressing J/L, or the left/right arrow keys while the picture has focus) jumps by
/// [`VideoPlayerSpec::seek_step`]. Pinching or Ctrl-scrolling zooms the picture when
/// [`VideoPlayerSpec::zoomable`] is enabled, and a double tap or the zoom badge resets the zoom.
/// The M key turns the sound off. The screen stays on while the video plays. `shutter` covers the
/// picture until the first frame. `actions` puts the buttons of the app at the end of the title
/// line. The accent color comes from the [`LiquidTheme`] around the caller.
#[composable]
pub fn VideoPlayer(
    player: Player,
    modifier: Modifier,
    spec: VideoPlayerSpec,
    shutter: impl Fn() + 'static,
    actions: impl Fn() + 'static,
) {
    let seek_step = spec.seek_step.filter(|step| !step.is_zero());
    let seek_feedback = rememberMutableStateOf(|| None::<SeekFeedback>);
    KeepScreenOnWhilePlaying(player.clone());
    PlayerKeys(player.clone(), seek_step, seek_feedback);
    let timeline = rememberPlaybackTimeline(&player, spec.stated_duration);
    let theme = LiquidThemeSpec::system_with_accent(SchemeMode::Dark, liquid_colors().accent);
    let shutter: Rc<dyn Fn()> = Rc::new(shutter);
    let actions: Rc<dyn Fn()> = Rc::new(actions);
    let interaction = PictureInteraction {
        content_scale: spec.content_scale,
        seek_step,
        zoomable: spec.zoomable,
        seek_feedback,
    };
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
                    interaction,
                    spec.scrub_preview.then(|| timeline.clone()),
                    move || shutter(),
                );
                Transport(player.clone(), timeline.clone());
            },
        );
    });
}

#[composable]
fn PlayerKeys(
    player: Player,
    seek_step: Option<Duration>,
    seek_feedback: MutableState<Option<SeekFeedback>>,
) {
    let play_pause = rememberPlayPauseButtonState(&player);
    let mute = rememberMuteButtonState(&player);
    UnhandledKeyEvents(move |event| {
        if event.type_() != KeyEventType::KeyDown {
            return false;
        }
        match event.key() {
            Key::Spacebar => play_pause.on_click(),
            Key::M => mute.on_click(),
            Key::J | Key::DirectionLeft => {
                let Some(step) = seek_step else {
                    return false;
                };
                trigger_seek(&player, step, SeekDirection::Back, seek_feedback);
            }
            Key::L | Key::DirectionRight => {
                let Some(step) = seek_step else {
                    return false;
                };
                trigger_seek(&player, step, SeekDirection::Forward, seek_feedback);
            }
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
fn ClearSeekFeedbackEffect(seek_feedback: MutableState<Option<SeekFeedback>>) {
    let active_serial = seek_feedback.value().map(|badge| badge.serial);
    LaunchedEffect(active_serial, move |scope| async move {
        let Some(serial) = active_serial else {
            return;
        };
        let start = scope.with_frame_nanos(|nanos| nanos).await;
        while scope
            .with_frame_nanos(|nanos| nanos.saturating_sub(start))
            .await
            < SEEK_BADGE_NANOS
        {}
        if seek_feedback
            .value()
            .is_some_and(|current| current.serial == serial)
        {
            seek_feedback.set(None);
        }
    });
}

fn sync_zoom_bounds(zoom: ZoomState, zoomable: bool, width: f32, height: f32) {
    if zoomable && width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 {
        let viewport = Size::new(width, height);
        zoom.set_content_bounds(viewport, viewport);
    }
}

#[composable]
fn Picture(
    player: Player,
    modifier: Modifier,
    interaction: PictureInteraction,
    preview: Option<PlaybackTimeline>,
    shutter: impl Fn() + 'static,
) {
    let status = rememberPlaybackStatus(&player);
    let play_pause = rememberPlayPauseButtonState(&player);
    let zoom = rememberKeyed(player.id(), |_| ZoomState::new());
    let shutter: Rc<dyn Fn()> = Rc::new(shutter);

    ClearSeekFeedbackEffect(interaction.seek_feedback);

    BoxWithConstraints(
        modifier.rounded_corners(GAP).clip_to_bounds(),
        move |scope| {
            let constraints = scope.constraints();
            let width = constraints.max_width;
            sync_zoom_bounds(zoom, interaction.zoomable, width, constraints.max_height);

            let picture_modifier =
                build_picture_modifier(&player, &play_pause, zoom, interaction, width);
            let content_modifier = if interaction.zoomable {
                Modifier::empty()
                    .fill_max_size()
                    .graphics_layer(move || zoom.layer())
            } else {
                Modifier::empty().fill_max_size()
            };
            let shutter = Rc::clone(&shutter);
            let player = player.clone();
            let preview = preview.clone();
            let height = constraints.max_height;
            Box(
                Modifier::empty().fill_max_size(),
                BoxSpec::new().content_alignment(Alignment::CENTER),
                move || {
                    let shutter = Rc::clone(&shutter);
                    let film = player.clone();
                    let content_modifier = content_modifier.clone();
                    Box(
                        picture_modifier.clone(),
                        BoxSpec::new().content_alignment(Alignment::CENTER),
                        move || {
                            let shutter = Rc::clone(&shutter);
                            ContentFrame(
                                film.clone(),
                                content_modifier.clone(),
                                interaction.content_scale,
                                move || shutter(),
                            );
                        },
                    );
                    PlaybackNotice(status);
                    if let Some(timeline) = &preview
                        && timeline.is_held()
                        && timeline.is_seekable()
                    {
                        ScrubPreview(&player, timeline, Size { width, height });
                    }
                    if let Some(badge) = interaction.seek_feedback.value() {
                        SeekBadge(badge);
                    }
                    if interaction.zoomable && zoom.scale() > ZOOM_RESET_THRESHOLD {
                        ZoomResetPill(zoom.scale(), move || zoom.reset());
                    }
                },
            );
        },
    );
}

fn build_picture_modifier(
    player: &Player,
    play_pause: &PlayPauseButtonState,
    zoom: ZoomState,
    interaction: PictureInteraction,
    width: f32,
) -> Modifier {
    let base = if interaction.zoomable {
        Modifier::empty().fill_max_size().zoomable(zoom)
    } else {
        Modifier::empty().fill_max_size()
    };
    let Some(step) = interaction.seek_step else {
        let play_pause = play_pause.clone();
        return base.clickable(move |_| play_pause.on_click());
    };
    let single_play = play_pause.clone();
    let double_play = play_pause.clone();
    let double_player = player.clone();
    let key_player = player.clone();
    base.combined_clickable(
        move |_| single_play.on_click(),
        move |point| {
            handle_double_tap(
                &double_player,
                &double_play,
                point,
                width,
                step,
                interaction.seek_feedback,
            );
        },
    )
    .on_key_event(move |event| {
        if event.type_() != KeyEventType::KeyDown {
            return false;
        }
        let direction = match event.key() {
            Key::DirectionLeft => SeekDirection::Back,
            Key::DirectionRight => SeekDirection::Forward,
            _ => return false,
        };
        trigger_seek(&key_player, step, direction, interaction.seek_feedback);
        true
    })
}

fn handle_double_tap(
    player: &Player,
    play_pause: &PlayPauseButtonState,
    point: Point,
    width: f32,
    step: Duration,
    seek_feedback: MutableState<Option<SeekFeedback>>,
) {
    if !width.is_finite() || width <= 0.0 {
        play_pause.on_click();
        return;
    }
    if point.x < width * EDGE_FRACTION {
        trigger_seek(player, step, SeekDirection::Back, seek_feedback);
    } else if point.x > width * (1.0 - EDGE_FRACTION) {
        trigger_seek(player, step, SeekDirection::Forward, seek_feedback);
    } else {
        play_pause.on_click();
    }
}

fn trigger_seek(
    player: &Player,
    step: Duration,
    direction: SeekDirection,
    seek_feedback: MutableState<Option<SeekFeedback>>,
) {
    if !player.is_command_available(PlayerCommand::SeekInCurrentMediaItem) {
        return;
    }
    let current = player.current_position();
    let target = match direction {
        SeekDirection::Back => current.saturating_sub(step),
        SeekDirection::Forward => {
            let next = current.saturating_add(step);
            player
                .duration()
                .map_or(next, |duration| next.min(duration))
        }
    };
    player.seek_to(target);

    let next_badge = match seek_feedback.get_non_reactive() {
        Some(previous) if previous.direction == direction => SeekFeedback {
            serial: previous.serial.wrapping_add(1),
            direction,
            accumulated: previous.accumulated.saturating_add(step),
        },
        previous => SeekFeedback {
            serial: previous.map_or(1, |badge| badge.serial.wrapping_add(1)),
            direction,
            accumulated: step,
        },
    };
    seek_feedback.set(Some(next_badge));
}

fn format_seek_badge(badge: SeekFeedback) -> String {
    let prefix = match badge.direction {
        SeekDirection::Back => '-',
        SeekDirection::Forward => '+',
    };
    let secs = badge.accumulated.as_secs();
    format!("{prefix}{secs}s")
}

#[composable]
fn SeekBadge(badge: SeekFeedback) {
    let alignment = match badge.direction {
        SeekDirection::Back => Alignment::CENTER_START,
        SeekDirection::Forward => Alignment::CENTER_END,
    };
    let label = format_seek_badge(badge);
    Box(
        Modifier::empty()
            .fill_max_size()
            .padding_symmetric(24.0, 0.0),
        BoxSpec::new().content_alignment(alignment),
        move || {
            let mut style = liquid_typography().headline;
            style.span_style.color = Some(Color::WHITE);
            Text(
                label.clone(),
                Modifier::empty()
                    .background(Color::BLACK.with_alpha(0.65))
                    .rounded_corners(18.0)
                    .padding_symmetric(14.0, 8.0),
                style,
            );
        },
    );
}

#[composable]
fn ZoomResetPill(scale: f32, on_reset: impl Fn() + 'static) {
    let label = format!("{scale:.1}\u{d7}");
    let spec = GlassButtonSpec::glass()
        .with_content_color(liquid_colors().label)
        .with_size(GlassButtonSize::Small);
    let on_reset: Rc<dyn Fn()> = Rc::new(on_reset);
    Box(
        Modifier::empty().fill_max_size().padding(GAP),
        BoxSpec::new().content_alignment(Alignment::TOP_END),
        move || {
            let label_spec = spec.clone();
            let text = label.clone();
            let on_reset = Rc::clone(&on_reset);
            GlassButton(
                Modifier::empty().content_description("Reset zoom"),
                spec.clone(),
                move || on_reset(),
                move || GlassButtonLabel(text.clone().into(), label_spec.clone()),
            );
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
