// Pictures of the Liquid reference twin at 3x and in the size of an iPhone 17
// Pro, headless, under the names of the native captures:
//
//     REFERENCE_COMPONENT=list-row REFERENCE_SCHEME=light REFERENCE_VALUE=1 \
//         ROBOT_SHOT_DIR=shots robot robot_liquid_reference_shots
//
// `REFERENCE_TOUCH` holds a gesture as `ms:x:y` points in the order of their
// time, joined by commas: the first presses, the last releases, and the
// pointer moves evenly between two points. A semicolon stands between two
// gestures. `REFERENCE_FRAMES` holds the times
// in milliseconds to picture, from the first press on.

use std::{path::PathBuf, str::FromStr, time::Duration};

use anyhow::Context;
use cranpose::{
    local_safe_area_insets, AppLauncher, EdgeInsets, RobotScreenshot, RobotTimelineAction,
    RobotTimelineStep,
};

use crate::{
    liquid_control_reference::{Control, LiquidControlReference},
    liquid_tab_reference::ReferenceBackdrop,
    robot_exit, robot_shot,
};

const FRAME_MS: f32 = 1000.0 / 60.0;
const DENSITY: f32 = 3.0;

#[derive(Clone, Copy)]
struct TouchPoint {
    ms: f32,
    x: f32,
    y: f32,
}

impl FromStr for TouchPoint {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> anyhow::Result<Self> {
        let values = numbers(text, ':')?;
        let [ms, x, y] = values[..] else {
            anyhow::bail!("a touch point is `ms:x:y`, not `{text}`");
        };
        Ok(Self { ms, x, y })
    }
}

fn numbers(text: &str, separator: char) -> anyhow::Result<Vec<f32>> {
    text.split(separator)
        .map(|value| value.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .with_context(|| format!("numbers in `{text}`"))
}

fn variable(name: &str, otherwise: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| otherwise.to_string())
}

fn position(gestures: &[Vec<TouchPoint>], ms: f32) -> Option<(f32, f32)> {
    let mut pairs = gestures.iter().flat_map(|touch| touch.windows(2));
    pairs.find_map(|pair| {
        let [from, to] = pair else { return None };
        (from.ms..=to.ms).contains(&ms).then(|| {
            let part = if to.ms > from.ms {
                (ms - from.ms) / (to.ms - from.ms)
            } else {
                1.0
            };
            (
                from.x + (to.x - from.x) * part,
                from.y + (to.y - from.y) * part,
            )
        })
    })
}

// One step a frame up to the last picture. A picture shows the first frame at
// or after its time.
fn timeline(gestures: &[Vec<TouchPoint>], frames: &[f32]) -> Vec<RobotTimelineStep> {
    let end = frames.iter().copied().fold(0.0, f32::max);
    let mut wanted = frames.iter().copied().peekable();
    let mut held = false;
    (0_u16..)
        .map(|frame| f32::from(frame) * FRAME_MS)
        .take_while(|ms| *ms < end + FRAME_MS)
        .map(|ms| {
            let mut actions = Vec::new();
            if let Some((x, y)) = position(gestures, ms) {
                actions.push(RobotTimelineAction::MoveTo { x, y });
                if !held {
                    actions.push(RobotTimelineAction::MouseDown);
                    held = true;
                }
            } else if held {
                actions.push(RobotTimelineAction::MouseUp);
                held = false;
            }
            let capture = wanted.next_if(|&at| at <= ms).is_some();
            while wanted.next_if(|&at| at <= ms).is_some() {}
            RobotTimelineStep {
                advance_ms: if ms > 0.0 { FRAME_MS } else { 0.0 },
                actions,
                capture,
            }
        })
        .collect()
}

fn is_flat(shot: &RobotScreenshot) -> bool {
    let first = &shot.pixels[..4];
    shot.pixels.as_chunks::<4>().0.iter().all(|pixel| pixel == first)
}

pub(crate) fn main() -> anyhow::Result<()> {
    let component = variable("REFERENCE_COMPONENT", "list-row");
    let scheme = variable("REFERENCE_SCHEME", "light");
    let backdrop_name = variable("REFERENCE_BACKDROP", "solid");
    let value = variable("REFERENCE_VALUE", "0");
    let control = Control::parse(&component)?;
    let backdrop = ReferenceBackdrop::parse(&backdrop_name)?;
    let initial = value.parse::<f32>()?;
    let gestures = variable("REFERENCE_TOUCH", "")
        .split(';')
        .filter(|touch| !touch.is_empty())
        .map(|touch| touch.split(',').map(TouchPoint::from_str).collect())
        .collect::<anyhow::Result<Vec<_>>>()?;
    let frames = numbers(&variable("REFERENCE_FRAMES", "1000"), ',')?;
    let output = PathBuf::from(variable("ROBOT_SHOT_DIR", "target/liquid-reference-shots"));
    std::fs::create_dir_all(&output)?;
    let dark = scheme == "dark";
    let name = format!("control-{component}-{scheme}-{backdrop_name}-{value}");

    AppLauncher::new()
        .with_title("Liquid reference pictures")
        .with_size(402, 874)
        .with_fonts(desktop_app::fonts::DEMO_FONTS)
        .with_fonts_from(desktop_app::fonts::register_liquid_reference_fonts)
        .with_headless(true)
        .with_test_driver(move |robot| {
            robot_exit::arm_timeout(120);
            std::thread::sleep(Duration::from_millis(500));
            let shots = robot
                .capture_interaction_keyframes(DENSITY, &timeline(&gestures, &frames))
                .expect("picture the reference control");
            assert!(!shots.iter().any(is_flat), "{name} draws nothing");
            for (index, shot) in shots.iter().enumerate() {
                let file = if shots.len() == 1 {
                    format!("{name}.png")
                } else {
                    format!("{name}-frame-{index:03}.png")
                };
                robot_shot::save_checked(&output.join(&file), shot).expect("save the picture");
                println!("robot-shot: {file}");
            }
            robot.exit().expect("exit robot");
        })
        .try_run(move || {
            // Blurs and glass count in the pixels of the picture, not in those
            // of the display that this computer has.
            cranpose_ui::set_density(DENSITY);
            // What an iPhone 17 Pro's status bar and home indicator cover.
            let insets = EdgeInsets::from_components(0.0, 62.0, 0.0, 34.0);
            cranpose_core::CompositionLocalProvider(
                [local_safe_area_insets().provides(insets)],
                move || LiquidControlReference(control, backdrop, dark, initial),
            );
        })?;
    Ok(())
}
