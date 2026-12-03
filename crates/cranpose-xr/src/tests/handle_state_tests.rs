// Per-hand handle state: hover, press under drag slop, carry, resize, release, and independence
// between the left and right hands.

use super::tests::{Frames, MOVABLE, RESIZABLE, aim_at, corner_aim, handle_aim};
use crate::{
    Hand, HandleState, Pose, SpatialMoveEventType, SpatialResizeEventType, XrFrame, aim::Aim,
    pointer::DRAG_SLOP, space::PanelSlot,
};

fn aims_for(hand: Hand, aim: Option<Aim>) -> [Option<Aim>; 2] {
    match hand {
        Hand::Left => [aim, None],
        Hand::Right => [None, aim],
    }
}

fn other(hand: Hand) -> Hand {
    match hand {
        Hand::Left => Hand::Right,
        Hand::Right => Hand::Left,
    }
}

#[test]
fn xr_frame_handle_returns_each_hand_and_is_held_distinguishes_hover() {
    let empty = XrFrame::default();
    assert_eq!(empty.handle(Hand::Left), None);
    assert_eq!(empty.handle(Hand::Right), None);

    let frame = XrFrame {
        left_handle: Some(HandleState::Hovered),
        right_handle: Some(HandleState::Pressed),
        ..XrFrame::default()
    };
    assert_eq!(frame.handle(Hand::Left), Some(HandleState::Hovered));
    assert_eq!(frame.handle(Hand::Right), Some(HandleState::Pressed));

    assert!(!HandleState::Hovered.is_held());
    assert!(HandleState::Pressed.is_held());
    assert!(HandleState::Carrying.is_held());
    assert!(HandleState::Resizing.is_held());
}

#[test]
fn move_handle_reports_hover_press_under_slop_carry_and_release_for_each_hand() {
    for hand in Hand::BOTH {
        let mut frames = Frames::default();
        let idx = hand.index();
        let other_idx = other(hand).index();

        // Pointing away reports None for both hands
        frames.update(
            aims_for(hand, aim_at([0.0; 3], [0.0, 2.0, -1.0], 0.0)),
            &[MOVABLE],
        );
        assert_eq!(frames.pointer.handle_states(), [None, None]);

        // Let the aim filter settle onto the move handle; only that hand reports Hovered
        for _ in 0..30 {
            frames.update(aims_for(hand, handle_aim(&MOVABLE, 0.0, 0.0)), &[MOVABLE]);
        }
        assert_eq!(
            frames.pointer.handle_states()[idx],
            Some(HandleState::Hovered)
        );
        assert_eq!(frames.pointer.handle_states()[other_idx], None);

        // Pulling the trigger reports Pressed immediately, before drag slop is crossed
        frames.update(aims_for(hand, handle_aim(&MOVABLE, 0.0, 1.0)), &[MOVABLE]);
        assert_eq!(
            frames.pointer.handle_states()[idx],
            Some(HandleState::Pressed)
        );
        assert_eq!(frames.pointer.handle_states()[other_idx], None);
        assert!(frames.pointer.moves().is_empty());

        // Stray within drag slop stays Pressed and emits no move event
        for step in 0..10 {
            let stray = 0.005 * (step % 2) as f32;
            frames.update(aims_for(hand, handle_aim(&MOVABLE, stray, 1.0)), &[MOVABLE]);
            assert_eq!(
                frames.pointer.handle_states()[idx],
                Some(HandleState::Pressed)
            );
            assert!(frames.pointer.moves().is_empty());
        }

        // Releasing before drag slop returns to Hovered without any move event
        frames.update(aims_for(hand, handle_aim(&MOVABLE, 0.0, 0.0)), &[MOVABLE]);
        assert_eq!(
            frames.pointer.handle_states()[idx],
            Some(HandleState::Hovered)
        );
        assert!(frames.pointer.moves().is_empty());

        // Pulling again and dragging past DRAG_SLOP transitions Pressed -> Carrying
        frames.update(aims_for(hand, handle_aim(&MOVABLE, 0.0, 1.0)), &[MOVABLE]);
        assert_eq!(
            frames.pointer.handle_states()[idx],
            Some(HandleState::Pressed)
        );
        let past_slop = (DRAG_SLOP + 10.0) / 1000.0;
        frames.update(
            aims_for(hand, handle_aim(&MOVABLE, past_slop, 1.0)),
            &[MOVABLE],
        );
        assert_eq!(
            frames.pointer.handle_states()[idx],
            Some(HandleState::Carrying)
        );
        assert!(
            frames
                .pointer
                .moves()
                .iter()
                .any(|step| step.event_type == SpatialMoveEventType::Start)
        );

        // Losing the controller drops the carry and clears the handle state
        frames.update([None, None], &[MOVABLE]);
        assert_eq!(frames.pointer.handle_states(), [None, None]);
        assert!(
            frames
                .pointer
                .moves()
                .iter()
                .any(|step| step.event_type == SpatialMoveEventType::End)
        );
    }
}

