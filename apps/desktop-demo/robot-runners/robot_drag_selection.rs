use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use cranpose::{RobotScreenshot, SemanticElement};
use cranpose_testing::{find_button, find_in_semantics, find_text};
use desktop_app::app;
use image::RgbaImage;

use crate::{robot_exit, robot_handle_probe, robot_launch, text_input_robot_helpers};

type SelectedEditable = ((f32, f32, f32, f32), (usize, usize));

pub(crate) fn main() {
    env_logger::init();
    println!("=== Click-Drag Selection Test ===\n");
    let shot_dir = PathBuf::from(
        std::env::var("ROBOT_SHOT_DIR").unwrap_or_else(|_| "target/drag-selection".to_string()),
    );
    std::fs::create_dir_all(&shot_dir).expect("create screenshot directory");

    robot_launch::launch("Drag Selection Test", 600, 400)
        .with_test_driver(move |robot| {
            robot_exit::arm_timeout(60);

            std::thread::sleep(Duration::from_millis(300));
            println!("✓ App ready\n");

            println!("--- Step 1: Switch to Text Input Tab ---");
            if text_input_robot_helpers::open_text_input_tab(&robot) {
                println!("✓ Clicked Text Input tab\n");
            } else {
                println!("✗ FAIL: Could not find Text Input tab");
                let _ = robot.exit();
                return;
            }

            println!("--- Step 2: Find text field ---");
            if let Some((field_x, field_y, field_w, field_h)) =
                text_input_robot_helpers::wait_for_in_semantics(&robot, |robot| {
                    find_in_semantics(robot, |elem| find_text(elem, "Type here..."))
                })
            {
                println!("✓ Found text field at ({field_x:.0}, {field_y:.0})\n");

                println!("--- Step 3: Add text ---");
                for _ in 0..5 {
                    if let Some((x, y, w, h)) =
                        find_in_semantics(&robot, |elem| find_button(elem, "Add !"))
                    {
                        let cx = x + w / 2.0;
                        let cy = y + h / 2.0;
                        let _ = robot.mouse_move(cx, cy);
                        std::thread::sleep(Duration::from_millis(20));
                        let _ = robot.mouse_down();
                        std::thread::sleep(Duration::from_millis(20));
                        let _ = robot.mouse_up();
                        std::thread::sleep(Duration::from_millis(30));
                    }
                }
                std::thread::sleep(Duration::from_millis(200));
                println!("✓ Added text\n");

                println!("--- Step 4: Click-drag selection ---");

                let start_x = field_x + field_w - 10.0;
                let end_x = field_x + 10.0;
                let center_y = field_y + field_h / 2.0;

                let _ = robot.mouse_move(start_x, center_y);
                std::thread::sleep(Duration::from_millis(50));

                let _ = robot.mouse_down();
                std::thread::sleep(Duration::from_millis(50));

                let focused = robot.has_focused_text_field().unwrap_or(false);
                println!("  • Field focused (has_focused_field): {focused}");
                if !focused {
                    println!("    (Note: app-thread focus query returned false)");
                }

                for step in 1..=3 {
                    let t = step as f32 / 3.0;
                    let drag_x = start_x + (end_x - start_x) * t;
                    let _ = robot.mouse_move(drag_x, center_y);
                    std::thread::sleep(Duration::from_millis(50));
                }
                println!("  • Dragged across text");

                let _ = robot.mouse_up();
                std::thread::sleep(Duration::from_millis(100));

                let still_focused = robot.has_focused_text_field().unwrap_or(false);
                println!("  • Still focused after drag (has_focused_field): {still_focused}");
                if !still_focused {
                    println!("    (Note: app-thread focus query returned false)");
                }

                let semantics = robot.get_semantics().expect("selection semantics");
                let (selected_bounds, mouse_selection) = selected_editable(&semantics)
                    .expect("mouse drag must publish a non-collapsed text selection");
                let mouse_shot = robot.screenshot().expect("desktop mouse selection frame");
                let (mouse_start_px, mouse_end_px) =
                    count_blue_handle_bands(&mouse_shot, selected_bounds);
                assert_eq!(
                    (mouse_start_px, mouse_end_px),
                    (0, 0),
                    "mouse drag selection {mouse_selection:?} must not render touch handles"
                );

                verify_touch_handle_drag(&robot, &shot_dir, field_x, field_w, center_y);

                println!("\n✓ PASS: Click-drag selection test completed");
                let _ = robot.exit();
            } else {
                println!("✗ FAIL: Could not find text field after waiting for semantics");
                let _ = robot.exit();
            }
        })
        .run(|| {
            app::combined_app_with_initial_tab(Some(app::DemoTab::Counter));
        });
}

