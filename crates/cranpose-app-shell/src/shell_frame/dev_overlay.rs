use std::{rc::Rc, time::Duration};

use cranpose_render_common::Renderer;
use cranpose_ui::{
    PreparedTextLayout, TextLayoutOptions, TextStyle,
    text::{AnnotatedString, prepare_text_layout},
};
use cranpose_ui_graphics::{Rect, Size};
use web_time::Instant;

use crate::{FramePacingMode, FrameSchedule, RootSurface, ShellApp, fps_monitor};

const DEV_OVERLAY_PADDING: f32 = 8.0;
// What a character is taken to measure when the fields to show are picked.
const DEV_OVERLAY_CHAR_WIDTH: f32 = 7.0;
const DEV_OVERLAY_SEPARATOR: &str = " | ";
const DEV_OVERLAY_IDLE_LABEL: &str = "idle";
const DEV_OVERLAY_REFRESH_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug)]
struct DevOverlayControl {
    bounds: Rect,
    mode: FramePacingMode,
}

// How a surface draws its dev overlay.
pub(crate) type DrawDevOverlay<R> = fn(&ShellApp, &mut RootSurface<R>);

// A surface's dev overlay: its line of frame statistics and the frame pacing
// controls in it, built again when the viewport changes or the line is
// older than DEV_OVERLAY_REFRESH_INTERVAL.
pub(crate) struct DevOverlay<R: Renderer> {
    // Draws the overlay while the options ask for one on this surface. Only
    // `AppShell::set_dev_options` names the function, so an app that sets no
    // options carries none of its code.
    pub(crate) draw: Option<DrawDevOverlay<R>>,
    controls: Vec<DevOverlayControl>,
    text: String,
    // The line laid out with the app's fonts.
    layout: Option<Rc<PreparedTextLayout>>,
    pub(crate) last_refresh: Option<Instant>,
    viewport: Option<Size>,
    showing_rate: bool,
}

impl<R: Renderer> Default for DevOverlay<R> {
    fn default() -> Self {
        Self {
            draw: None,
            controls: Vec::new(),
            text: String::new(),
            layout: None,
            last_refresh: None,
            viewport: None,
            showing_rate: false,
        }
    }
}

#[cold]
#[inline(never)]
fn overlay_now(app: &ShellApp) -> Instant {
    let frame_clock = app.start_time + Duration::from_nanos(app.last_frame_time_nanos);
    Instant::now().max(frame_clock)
}

// Out of line because normal frames leave the dev FPS overlay off.
// Keeping its clock math and layout refresh in flash saves IRAM.
#[cold]
#[inline(never)]
pub(crate) fn draw_dev_overlay<R: Renderer>(app: &ShellApp, surface: &mut RootSurface<R>) {
    let viewport_size = surface.viewport_size();
    let overlay = &mut surface.dev_overlay;
    overlay.refresh_for_frame_at(app, viewport_size, overlay_now(app));
    if let Some(layout) = &overlay.layout {
        surface.renderer.draw_dev_overlay(layout, viewport_size);
    }
}