#[test]
fn resize_handle_reports_hover_press_under_slop_resizing_and_release_for_each_hand() {
    for hand in Hand::BOTH {
        let mut frames = Frames::default();
        let idx = hand.index();
        let other_idx = other(hand).index();

        frames.update(
            aims_for(hand, corner_aim(&RESIZABLE, [0.0; 2], 0.0)),
            &[RESIZABLE],
        );
        assert_eq!(
            frames.pointer.handle_states()[idx],
            Some(HandleState::Hovered)
        );
        assert_eq!(frames.pointer.handle_states()[other_idx], None);

        // Trigger down on corner handle reports Pressed before drag slop
        frames.update(
            aims_for(hand, corner_aim(&RESIZABLE, [0.0; 2], 1.0)),
            &[RESIZABLE],
        );
        assert_eq!(
            frames.pointer.handle_states()[idx],
            Some(HandleState::Pressed)
        );
        assert!(frames.pointer.resizes().is_empty());

        // Small jitter under slop stays Pressed
        for _ in 0..10 {
            frames.update(
                aims_for(hand, corner_aim(&RESIZABLE, [0.004, -0.004], 1.0)),
                &[RESIZABLE],
            );
            assert_eq!(
                frames.pointer.handle_states()[idx],
                Some(HandleState::Pressed)
            );
            assert!(frames.pointer.resizes().is_empty());
        }

        // Moving the ray past drag slop starts resizing
        let mut started = false;
        for _ in 0..150 {
            frames.update(
                aims_for(hand, corner_aim(&RESIZABLE, [0.12, -0.06], 1.0)),
                &[RESIZABLE],
            );
            if frames
                .pointer
                .resizes()
                .iter()
                .any(|step| step.event_type == SpatialResizeEventType::Start)
            {
                started = true;
                break;
            }
        }
        assert!(started, "corner drag should cross slop and start resize");
        assert_eq!(
            frames.pointer.handle_states()[idx],
            Some(HandleState::Resizing)
        );
        assert_eq!(frames.pointer.handle_states()[other_idx], None);

        // Releasing clears Resizing
        frames.update(
            aims_for(hand, aim_at([0.0; 3], [0.0, 2.0, -1.0], 0.0)),
            &[RESIZABLE],
        );
        assert_eq!(frames.pointer.handle_states(), [None, None]);
    }
}

#[test]
fn two_hands_track_independent_handle_states_across_panels() {
    let left_panel = PanelSlot {
        id: 1,
        pose: Pose::at([-0.8, 0.0, -1.0]),
        ..MOVABLE
    };
    let right_panel = PanelSlot {
        id: 2,
        pose: Pose::at([0.8, 0.0, -1.0]),
        ..RESIZABLE
    };
    let panels = [left_panel, right_panel];
    let mut frames = Frames::default();

    // Left hovers move handle of panel 1; right hovers resize handle of panel 2
    frames.update(
        [
            handle_aim(&left_panel, 0.0, 0.0),
            corner_aim(&right_panel, [0.0; 2], 0.0),
        ],
        &panels,
    );
    assert_eq!(
        frames.pointer.handle_states(),
        [Some(HandleState::Hovered), Some(HandleState::Hovered)]
    );

    // Left presses and carries panel 1 while right keeps hovering panel 2
    frames.update(
        [
            handle_aim(&left_panel, 0.0, 1.0),
            corner_aim(&right_panel, [0.0; 2], 0.0),
        ],
        &panels,
    );
    assert_eq!(
        frames.pointer.handle_states(),
        [Some(HandleState::Pressed), Some(HandleState::Hovered)]
    );

    let past_slop = (DRAG_SLOP + 10.0) / 1000.0;
    frames.update(
        [
            handle_aim(&left_panel, past_slop, 1.0),
            corner_aim(&right_panel, [0.0; 2], 1.0),
        ],
        &panels,
    );
    assert_eq!(
        frames.pointer.handle_states(),
        [Some(HandleState::Carrying), Some(HandleState::Pressed)]
    );

    // A hand pressing panel content reports None while the other hand keeps carrying
    for _ in 0..30 {
        frames.update(
            [
                handle_aim(&left_panel, past_slop, 1.0),
                aim_at([0.0; 3], [0.8, 0.0, -1.0], 0.0),
            ],
            &panels,
        );
    }
    frames.update(
        [
            handle_aim(&left_panel, past_slop, 1.0),
            aim_at([0.0; 3], [0.8, 0.0, -1.0], 1.0),
        ],
        &panels,
    );
    assert_eq!(
        frames.pointer.handle_states(),
        [Some(HandleState::Carrying), None]
    );
}