fn verify_touch_handle_drag(
    robot: &cranpose::Robot,
    shot_dir: &Path,
    field_x: f32,
    field_w: f32,
    center_y: f32,
) {
    // Double-tap-and-drag via touch from past the text end across
    // "Type here...!!!!!" to select the whole text and raise both touch
    // handles with ample width for two leftward moves.
    let start_x = field_x + field_w * 0.5;
    let end_x = field_x + 10.0;
    let _ = robot.drag(start_x, center_y, start_x, center_y);
    std::thread::sleep(Duration::from_millis(120));
    robot
        .touch_down(start_x, center_y)
        .expect("touch down to start double-tap drag selection");
    std::thread::sleep(Duration::from_millis(30));
    for step in 1..=3 {
        let t = step as f32 / 3.0;
        robot
            .touch_move(start_x + (end_x - start_x) * t, center_y)
            .expect("touch drag across field to select full text");
        std::thread::sleep(Duration::from_millis(30));
    }
    robot
        .touch_up(end_x, center_y)
        .expect("touch up after touch drag selection");
    std::thread::sleep(Duration::from_millis(150));

    let semantics = robot.get_semantics().expect("touch selection semantics");
    let (selected_bounds, selection) = selected_editable(&semantics)
        .expect("touch drag must publish a non-collapsed text selection");
    let shot = robot.screenshot().expect("touch handle proof frame");
    save(&shot, shot_dir, "touch-selection-handles");
    let (start_handle_pixels, end_handle_pixels) = count_blue_handle_bands(&shot, selected_bounds);
    println!(
        "  • Selection {selection:?}, start/end handle pixels: {start_handle_pixels}/{end_handle_pixels}"
    );
    assert!(
        start_handle_pixels >= 8 && end_handle_pixels >= 8,
        "touch pointer selection must render both handles; found {start_handle_pixels}/{end_handle_pixels} solid-blue pixels"
    );

    let end_handle = lower_handle_center(&shot, selected_bounds)
        .expect("rendered end handle must have a measurable blue dot");
    let before = normalized(selection);
    let drag_targets = [
        (end_handle.0 - 28.0).max(selected_bounds.0 + 16.0),
        (end_handle.0 - 56.0).max(selected_bounds.0 + 8.0),
    ];
    println!(
        "  • Touch-grabbing end handle at ({:.1}, {:.1})",
        end_handle.0, end_handle.1
    );
    robot
        .touch_down(end_handle.0, end_handle.1)
        .expect("touch down on end handle");
    let mut previous = before;
    let mut last_handle_x = end_handle.0;
    for (index, drag_x) in drag_targets.into_iter().enumerate() {
        robot
            .touch_move(drag_x, end_handle.1)
            .expect("direct touch handle move");
        robot
            .wait_for_present_frame()
            .expect("present direct touch handle frame");
        let moved_shot = robot
            .screenshot()
            .expect("rendered touch handle-drag input frame");
        save(
            &moved_shot,
            shot_dir,
            &format!("touch-handle-direct-follow-{index}"),
        );
        let moved_semantics = robot.get_semantics().expect("moved selection semantics");
        let (moved_bounds, moved_selection) = selected_editable(&moved_semantics)
            .expect("touch handle drag must preserve a range selection");
        let after = normalized(moved_selection);
        assert_eq!(
            after.0, before.0,
            "dragging the end handle must keep the opposite endpoint fixed"
        );
        assert!(
            after.1 < previous.1,
            "each delivered touch handle move must advance its endpoint: {previous:?} → {after:?}"
        );
        let moved_handle = lower_handle_center(&moved_shot, moved_bounds)
            .expect("moved end handle must remain measurable");
        assert!(
            (moved_handle.0 - drag_x).abs() <= 34.0,
            "end handle did not follow the finger in input frame {index}: pointer={drag_x:.1}, handle={:.1}",
            moved_handle.0
        );
        previous = after;
        last_handle_x = moved_handle.0;
    }
    robot
        .touch_up(drag_targets[1], end_handle.1)
        .expect("release touch end handle");
    println!(
        "  • Endpoint {:?} → {:?}, handle x={:.1} (pointer x={:.1})",
        before, previous, last_handle_x, drag_targets[1]
    );
}

