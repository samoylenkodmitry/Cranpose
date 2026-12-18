use cranpose_render_common::graph::LayerNode;
use cranpose_ui_graphics::{Brush, Color, Point};

use crate::support;

const WIDTH: u32 = 128;
const HEIGHT: u32 = 96;
const RECORDS: usize = 72;

const RED: Color = Color(0.8, 0.2, 0.2, 1.0);
const GREEN: Color = Color(0.2, 0.7, 0.3, 1.0);

fn pixel_at_record(pixels: &[u8], index: usize) -> [u8; 3] {
    let rect = support::stored_run_rect(index);
    let x = (rect.x + rect.width * 0.5) as usize;
    let y = (rect.y + rect.height * 0.5) as usize;
    let at = (y * WIDTH as usize + x) * 4;
    [pixels[at + 2], pixels[at + 1], pixels[at]]
}

fn is_red(pixel: [u8; 3]) -> bool {
    pixel[0] > 200 && pixel[1] < 160
}

fn is_green(pixel: [u8; 3]) -> bool {
    pixel[1] > 200 && pixel[0] < 160
}

fn background(pixels: &[u8]) -> [u8; 3] {
    let at = ((HEIGHT as usize - 1) * WIDTH as usize + WIDTH as usize - 1) * 4;
    [pixels[at + 2], pixels[at + 1], pixels[at]]
}

#[test]
fn a_stored_run_draws_every_record_the_recording_changed() {
    let mut renderer = match support::headless_renderer() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping run store upload: headless WGPU init failed: {err}");
            return;
        }
    };
    let present = |renderer: &mut support::LockedRenderer, colors: &[Color]| {
        support::present_and_read(
            renderer,
            WIDTH,
            HEIGHT,
            &support::stored_run_graph(WIDTH, HEIGHT, colors),
        )
    };
    let all_red = vec![RED; RECORDS];
    let first = present(&mut renderer, &all_red);
    assert!(is_red(pixel_at_record(&first, 0)));
    assert!(is_red(pixel_at_record(&first, 50)));

    let mut one_green = all_red.clone();
    one_green[50] = GREEN;
    let middle = present(&mut renderer, &one_green);
    assert!(
        is_green(pixel_at_record(&middle, 50)),
        "the recoloured record in the middle of the table must draw green"
    );
    assert!(is_red(pixel_at_record(&middle, 0)));
    assert!(is_red(pixel_at_record(&middle, RECORDS - 1)));

    let mut last_green = all_red.clone();
    last_green[RECORDS - 1] = GREEN;
    let last = present(&mut renderer, &last_green);
    assert!(
        is_red(pixel_at_record(&last, 50)),
        "the middle record must be red again"
    );
    assert!(is_green(pixel_at_record(&last, RECORDS - 1)));

    let mut appended = all_red.clone();
    appended.push(GREEN);
    let longer = present(&mut renderer, &appended);
    assert!(
        is_green(pixel_at_record(&longer, RECORDS)),
        "a record appended past the old table's end must draw"
    );
    assert!(is_red(pixel_at_record(&longer, RECORDS - 1)));

    let shorter = present(&mut renderer, &all_red[..RECORDS - 1]);
    let background = background(&shorter);
    assert_eq!(
        pixel_at_record(&shorter, RECORDS - 1),
        background,
        "a record the recording dropped must not draw from the stale table"
    );
    assert_eq!(pixel_at_record(&shorter, RECORDS), background);
    assert!(is_red(pixel_at_record(&shorter, RECORDS - 2)));
}

