// Each draw of a frame's passes counts the one reason it starts a draw of
// its own, so the reasons of a frame add up to its draws, and counts each
// state it sets anew. A label that lies over its card and under the card's
// dot breaks the shapes' draws by kind.

use std::cell::Cell;

use cranpose_core::{MutableState, debug_toggles::set_debug_toggle};
use cranpose_render_wgpu::FrameDamage;
use cranpose_ui::text::{SpanStyle, TextUnit};
use support::page::*;

use crate::support;

const SIZE: [u32; 2] = [200, 56];
const CARDS: u32 = 4;

#[composable]
fn Cards() {
    FramePage(SIZE[0], SIZE[1], Color(0.1, 0.1, 0.2, 1.0), || {
        for index in 0..CARDS {
            let x = 8.0 + index as f32 * 48.0;
            Box(
                rect_modifier([x, 8.0, 40.0, 40.0]).background(Color(0.9, 0.9, 0.8, 1.0)),
                BoxSpec::default(),
                || {
                    Text(
                        "card",
                        rect_modifier([4.0, 4.0, 32.0, 12.0]),
                        TextStyle::from_span_style(SpanStyle {
                            color: Some(Color(0.05, 0.05, 0.1, 1.0)),
                            font_size: TextUnit::Sp(10.0),
                            ..Default::default()
                        }),
                    );
                    Box(
                        rect_modifier([4.0, 10.0, 8.0, 8.0]).background(Color(1.0, 0.0, 0.0, 1.0)),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        }
    });
}

#[test]
fn the_reasons_the_draws_of_a_frame_start_add_up_to_its_draws() {
    let Some((_, stats)) =
        support::warm_app_frame_toggled(Cards, SIZE[0], SIZE[1], Some("CRANPOSE_GPU_STATS"))
    else {
        return;
    };
    let breaks = stats.batch_breaks;
    let reasons = [
        breaks.first,
        breaks.kind,
        breaks.state,
        breaks.unchanged,
        breaks.untracked,
    ];
    assert_eq!(
        reasons.iter().sum::<u32>(),
        stats.draw_calls,
        "every draw counts one reason: {breaks:?}"
    );
    assert!(
        breaks.first >= 1,
        "a pass starts with a first draw: {breaks:?}"
    );
    assert!(
        breaks.kind >= 1,
        "the labels between the cards and their dots break the shapes: {breaks:?}"
    );
    let states = [
        breaks.pipeline,
        breaks.bind_group,
        breaks.scissor,
        breaks.uniform,
        breaks.buffers,
    ];
    assert!(
        states
            .iter()
            .all(|&count| count <= stats.draw_calls - breaks.first),
        "a state counts a draw past the first of its pass at most once: {breaks:?}"
    );
    assert!(
        breaks.bind_group >= 1,
        "the text's glyph atlas and the cards' shape tables bind apart: {breaks:?}"
    );
}

const LABELS_SIZE: [u32; 2] = [720, 64];
const LABELS: u32 = 6;

thread_local! {
    static STEP: Cell<Option<MutableState<u32>>> = const { Cell::new(None) };
}

// Labels far apart, whose fills and texts change with each step.
#[composable]
fn ChangingLabels() {
    let step = cranpose_core::rememberMutableStateOf(|| 0u32);
    STEP.set(Some(step));
    FramePage(
        LABELS_SIZE[0],
        LABELS_SIZE[1],
        Color(0.1, 0.1, 0.2, 1.0),
        move || {
            for index in 0..LABELS {
                let step = step.get();
                let shade = 0.5 + 0.1 * (step % 4) as f32;
                Box(
                    rect_modifier([8.0 + index as f32 * 120.0, 8.0, 48.0, 32.0])
                        .background(Color(shade, 0.9, 0.8, 1.0)),
                    BoxSpec::default(),
                    move || {
                        Text(
                            format!("{index}{step}"),
                            rect_modifier([4.0, 4.0, 40.0, 20.0]),
                            TextStyle::from_span_style(SpanStyle {
                                color: Some(Color(0.05, 0.05, 0.1, 1.0)),
                                font_size: TextUnit::Sp(14.0),
                                ..Default::default()
                            }),
                        );
                    },
                );
            }
        },
    );
}

// The parts of a page that a frame draws again do not meet. The fills of all of
// them draw first and their texts then, so the kinds do not take turns.
#[test]
fn the_parts_of_a_page_draw_their_fills_together_and_their_texts_together() {
    let [width, height] = LABELS_SIZE;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let Some((_lock, mut shell)) =
        support::app_shell_for(ChangingLabels, width, height, format, |_| {})
    else {
        return;
    };
    let device = shell.renderer().try_device().expect("device").clone();
    let queue = shell
        .renderer()
        .try_queue_for_tests()
        .expect("queue")
        .clone();
    let composed = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
    let whole = composed | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING;
    let [parts, whole] = [composed, whole]
        .map(|usage| support::render_target(&device, width, height, format, usage));
    for step in 0..4u32 {
        let state = STEP.get().expect("the page remembers its step");
        shell.debug_enter_app_context(|| state.set(step));
        shell.update();
        set_debug_toggle("CRANPOSE_GPU_STATS", Some("1"));
        let drawn = support::render_drawn(shell.renderer(), &parts.0, &parts.1);
        set_debug_toggle("CRANPOSE_GPU_STATS", None);
        drawn.expect("the frame renders");
        let stats = shell.renderer().last_frame_stats().expect("statistics");
        support::render_drawn(shell.renderer(), &whole.0, &whole.1).expect("the frame renders");
        let [kept, direct] =
            [&parts, &whole].map(|(texture, _)| support::read_texture(&device, &queue, texture));
        support::assert_same_bytes(&format!("step {step}"), width, &kept, &direct);
        if step == 0 {
            continue;
        }
        let FrameDamage::Part(rects) = stats.damage else {
            panic!("step {step} draws parts of the page: {:?}", stats.damage);
        };
        assert_eq!(rects.rects().len(), LABELS as usize, "step {step}");
        let breaks = stats.batch_breaks;
        assert!(breaks.kind <= 1, "step {step}: {breaks:?}");
    }
}