fn normalized(selection: (usize, usize)) -> (usize, usize) {
    (selection.0.min(selection.1), selection.0.max(selection.1))
}

// The "Type here..." field in apps/desktop-demo has 12 dp padding around its
// single text line, so glyphs and the selection highlight stay inside
// [y + 12, y + height - 12]. Handle dots (radius 8 dp, 2 dp line overlap)
// extend 14 dp above line_top and below line_bottom; probing only those
// outside-the-line bands avoids counting anti-aliased glyph edges on the blue
// selection highlight while still capturing both handle dots.
const FIELD_PADDING: f32 = 12.0;
const LINE_CLEARANCE: f32 = 2.0;
const DOT_BAND_REACH: f32 = 15.0;

struct HandleBandGeometry {
    sx: f32,
    sy: f32,
    xs: std::ops::Range<usize>,
    top: usize,
    upper_end: usize,
    lower_start: usize,
    bottom: usize,
}

fn handle_band_geometry(shot: &RobotScreenshot, rect: (f32, f32, f32, f32)) -> HandleBandGeometry {
    let sx = shot.width as f32 / shot.logical_width.max(1.0);
    let sy = shot.height as f32 / shot.logical_height.max(1.0);
    let (x, y, width, height) = rect;
    let line_top = y + FIELD_PADDING;
    let line_bottom = (y + height - FIELD_PADDING).max(line_top);
    let left = ((x - 8.0).max(0.0) * sx) as usize;
    let right = (((x + width + 8.0) * sx) as usize).min(shot.width as usize);
    let clamp_y = |v: f32| ((v.max(0.0) * sy) as usize).min(shot.height as usize);
    HandleBandGeometry {
        sx,
        sy,
        xs: left..right,
        top: clamp_y(line_top - DOT_BAND_REACH),
        upper_end: clamp_y(line_top - LINE_CLEARANCE),
        lower_start: clamp_y(line_bottom + LINE_CLEARANCE),
        bottom: clamp_y(line_bottom + DOT_BAND_REACH),
    }
}

fn lower_handle_center(shot: &RobotScreenshot, rect: (f32, f32, f32, f32)) -> Option<(f32, f32)> {
    let bands = handle_band_geometry(shot, rect);
    robot_handle_probe::lower_band_center(
        shot,
        bands.sx,
        bands.sy,
        bands.xs,
        bands.lower_start..bands.bottom,
        robot_handle_probe::is_blue_handle,
    )
}

fn selected_editable(elements: &[SemanticElement]) -> Option<SelectedEditable> {
    for element in elements {
        if element.editable_text {
            if let Some(selection) = element.text_selection {
                if selection.0 != selection.1 {
                    let bounds = element.bounds;
                    return Some(((bounds.x, bounds.y, bounds.width, bounds.height), selection));
                }
            }
        }
        if let Some(found) = selected_editable(&element.children) {
            return Some(found);
        }
    }
    None
}

fn count_blue_handle_bands(shot: &RobotScreenshot, rect: (f32, f32, f32, f32)) -> (usize, usize) {
    let bands = handle_band_geometry(shot, rect);
    robot_handle_probe::count_upper_lower_bands(
        shot,
        bands.xs,
        bands.top..bands.bottom,
        bands.upper_end,
        bands.lower_start,
        robot_handle_probe::is_blue_handle,
    )
}

fn save(shot: &RobotScreenshot, dir: &Path, name: &str) {
    let image = RgbaImage::from_raw(shot.width, shot.height, shot.pixels.clone())
        .expect("screenshot buffer");
    let path = dir.join(format!("{name}.png"));
    image.save(&path).expect("save screenshot");
    println!("saved {}", path.display());
}