/// Every frame recolours another record of a stored run, and some change
/// its length, while the frames before it may still be on the GPU: each
/// frame draws the tables it was recorded with, whether its changes go to a
/// version no frame in flight reads or queue as copies between the frames.
#[test]
fn stored_runs_changed_every_frame_draw_their_own_tables_while_earlier_frames_are_in_flight() {
    const FRAMES: usize = 8;
    type Renderer = fn() -> Result<support::LockedRenderer, String>;
    let renderers: [(&str, Renderer); 2] = [
        ("default uploads", support::headless_renderer),
        ("copied uploads", support::headless_renderer_copying_uploads),
    ];
    for (uploads, renderer) in renderers {
        let mut renderer = match renderer() {
            Ok(renderer) => renderer,
            Err(err) => {
                eprintln!("skipping run store upload: headless WGPU init failed: {err}");
                return;
            }
        };
        let green = |frame: usize| frame * 7 % RECORDS;
        let frames: Vec<Vec<Color>> = (0..FRAMES)
            .map(|frame| {
                let mut colors = vec![RED; RECORDS + frame % 3];
                colors[green(frame)] = GREEN;
                colors
            })
            .collect();
        let presented: Vec<wgpu::Texture> = frames
            .iter()
            .map(|colors| {
                support::present(
                    &mut renderer,
                    WIDTH,
                    HEIGHT,
                    &support::stored_run_graph(WIDTH, HEIGHT, colors),
                )
            })
            .collect();
        for (frame, (colors, texture)) in frames.iter().zip(&presented).enumerate() {
            let pixels = support::read_presented(&renderer, texture);
            for index in 0..colors.len() {
                let pixel = pixel_at_record(&pixels, index);
                let expected = if index == green(frame) {
                    is_green(pixel)
                } else {
                    is_red(pixel)
                };
                assert!(
                    expected,
                    "{uploads}: frame {frame} must draw record {index} as recorded, drew {pixel:?}"
                );
            }
        }
    }
}

#[test]
fn stored_runs_that_take_gradients_after_solid_frames_paint_their_own() {
    const TALL: u32 = 160;
    const PER_RUN: usize = 64;
    const BLUE: Color = Color(0.2, 0.3, 0.9, 1.0);
    let mut renderer = match support::headless_renderer() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping run store upload: headless WGPU init failed: {err}");
            return;
        }
    };
    let present = |renderer: &mut support::LockedRenderer, runs: [Vec<Brush>; 2]| {
        support::present_and_read(
            renderer,
            WIDTH,
            TALL,
            &support::stored_runs_graph_of(WIDTH, TALL, runs),
        )
    };
    let at = |pixels: &[u8], index: usize| {
        let rect = support::stored_run_rect(index);
        let x = (rect.x + rect.width * 0.5) as usize;
        let y = (rect.y + rect.height * 0.5) as usize;
        let at = (y * WIDTH as usize + x) * 4;
        [pixels[at + 2], pixels[at + 1], pixels[at]]
    };
    let gradient = |index: usize, color: Color| {
        let rect = support::stored_run_rect(index);
        Brush::linear_gradient_range(
            vec![color, color],
            Point::new(rect.x, rect.y),
            Point::new(rect.x + rect.width, rect.y),
        )
    };
    let solid = || vec![Brush::solid(RED); PER_RUN];
    // Solid records only: both runs bind the store's empty brush table.
    let first = present(&mut renderer, [solid(), solid()]);
    assert!(is_red(at(&first, 10)) && is_red(at(&first, PER_RUN + 10)));

    let mut green = solid();
    green[10] = gradient(10, GREEN);
    let mut blue = solid();
    blue[10] = gradient(PER_RUN + 10, BLUE);
    let second = present(&mut renderer, [green, blue]);
    assert!(
        is_green(at(&second, 10)),
        "the first run paints its gradient from a brush table of its own"
    );
    let second_blue = at(&second, PER_RUN + 10);
    assert!(
        second_blue[2] > 200 && second_blue[1] < 160,
        "the second run paints its own gradient, not the first's: {second_blue:?}"
    );
    assert!(is_red(at(&second, 0)) && is_red(at(&second, PER_RUN)));
}

