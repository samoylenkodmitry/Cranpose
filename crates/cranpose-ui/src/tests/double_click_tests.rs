use std::{cell::RefCell, rc::Rc};

use cranpose_foundation::{
    BasicModifierNodeContext, ModifierNodeChain, PointerButton, PointerButtons, PointerEvent,
    PointerEventKind,
};
use cranpose_ui_graphics::Point;

use crate::{Modifier, collect_modifier_slices};

fn tap_events(x: f32, y: f32, millis: i64) -> [PointerEvent; 2] {
    let pt = Point { x, y };
    let buttons = PointerButtons::new().with(PointerButton::Primary);
    [
        PointerEvent::new(PointerEventKind::Down, pt, pt)
            .with_buttons(buttons)
            .with_time_ms(Some(millis)),
        PointerEvent::new(PointerEventKind::Up, pt, pt)
            .with_buttons(buttons)
            .with_time_ms(Some(millis)),
    ]
}

fn dispatch(chain: &ModifierNodeChain, event: PointerEvent) -> PointerEvent {
    let slices = collect_modifier_slices(chain);
    for handler in slices.pointer_inputs() {
        handler(event.clone());
    }
    event
}

#[test]
fn rapid_double_click_fires_once_and_consumes_second_release() {
    let hits: Rc<RefCell<Vec<Point>>> = Rc::new(RefCell::new(Vec::new()));
    let clicks: Rc<RefCell<usize>> = Rc::new(RefCell::new(0));
    let hits_cb = Rc::clone(&hits);
    let clicks_cb = Rc::clone(&clicks);
    let modifier = Modifier::empty()
        .on_double_click(move |pt| hits_cb.borrow_mut().push(pt))
        .clickable(move |_| *clicks_cb.borrow_mut() += 1);

    let mut chain = ModifierNodeChain::new();
    let mut ctx = BasicModifierNodeContext::new();
    chain.update_from_slice(&modifier.elements(), &mut ctx);

    let [down1, up1] = tap_events(40.0, 20.0, 1_000);
    dispatch(&chain, down1);
    let up1 = dispatch(&chain, up1);
    assert_eq!(hits.borrow().len(), 0);
    assert_eq!(*clicks.borrow(), 1);
    assert!(up1.is_consumed());

    let [down2, up2] = tap_events(42.0, 21.0, 1_150);
    dispatch(&chain, down2);
    let up2 = dispatch(&chain, up2);
    assert_eq!(hits.borrow().as_slice(), &[Point { x: 42.0, y: 21.0 }]);
    assert_eq!(*clicks.borrow(), 1, "double-click suppresses second click");
    assert!(up2.is_consumed());

    // A third tap starts a fresh pair rather than firing again immediately.
    let [down3, up3] = tap_events(42.0, 21.0, 1_250);
    dispatch(&chain, down3);
    dispatch(&chain, up3);
    assert_eq!(hits.borrow().len(), 1);
}

#[test]
fn slow_far_or_dragged_taps_do_not_trigger_double_click() {
    let hits: Rc<RefCell<usize>> = Rc::new(RefCell::new(0));
    let hits_cb = Rc::clone(&hits);
    let modifier = Modifier::empty().on_double_click(move |_| *hits_cb.borrow_mut() += 1);

    let mut chain = ModifierNodeChain::new();
    let mut ctx = BasicModifierNodeContext::new();
    chain.update_from_slice(&modifier.elements(), &mut ctx);

    // Too slow (1000 ms apart).
    for event in tap_events(20.0, 20.0, 1_000) {
        dispatch(&chain, event);
    }
    for event in tap_events(20.0, 20.0, 2_000) {
        dispatch(&chain, event);
    }
    assert_eq!(*hits.borrow(), 0);

    // Too far apart (> slop).
    for event in tap_events(20.0, 20.0, 3_000) {
        dispatch(&chain, event);
    }
    for event in tap_events(160.0, 20.0, 3_100) {
        dispatch(&chain, event);
    }
    assert_eq!(*hits.borrow(), 0);

    // Drag past threshold cancels the tap.
    for event in tap_events(20.0, 20.0, 4_000) {
        dispatch(&chain, event);
    }
    let pt_start = Point { x: 20.0, y: 20.0 };
    let pt_drag = Point { x: 60.0, y: 20.0 };
    dispatch(
        &chain,
        PointerEvent::new(PointerEventKind::Down, pt_start, pt_start).with_time_ms(Some(4_100)),
    );
    dispatch(
        &chain,
        PointerEvent::new(PointerEventKind::Move, pt_drag, pt_drag).with_time_ms(Some(4_100)),
    );
    dispatch(
        &chain,
        PointerEvent::new(PointerEventKind::Up, pt_drag, pt_drag).with_time_ms(Some(4_100)),
    );
    assert_eq!(*hits.borrow(), 0);
}
