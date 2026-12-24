use std::{cell::Cell, rc::Rc};

use cranpose::{
    AppLauncher,
    embedded_view::{EmbeddedView, EmbeddedViewError},
    prelude::*,
};

use crate::gpu_support::draw_until_settled;

/// Draws until the view has nothing left to draw. A frame skips a shape
/// whose pipeline still compiles, and the view draws again once it lands.
fn draw_settled(view: &mut EmbeddedView, pixels: &mut Vec<u8>) {
    assert!(view.draw(pixels).expect("first frame"));
    draw_until_settled(view, |view| view.draw(pixels).expect("follow-up frame"));
}

#[test]
fn resizing_a_small_host_matches_a_component_created_at_its_final_size() {
    fn content() {
        Column(
            Modifier::empty()
                .fill_max_size()
                .background(Color(1.0, 0.0, 0.0, 1.0))
                .padding(4.0),
            ColumnSpec::default().vertical_arrangement(LinearArrangement::spaced_by(4.0)),
            || {
                Spacer(
                    Modifier::empty()
                        .width(16.0)
                        .height(8.0)
                        .background(Color(0.0, 1.0, 0.0, 1.0)),
                );
                Spacer(
                    Modifier::empty()
                        .width(16.0)
                        .height(8.0)
                        .background(Color(0.0, 0.0, 1.0, 1.0)),
                );
            },
        );
    }
    let mut resized = AppLauncher::new()
        .create_embedded_view(1, 1, 1.0, content)
        .expect("small");
    resized.resize(64, 48, 2.0).expect("resize");
    let mut fresh = AppLauncher::new()
        .create_embedded_view(64, 48, 2.0, content)
        .expect("fresh");
    let mut before = Vec::new();
    let mut after = Vec::new();
    draw_settled(&mut resized, &mut before);
    draw_settled(&mut fresh, &mut after);
    assert_eq!(before, after);
    assert_eq!(&after[..4], &[255, 0, 0, 255]);
    let green = (10 * 64 + 10) * 4;
    assert_eq!(&after[green..green + 4], &[0, 255, 0, 255]);
}

#[test]
fn host_driven_frames_resize_suspend_and_reject_invalid_dimensions() {
    let mut view = AppLauncher::new()
        .create_embedded_view(64, 48, 2.0, || {
            Spacer(
                Modifier::empty()
                    .fill_max_size()
                    .background(Color(1.0, 0.0, 0.0, 1.0)),
            );
        })
        .expect("GPU embedded component");
    let mut pixels = Vec::new();
    draw_settled(&mut view, &mut pixels);
    assert_eq!(pixels.len(), 64 * 48 * 4);
    assert_eq!(&pixels[..4], &[255, 0, 0, 255]);
    assert!(!view.draw(&mut pixels).expect("unchanged component"));
    view.resize(80, 60, 2.0).expect("native resize");
    assert!(view.draw(&mut pixels).expect("resized frame"));
    assert_eq!(pixels.len(), 80 * 60 * 4);
    assert_eq!(view.shell().viewport_size(), (40.0, 30.0));
    view.set_visible(false);
    assert!(!view.draw(&mut pixels).expect("hidden view"));
    view.set_visible(true);
    assert!(view.draw(&mut pixels).expect("resumed view"));
    assert!(matches!(
        view.resize(0, 60, 1.0),
        Err(EmbeddedViewError::InvalidSize { .. })
    ));
    assert!(matches!(
        view.resize(80, 60, f32::NAN),
        Err(EmbeddedViewError::InvalidSize { .. })
    ));
    assert_eq!(view.pixel_size(), (80, 60));
}

// A view of three labels on one ground over a mark whose colour `on` picks.
fn marked_view(on: bool) -> (EmbeddedView, Rc<Cell<Option<MutableState<bool>>>>) {
    let state = Rc::new(Cell::new(None));
    let shared = Rc::clone(&state);
    let view = AppLauncher::new()
        .create_embedded_view(160, 120, 1.0, move || {
            let blink = rememberMutableStateOf(move || on);
            shared.set(Some(blink));
            Column(
                Modifier::empty()
                    .fill_max_size()
                    .background(Color(0.1, 0.1, 0.2, 1.0)),
                ColumnSpec::default(),
                move || {
                    for label in ["one", "two", "three"] {
                        Text(label, Modifier::empty(), TextStyle::default());
                    }
                    let color = if blink.get() {
                        Color(1.0, 1.0, 1.0, 1.0)
                    } else {
                        Color(0.0, 0.5, 0.0, 1.0)
                    };
                    Spacer(Modifier::empty().width(4.0).height(16.0).background(color));
                },
            );
        })
        .expect("GPU embedded component");
    (view, state)
}

#[test]
fn a_blinking_mark_redraws_only_its_part_of_the_view() {
    const MARK_PIXELS: u64 = 4 * 16;
    let (mut view, state) = marked_view(false);
    let mut pixels = Vec::new();
    draw_settled(&mut view, &mut pixels);
    let expected = [true, false].map(|on| {
        let (mut fresh, _) = marked_view(on);
        let mut pixels = Vec::new();
        draw_settled(&mut fresh, &mut pixels);
        pixels
    });
    let blink = state.get().expect("the content ran");
    for step in 0..6 {
        let on = step % 2 == 0;
        blink.set(on);
        assert!(view.draw(&mut pixels).expect("frame"), "step {step}");
        assert!(pixels == expected[usize::from(!on)], "step {step}");
        let stats = view.shell().renderer().last_frame_stats().expect("stats");
        assert_eq!(stats.pass_count, 1, "step {step}: {stats:?}");
        assert!(
            stats.repainted_pixels <= 4 * MARK_PIXELS,
            "step {step}: {stats:?}"
        );
    }
}
