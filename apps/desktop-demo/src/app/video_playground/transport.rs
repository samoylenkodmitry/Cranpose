// Media3-aligned Play / Pause / Seek / Speed / Mute transport bar and the seek bar shared by both
// the Video Wall and the TikTok-style Reels gallery.

use std::time::Duration;

use cranpose::prelude::{
    rememberMuteButtonState, rememberPlayPauseButtonState, rememberPlaybackSpeedState,
    rememberPlaybackTimeline, rememberPlayerError, rememberPlayerState, Player, PlayerState,
    ProgressSlider, ProgressSliderColors,
};
use cranpose_ui::{
    composable,
    text::FontWeight,
    widgets::{FlowRow, FlowSpec},
    Brush, Color, Column, ColumnSpec, CornerRadii, LinearArrangement, Modifier, Row, RowSpec, Text,
    VerticalAlignment,
};

use super::controls::{styled_text, ChipButton, ChipTone};

const BG_TRANSPORT: Color = Color(0.06, 0.08, 0.13, 0.90);
const SCRUBBER_COLORS: ProgressSliderColors = ProgressSliderColors {
    played: Color::from_rgb_u8(0x38, 0xBD, 0xF8),
    buffered: Color(0.58, 0.72, 0.96, 0.42),
    track: Color(1.0, 1.0, 1.0, 0.18),
};
const TEXT_PRIMARY: Color = Color::from_rgb_u8(0xF3, 0xF6, 0xFC);
const TEXT_MUTED: Color = Color::from_rgb_u8(0x94, 0xA3, 0xB8);
const TEXT_ERROR: Color = Color::from_rgb_u8(0xF8, 0x71, 0x71);

const SEEK_STEP_SECS: u64 = 10;
const SPEED_STEPS: [f32; 4] = [0.5, 1.0, 1.5, 2.0];

pub(super) fn next_playback_speed(current: f32) -> f32 {
    for &step in &SPEED_STEPS {
        if step > current + 0.05 {
            return step;
        }
    }
    SPEED_STEPS[0]
}

pub(super) fn format_speed(speed: f32) -> String {
    let raw = format!("{speed:.1}");
    format!("Speed: {}x", raw.trim_end_matches(".0"))
}

pub(super) fn player_status_message(player: &Player, fallback_label: &str) -> (String, Color) {
    let err = rememberPlayerError(player).value();
    let state = rememberPlayerState(player).value();
    if let Some(error) = err {
        return (format!("{fallback_label} · Error: {error}"), TEXT_ERROR);
    }
    let text = match state {
        PlayerState::Idle => format!("{fallback_label} · Idle"),
        PlayerState::Buffering => format!("{fallback_label} · Buffering stream..."),
        PlayerState::Ready => format!("{fallback_label} · Decoding first GPU frame..."),
        PlayerState::Ended => format!("{fallback_label} · Playback ended"),
    };
    (text, TEXT_PRIMARY)
}

#[composable]
pub(super) fn VideoSeekScrubber(player: Player, modifier: Modifier) {
    let timeline = rememberPlaybackTimeline(&player, None);
    Row(
        modifier,
        RowSpec::new()
            .horizontal_arrangement(LinearArrangement::SpacedBy(8.0))
            .vertical_alignment(VerticalAlignment::CenterVertically),
        move || {
            ProgressSlider(
                timeline.clone(),
                Modifier::empty().weight(1.0),
                SCRUBBER_COLORS,
            );
            Text(
                timeline.label(),
                Modifier::empty(),
                styled_text(11.0, TEXT_PRIMARY, Some(FontWeight::MEDIUM)),
            );
        },
    );
}

#[composable]
pub(super) fn FocusedTransportBar(player: Player, tile_idx: usize, source_license: &'static str) {
    let play_pause = rememberPlayPauseButtonState(&player);
    let mute = rememberMuteButtonState(&player);
    let speed = rememberPlaybackSpeedState(&player);
    let err = rememberPlayerError(&player).value();
    let seek_back_player = player.clone();
    let seek_fwd_player = player.clone();
    let cur_speed = speed.playback_speed();

    Column(
        Modifier::empty()
            .fill_max_width()
            .draw_behind(|scope| {
                scope.draw_round_rect(Brush::solid(BG_TRANSPORT), CornerRadii::uniform(10.0));
            })
            .padding_each(10.0, 6.0, 10.0, 6.0),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(4.0)),
        move || {
            VideoSeekScrubber(player.clone(), Modifier::empty().fill_max_width());
            let err_line = err.as_ref().map(|e| format!("Stream error: {e}"));
            let row_pp = play_pause.clone();
            let row_sb = seek_back_player.clone();
            let row_sf = seek_fwd_player.clone();
            let row_mute = mute.clone();
            let row_speed = speed.clone();
            FlowRow(
                Modifier::empty().fill_max_width(),
                FlowSpec::new()
                    .main_axis_spacing(6.0)
                    .cross_axis_spacing(4.0),
                move || {
                    let pp = row_pp.clone();
                    ChipButton(
                        if pp.show_play() { "Play" } else { "Pause" },
                        ChipTone::from_active(!pp.show_play()),
                        move || pp.on_click(),
                    );
                    let sb = row_sb.clone();
                    ChipButton("-10s", ChipTone::Idle, move || {
                        let target = sb
                            .current_position()
                            .saturating_sub(Duration::from_secs(SEEK_STEP_SECS));
                        sb.seek_to(target);
                    });
                    let sf = row_sf.clone();
                    ChipButton("+10s", ChipTone::Idle, move || {
                        let next = sf
                            .current_position()
                            .saturating_add(Duration::from_secs(SEEK_STEP_SECS));
                        let clamped = sf.duration().map_or(next, |dur| next.min(dur));
                        sf.seek_to(clamped);
                    });
                    let m = row_mute.clone();
                    ChipButton(
                        if m.is_muted() { "Unmute" } else { "Mute" },
                        ChipTone::from_active(!m.is_muted()),
                        move || m.on_click(),
                    );
                    let sp = row_speed.clone();
                    ChipButton(
                        format_speed(cur_speed),
                        ChipTone::from_active((cur_speed - 1.0).abs() > 0.05),
                        move || {
                            sp.update_playback_speed(next_playback_speed(cur_speed));
                        },
                    );
                    if let Some(msg) = err_line.clone() {
                        Text(
                            msg,
                            Modifier::empty(),
                            styled_text(10.5, TEXT_ERROR, Some(FontWeight::MEDIUM)),
                        );
                    } else {
                        Text(
                            format!("Tile #{} · License: {source_license}", tile_idx + 1),
                            Modifier::empty(),
                            styled_text(10.5, TEXT_MUTED, None),
                        );
                    }
                },
            );
        },
    );
}
