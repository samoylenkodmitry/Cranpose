use std::path::PathBuf;

use cranpose::{AppLauncher, RobotScreenshot, RobotTimelineAction, RobotTimelineStep};

use crate::{liquid_tab_reference, robot_exit, robot_shot};

const FRAME_MS: f32 = 1000.0 / 60.0;
const SETTLE_FRAMES: usize = 54;
const SWEEP_STEPS: usize = 40;

pub(crate) fn main() -> anyhow::Result<()> {
    let output = PathBuf::from(
        std::env::var("CRANPOSE_ROBOT_OUTPUT_DIR")
            .unwrap_or_else(|_| "target/liquid-tab-content-anchor".to_string()),
    );
    std::fs::create_dir_all(&output)?;
    AppLauncher::new()
        .with_title("Liquid tab content anchor")
        .with_size(440, 956)
        .with_fonts(desktop_app::fonts::DEMO_FONTS)
        .with_headless(true)
        .with_test_driver(move |robot| {
            robot_exit::arm_timeout(90);
            robot.wait_for_idle().expect("settle initial tab bar");
            let steps = anchor_timeline();
            let frames = robot
                .capture_interaction_keyframes(1.0, &steps)
                .expect("capture anchored content");
            assert_eq!(frames.len(), 3 + SWEEP_STEPS, "expected 43 anchor frames");
            let changing_sweep_frames = frames[3..]
                .windows(2)
                .filter(|pair| pair[0].pixels != pair[1].pixels)
                .count();
            if changing_sweep_frames < 30 {
                robot_exit::fail(
                    &robot,
                    &format!("moving lens sweep drew only {changing_sweep_frames} changing frames"),
                );
            }
            let anchors: Vec<[f32; 2]> = frames
                .iter()
                .enumerate()
                .map(|(index, shot)| measure_anchor(shot, &output, index))
                .collect();
            for (axis, message) in [
                "the lens translated the icon relative to neighboring tab anchors",
                "the moving lens shifted the caption relative to its icon",
            ]
            .into_iter()
            .enumerate()
            {
                let (min_idx, min) = anchors
                    .iter()
                    .enumerate()
                    .map(|(idx, anchor)| (idx, anchor[axis]))
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .expect("at least one anchor");
                let (max_idx, max) = anchors
                    .iter()
                    .enumerate()
                    .map(|(idx, anchor)| (idx, anchor[axis]))
                    .max_by(|a, b| a.1.total_cmp(&b.1))
                    .expect("at least one anchor");
                let drift = max - min;
                println!(
                    "Browse anchor axis {axis}: {min} (frame {min_idx})..{max} (frame {max_idx}); drift {drift} pt"
                );
                if drift > 0.5 {
                    robot_exit::fail(&robot, message);
                }
            }
            robot.exit().expect("exit");
        })
        .try_run(|| {
            liquid_tab_reference::LiquidTabReference(
                liquid_tab_reference::ReferenceBackdrop::Solid,
                false,
            );
        })?;
    Ok(())
}

fn anchor_timeline() -> Vec<RobotTimelineStep> {
    let mut steps = Vec::with_capacity(1 + 3 * (1 + SETTLE_FRAMES) + SWEEP_STEPS * 2 + 1);
    steps.push(RobotTimelineStep {
        advance_ms: 0.0,
        actions: vec![
            RobotTimelineAction::MoveTo {
                x: 172.417,
                y: 904.0,
            },
            RobotTimelineAction::MouseDown,
        ],
        capture: false,
    });
    for position in [158.0, 187.0, 158.0] {
        steps.push(RobotTimelineStep {
            advance_ms: 0.0,
            actions: vec![RobotTimelineAction::MoveTo {
                x: position,
                y: 904.0,
            }],
            capture: false,
        });
        for frame in 0..SETTLE_FRAMES {
            steps.push(RobotTimelineStep {
                advance_ms: FRAME_MS,
                actions: Vec::new(),
                capture: frame + 1 == SETTLE_FRAMES,
            });
        }
    }
    for step in 0..SWEEP_STEPS {
        let progress = if step < 20 { step + 1 } else { 39 - step } as f32 / 20.0;
        let position = 158.0 + 29.0 * progress;
        steps.push(RobotTimelineStep {
            advance_ms: 0.0,
            actions: vec![RobotTimelineAction::MoveTo {
                x: position,
                y: 904.0,
            }],
            capture: false,
        });
        steps.push(RobotTimelineStep {
            advance_ms: FRAME_MS,
            actions: Vec::new(),
            capture: true,
        });
    }
    steps.push(RobotTimelineStep {
        advance_ms: 0.0,
        actions: vec![RobotTimelineAction::MouseUp],
        capture: false,
    });
    steps
}

fn measure_anchor(shot: &RobotScreenshot, output: &std::path::Path, index: usize) -> [f32; 2] {
    robot_shot::save_checked(&output.join(format!("anchor-{index}.png")), shot)
        .expect("save pixels");
    let browse = ink_center(shot, 172.417, true, false);
    let caption = ink_center(shot, 172.417, true, true);
    let neighbors = (ink_center(shot, 77.25, false, false).0
        + ink_center(shot, 267.583, false, false).0)
        * 0.5;
    [browse.0 - neighbors, caption.1 - browse.1]
}

fn ink_center(shot: &RobotScreenshot, center: f32, accent: bool, caption: bool) -> (f32, f32) {
    let scale = shot.width as f32 / shot.logical_width;
    let mut sum = (0.0, 0.0);
    let mut weight = 0.0;
    let (top, bottom, radius) = if caption {
        (912.0, 932.0, 40.0)
    } else {
        (884.0, 910.0, 24.0)
    };
    for y in (top * scale) as u32..(bottom * scale) as u32 {
        for x in ((center - radius) * scale) as u32..((center + radius) * scale) as u32 {
            let pixel = &shot.pixels[((y * shot.width + x) * 4) as usize..];
            let coverage = if accent {
                pixel[2].saturating_sub(pixel[0])
            } else {
                255 - pixel[0].max(pixel[1]).max(pixel[2])
            };
            let coverage = f32::from(coverage.saturating_sub(77)) / 178.0;
            sum.0 += (x as f32 + 0.5) / scale * coverage;
            sum.1 += (y as f32 + 0.5) / scale * coverage;
            weight += coverage;
        }
    }
    assert!(
        weight > 30.0,
        "expected visible content at {center}, found {weight} covered pixels"
    );
    (sum.0 / weight, sum.1 / weight)
}