impl<R: Renderer> DevOverlay<R> {
    pub(crate) fn invalidate(&mut self) {
        self.text.clear();
        self.layout = None;
        self.last_refresh = None;
        self.viewport = None;
        self.showing_rate = false;
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn idle_refresh_due(&self, app: &ShellApp) -> bool {
        self.showing_rate
            && app
                .fps_monitor
                .last_frame_at()
                .is_none_or(|last| overlay_now(app) >= last + fps_monitor::OVERLAY_IDLE_AFTER)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn schedule(&self, app: &ShellApp, schedule: &mut FrameSchedule) {
        if !self.showing_rate || schedule.needs_frame || schedule.needs_update {
            return;
        }
        let Some(last) = app.fps_monitor.last_frame_at() else {
            schedule.needs_update = true;
            return;
        };
        let due = last + fps_monitor::OVERLAY_IDLE_AFTER;
        if overlay_now(app) >= due {
            schedule.needs_update = true;
        } else {
            schedule.next_deadline = Some(schedule.next_deadline.map_or(due, |cur| cur.min(due)));
        }
    }

    pub(crate) fn control_center(&self, mode: FramePacingMode) -> Option<(f32, f32)> {
        self.controls
            .iter()
            .find(|control| control.mode == mode)
            .map(|control| {
                (
                    control.bounds.x + control.bounds.width * 0.5,
                    control.bounds.y + control.bounds.height * 0.5,
                )
            })
    }

    pub(crate) fn control_at(&self, x: f32, y: f32) -> Option<FramePacingMode> {
        self.controls
            .iter()
            .find(|control| control.bounds.contains(x, y))
            .map(|control| control.mode)
    }

    #[cold]
    #[inline(never)]
    fn refresh_for_frame_at(&mut self, app: &ShellApp, viewport_size: Size, now: Instant) {
        let stats = app.fps_monitor.overlay_stats(now);
        let has_rate = stats.is_some();
        if !self.needs_refresh(viewport_size, now, has_rate) {
            return;
        }
        let (text, controls, layout) = build_fitting_overlay(app, stats, viewport_size);
        self.controls = place_controls(&layout, viewport_size, controls);
        self.layout = Some(layout);
        self.text = text;
        self.last_refresh = Some(now);
        self.viewport = Some(viewport_size);
        self.showing_rate = has_rate;
    }

    fn needs_refresh(&self, viewport_size: Size, now: Instant, has_rate: bool) -> bool {
        if !self.text.is_empty()
            && self.viewport == Some(viewport_size)
            && self.showing_rate == has_rate
        {
            return self.last_refresh.is_none_or(|last| {
                now.checked_duration_since(last).unwrap_or_default() >= DEV_OVERLAY_REFRESH_INTERVAL
            });
        }
        true
    }
}

// The highest-ranked statistics line whose laid-out width fits inside
// `viewport_size`, along with the byte spans of any frame pacing controls.
fn build_fitting_overlay(
    app: &ShellApp,
    stats: Option<crate::FpsStats>,
    viewport_size: Size,
) -> (
    String,
    Vec<(usize, usize, FramePacingMode)>,
    Rc<PreparedTextLayout>,
) {
    let active_pacing_mode = app
        .dev_options
        .frame_pacing_controls
        .then_some(app.dev_options.frame_pacing_mode);
    let Some(stats) = stats else {
        let idle = [(0, String::from(DEV_OVERLAY_IDLE_LABEL))];
        let extra = active_pacing_mode.map_or(0, |_| {
            DEV_OVERLAY_SEPARATOR.len() + frame_pacing_controls_len()
        });
        let capacity = DEV_OVERLAY_IDLE_LABEL.len() + extra;
        let (text, controls) = format_overlay_line(&idle, 0, capacity, active_pacing_mode);
        let layout = prepare_text_layout(
            &AnnotatedString::from(text.as_str()),
            &TextStyle::default(),
            TextLayoutOptions::default(),
            None,
        );
        return (text, controls, layout);
    };
    // Each field with its rank: a viewport too narrow for the whole line,
    // such as a phone browser's, drops the highest ranks first.
    let fields = [
        (0, format!("{:.0} FPS", stats.fps)),
        (3, format!("avg {:.1}ms", stats.avg_ms)),
        (2, format!("p95 {:.1}ms", stats.p95_ms)),
        (4, format!("max {:.1}ms", stats.max_ms)),
        (1, format!("work {:.1}ms", stats.work_avg_ms)),
        (5, format!("{} recomp/s", stats.recomps_per_second)),
    ];
    let max_text_width = (viewport_size.width - DEV_OVERLAY_PADDING * 2.0).max(0.0);
    let fitting_chars = (max_text_width / DEV_OVERLAY_CHAR_WIDTH) as usize;
    let controls_chars = if app.dev_options.frame_pacing_controls {
        DEV_OVERLAY_SEPARATOR.len() + frame_pacing_controls_len()
    } else {
        0
    };
    let line_len = |max_rank: u8| {
        let (count, chars) = fields
            .iter()
            .filter(|(rank, _)| *rank <= max_rank)
            .fold((0_usize, 0_usize), |(count, chars), (_, field)| {
                (count + 1, chars + field.len())
            });
        chars + count.saturating_sub(1) * DEV_OVERLAY_SEPARATOR.len()
    };
    let mut max_rank = 5;
    while max_rank > 0 && line_len(max_rank) + controls_chars > fitting_chars {
        max_rank -= 1;
    }
    loop {
        let (text, controls) = format_overlay_line(
            &fields,
            max_rank,
            line_len(max_rank) + controls_chars,
            active_pacing_mode,
        );
        let layout = prepare_text_layout(
            &AnnotatedString::from(text.as_str()),
            &TextStyle::default(),
            TextLayoutOptions::default(),
            None,
        );
        if max_rank == 0 || layout.size().width <= max_text_width {
            return (text, controls, layout);
        }
        max_rank -= 1;
    }
}

fn format_overlay_line(
    fields: &[(u8, String)],
    max_rank: u8,
    capacity: usize,
    active_pacing_mode: Option<FramePacingMode>,
) -> (String, Vec<(usize, usize, FramePacingMode)>) {
    let mut text = String::with_capacity(capacity);
    for (_, field) in fields.iter().filter(|(rank, _)| *rank <= max_rank) {
        if !text.is_empty() {
            text.push_str(DEV_OVERLAY_SEPARATOR);
        }
        text.push_str(field);
    }

    let Some(frame_pacing_mode) = active_pacing_mode else {
        return (text, Vec::new());
    };

    text.push_str(DEV_OVERLAY_SEPARATOR);
    let mut controls = Vec::with_capacity(FramePacingMode::ALL.len());
    for (index, mode) in FramePacingMode::ALL.into_iter().enumerate() {
        if index > 0 {
            text.push(' ');
        }
        let start = text.len();
        if mode == frame_pacing_mode {
            text.push('[');
            text.push_str(mode.label());
            text.push(']');
        } else {
            text.push_str(mode.label());
        }
        controls.push((start, text.len(), mode));
    }

    (text, controls)
}

// The bounds of each control at `controls`' text in the overlay `layout`
// draws in a `viewport_size` window, as the renderer places the overlay.
fn place_controls(
    layout: &PreparedTextLayout,
    viewport_size: Size,
    controls: Vec<(usize, usize, FramePacingMode)>,
) -> Vec<DevOverlayControl> {
    let overlay_x = (viewport_size.width - layout.size().width - DEV_OVERLAY_PADDING * 2.0)
        .max(DEV_OVERLAY_PADDING);
    let text_x = overlay_x + DEV_OVERLAY_PADDING / 2.0;
    let text_y = DEV_OVERLAY_PADDING + DEV_OVERLAY_PADDING / 4.0;
    let caret = |offset| {
        layout
            .layout
            .horizontal_position(offset, cranpose_text::CaretDirection::Primary)
    };
    controls
        .into_iter()
        .map(|(start, end, mode)| DevOverlayControl {
            bounds: Rect {
                x: text_x + caret(start) - 3.0,
                y: text_y - 3.0,
                width: caret(end) - caret(start) + 6.0,
                height: layout.size().height + 6.0,
            },
            mode,
        })
        .collect()
}

/// The length of the frame pacing controls: every mode's label, a space
/// between labels and brackets around the selected one.
fn frame_pacing_controls_len() -> usize {
    let labels: usize = FramePacingMode::ALL
        .iter()
        .map(|mode| mode.label().len())
        .sum();
    labels + FramePacingMode::ALL.len() - 1 + 2
}
