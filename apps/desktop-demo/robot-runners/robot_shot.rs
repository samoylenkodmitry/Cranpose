use std::{path::Path, time::Duration};

use cranpose::{Color, Robot, RobotScreenshot};

use crate::robot_exit;

// About the frame of a 60 Hz display.
const FRAME: Duration = Duration::from_millis(16);

pub(crate) fn save(shot: &RobotScreenshot, directory: &Path, name: &str) {
    let _ = save_checked(&directory.join(name), shot);
}

pub(crate) fn save_checked(path: &Path, shot: &RobotScreenshot) -> Result<(), String> {
    let image = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(
        shot.width,
        shot.height,
        shot.pixels.as_slice(),
    )
    .ok_or_else(|| "invalid screenshot dimensions".to_string())?;
    image
        .save(path)
        .map_err(|err| format!("failed to save {}: {}", path.display(), err))
}

pub(crate) fn settle(robot: &Robot, millis: u64) {
    let _ = robot.wait_for_idle();
    std::thread::sleep(Duration::from_millis(millis));
    let _ = robot.wait_for_idle();
}

// Runs the frames of `time` on the app's own clock. An animation starts at its
// first frame, which comes late on a loaded host, so a sleep as long can end
// before anything has moved.
pub(crate) fn wait(robot: &Robot, time: Duration) {
    wait_in_frames(robot, time, FRAME);
}

// The same in frames of `frame` each, for an app whose frames cost much.
pub(crate) fn wait_in_frames(robot: &Robot, time: Duration, frame: Duration) {
    let frames = time.as_millis().div_ceil(frame.as_millis()) as usize;
    let steps = vec![(frame.as_secs_f32() * 1000.0, false); frames];
    if let Err(err) = robot.capture_keyframes(1.0, &steps) {
        robot_exit::fail(robot, &format!("run {frames} frames: {err}"));
    }
}

pub(crate) fn color_distance(a: (u8, u8, u8), b: (u8, u8, u8)) -> f32 {
    let dr = a.0 as f32 - b.0 as f32;
    let dg = a.1 as f32 - b.1 as f32;
    let db = a.2 as f32 - b.2 as f32;
    (dr * dr + dg * dg + db * db).sqrt()
}

pub(crate) fn to_rgb8(color: Color) -> (u8, u8, u8) {
    (
        (color.r() * 255.0) as u8,
        (color.g() * 255.0) as u8,
        (color.b() * 255.0) as u8,
    )
}

pub(crate) fn logical_sampler(shot: &RobotScreenshot) -> impl Fn(f32, f32) -> (u8, u8, u8) + '_ {
    let scale = shot.width as f32 / shot.logical_width;
    move |lx: f32, ly: f32| -> (u8, u8, u8) {
        let px = (lx * scale).round().clamp(0.0, shot.width as f32 - 1.0) as u32;
        let py = (ly * scale).round().clamp(0.0, shot.height as f32 - 1.0) as u32;
        let idx = ((py * shot.width + px) * 4) as usize;
        (shot.pixels[idx], shot.pixels[idx + 1], shot.pixels[idx + 2])
    }
}