// Runs whose recordings change most of their records every frame draw from
// the frame arena after two such frames, all of them in a shared draw, and
// go back to their own tables once frames leave their recordings as they
// were. Every frame draws each record as recorded, with partial frames
// keeping what the frames before drew.
#[test]
fn runs_recorded_anew_every_frame_share_a_draw_until_they_settle() {
    const RUNS: usize = 8;
    const PER_RUN: usize = 64;
    const TALL: u32 = 590;
    type Renderer = fn() -> Result<support::LockedRenderer, String>;
    let renderers: [(&str, Renderer); 2] = [
        ("default uploads", support::headless_renderer),
        ("copied uploads", support::headless_renderer_copying_uploads),
    ];
    let green = |frame: usize, run: usize| (frame * 5 + run) % PER_RUN;
    // Every record of a run moves its color one place each frame.
    let colors = |frame: usize, run: usize| {
        (0..PER_RUN)
            .map(|index| {
                if index == green(frame, run) {
                    Brush::solid(GREEN)
                } else {
                    Brush::solid(Color(
                        0.8,
                        0.2 + 0.001 * ((index + frame) % 7) as f32,
                        0.2,
                        1.0,
                    ))
                }
            })
            .collect::<Vec<_>>()
    };
    let graph = |frames: [usize; RUNS]| {
        support::stored_runs_graph_of::<RUNS>(
            WIDTH,
            TALL,
            std::array::from_fn(|run| colors(frames[run], run)),
        )
    };
    let runs = u32::try_from(RUNS).expect("eight runs");
    for (uploads, renderer) in renderers {
        let mut renderer = match renderer() {
            Ok(renderer) => renderer,
            Err(err) => {
                eprintln!("skipping run store upload: headless WGPU init failed: {err}");
                return;
            }
        };
        let mut present = |graph: &LayerNode, frames: [usize; RUNS], label: &str| {
            let pixels = support::present_and_read(&mut renderer, WIDTH, TALL, graph);
            for (run, &frame) in frames.iter().enumerate() {
                for index in 0..PER_RUN {
                    let pixel = pixel_at_record(&pixels, run * PER_RUN + index);
                    let drawn = if index == green(frame, run) {
                        is_green(pixel)
                    } else {
                        is_red(pixel)
                    };
                    assert!(
                        drawn,
                        "{uploads}, {label}: run {run} must draw record {index} of frame \
                         {frame}, drew {pixel:?}"
                    );
                }
            }
            renderer
                .last_frame_stats()
                .expect("frame statistics")
                .draw_calls
        };
        let draws: Vec<u32> = (0..5)
            .map(|frame| present(&graph([frame; RUNS]), [frame; RUNS], "recorded anew"))
            .collect();
        assert!(
            draws.iter().all(|&count| count < runs),
            "{uploads}: runs recorded anew every frame share the arena's draws from frame 0: {draws:?}"
        );
        // All runs but the last keep their recordings from here on: once seen
        // unchanged they promote to their own retained tables.
        let mut settled = graph([4; RUNS]);
        let mut settled_draws = Vec::new();
        for frame in 5..10 {
            let mut frames = [4; RUNS];
            frames[RUNS - 1] = frame;
            settled.children[RUNS - 1] = graph(frames).children.swap_remove(RUNS - 1);
            settled_draws.push(present(&settled, frames, "settled"));
        }
        let max_settled = settled_draws.iter().copied().max().unwrap_or(0);
        assert!(
            max_settled >= runs,
            "{uploads}: settled runs must promote to stored tables: {settled_draws:?}"
        );
        present(
            &graph([10; RUNS]),
            [10; RUNS],
            "changed once after settling",
        );
        // Changing every frame again after settling drops them back to the arena.
        let resumed: Vec<u32> = (11..16)
            .map(|frame| present(&graph([frame; RUNS]), [frame; RUNS], "volatile again"))
            .collect();
        assert!(
            resumed[4] < max_settled,
            "{uploads}: runs changing every frame after settling return to arena draws: {resumed:?}"
        );
    }
}

fn folded_plain_runs_scene() -> LayerNode {
    use cranpose_render_common::graph::{DrawRunNode, LayerProperties, PrimitivePhase, RenderNode};
    use cranpose_ui_graphics::{
        DrawPrimitive, GraphicsLayer, ProjectiveTransform, Rect, Size, Stroke,
    };

    let make_rect = |rect: Rect, color: Color, stroke: Option<Stroke>| {
        RenderNode::DrawRun(DrawRunNode::new(
            PrimitivePhase::BeforeChildren,
            vec![DrawPrimitive::Rect {
                rect,
                brush: Brush::solid(color),
                stroke,
            }],
        ))
    };
    let rect = |x, y, width, height| Rect {
        x,
        y,
        width,
        height,
    };
    let child_a = LayerNode {
        size: Size::new(30.0, 20.0),
        transform_to_parent: ProjectiveTransform::translation(4.0, 4.0),
        children: vec![make_rect(rect(2.0, 2.0, 20.0, 14.0), RED, None)],
        ..Default::default()
    };
    let child_b = LayerNode {
        size: Size::new(40.0, 20.0),
        transform_to_parent: ProjectiveTransform::translation(40.0, 4.0),
        children: vec![make_rect(rect(0.0, 0.0, 40.0, 20.0), GREEN, None)],
        ..Default::default()
    };
    let child_alpha = LayerNode {
        size: Size::new(30.0, 15.0),
        transform_to_parent: ProjectiveTransform::translation(4.0, 28.0),
        graphics_layer: LayerProperties::from(GraphicsLayer {
            alpha: 0.5,
            ..Default::default()
        }),
        children: vec![make_rect(
            rect(0.0, 0.0, 30.0, 15.0),
            Color(0.0, 0.0, 1.0, 1.0),
            None,
        )],
        ..Default::default()
    };
    let child_stroke = LayerNode {
        size: Size::new(24.0, 20.0),
        transform_to_parent: ProjectiveTransform::translation(36.0, 28.0),
        children: vec![make_rect(
            rect(0.0, 0.0, 20.0, 16.0),
            RED,
            Some(Stroke::new(4.0)),
        )],
        ..Default::default()
    };
    let clip_box = LayerNode {
        size: Size::new(60.0, 55.0),
        transform_to_parent: ProjectiveTransform::translation(10.0, 10.0),
        translated_content_context: true,
        translated_content_offset: Point::new(0.0, 0.0),
        clip_to_bounds: true,
        children: vec![
            RenderNode::Layer(Box::new(child_a)),
            RenderNode::Layer(Box::new(child_b)),
            RenderNode::Layer(Box::new(child_alpha)),
            RenderNode::Layer(Box::new(child_stroke)),
        ],
        ..Default::default()
    };
    LayerNode {
        size: Size::new(WIDTH as f32, HEIGHT as f32),
        children: vec![
            make_rect(
                rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
                Color::WHITE,
                None,
            ),
            RenderNode::Layer(Box::new(clip_box)),
        ],
        ..Default::default()
    }
}

#[test]
fn clipped_snapped_and_stroked_plain_runs_fold_offsets_with_exact_pixels() {
    let mut renderer = match support::headless_renderer() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping clipped plain-fill folding check: {err}");
            return;
        }
    };
    let root = folded_plain_runs_scene();
    let pixels = support::present_and_read(&mut renderer, WIDTH, HEIGHT, &root);
    drop(renderer);
    let rgb = |x: usize, y: usize| {
        let at = (y * WIDTH as usize + x) * 4;
        [pixels[at + 2], pixels[at + 1], pixels[at]]
    };
    assert!(
        is_red(rgb(25, 22)),
        "offset fill with non-zero local rect must draw red at (25, 22): {:?}",
        rgb(25, 22)
    );
    assert!(
        is_green(rgb(60, 22)),
        "clipped fill must draw green inside clip at (60, 22): {:?}",
        rgb(60, 22)
    );
    assert_eq!(
        rgb(75, 22),
        [255, 255, 255],
        "second fill must stay clipped outside x=70"
    );
    let blended = rgb(25, 45);
    assert!(
        blended[2] > 200 && blended[0] > 90 && blended[0] < 210 && blended[0] == blended[1],
        "half-alpha blue fill over white must blend at (25, 45): {blended:?}"
    );
    assert!(
        is_red(rgb(56, 38)),
        "folded stroked top edge must draw red at (56, 38): {:?}",
        rgb(56, 38)
    );
    assert_eq!(
        rgb(56, 46),
        [255, 255, 255],
        "folded stroked rect interior must stay white at (56, 46)"
    );
}
