use std::sync::{Arc, Mutex};

use cranpose_core::{CollectEvents, Composition, MemoryApplier, location_key};
use cranpose_services::{
    DragAndDropBackend, DragAndDropCapabilities, DragAndDropError, DragAndDropServiceEvent,
    DragDataKind, DragHover, DragOperation, DragPosition, DroppedData, IncomingContent,
    OutgoingDragData, clear_drag_and_drop_events, clear_platform_drag_and_drop,
    drag_and_drop_capabilities, drag_and_drop_hover, drag_and_drop_supported,
    observe_drag_and_drop_drops, observe_drag_and_drop_hover, publish_drag_and_drop_event,
    rememberDragAndDropDrops, rememberDragAndDropHover, set_platform_drag_and_drop,
    start_drag_and_drop,
};

use crate::composition_support::{pump_until, serial};

struct StubBackend {
    caps: DragAndDropCapabilities,
    started: Arc<Mutex<Vec<OutgoingDragData>>>,
}

impl DragAndDropBackend for StubBackend {
    fn capabilities(&self) -> DragAndDropCapabilities {
        self.caps
    }

    fn start_drag(&self, data: OutgoingDragData) -> Result<(), DragAndDropError> {
        self.started.lock().expect("lock").push(data);
        Ok(())
    }
}

#[test]
fn an_observer_registered_after_a_drop_does_not_receive_it() {
    let _guard = serial();
    clear_platform_drag_and_drop();
    clear_drag_and_drop_events();

    let before = DroppedData {
        position: Some(DragPosition::new(42.0, 84.0)),
        items: vec![IncomingContent::from_bytes(b"hello".to_vec()).with_name("hello.txt")],
        text: Some("hello".to_owned()),
        html: None,
        uris: Vec::new(),
        operation: DragOperation::Copy,
    };
    publish_drag_and_drop_event(DragAndDropServiceEvent::Dropped(before.clone()));

    let hover_updates = Arc::new(Mutex::new(Vec::new()));
    let hover_sink = Arc::clone(&hover_updates);
    let _hover_obs = observe_drag_and_drop_hover(move |hover| {
        hover_sink.lock().expect("lock").push(hover);
    });

    let drops = Arc::new(Mutex::new(Vec::new()));
    let drop_sink = Arc::clone(&drops);
    let _drop_obs = observe_drag_and_drop_drops(move |data| {
        drop_sink.lock().expect("lock").push(data);
    });

    assert!(drops.lock().expect("lock").is_empty());
    assert!(hover_updates.lock().expect("lock").is_empty());

    let after = DroppedData {
        text: Some("now".to_owned()),
        ..before
    };
    publish_drag_and_drop_event(DragAndDropServiceEvent::Dropped(after.clone()));
    assert_eq!(drops.lock().expect("lock").as_slice(), &[after]);
    clear_drag_and_drop_events();
}

#[test]
fn hover_state_transitions_and_composition_streams_deliver_end_to_end() {
    let _guard = serial();
    clear_platform_drag_and_drop();
    clear_drag_and_drop_events();

    let hover_state = std::rc::Rc::new(std::cell::RefCell::new(None));
    let seen_drops: Arc<Mutex<Vec<DroppedData>>> = Arc::new(Mutex::new(Vec::new()));
    let hover_slot = std::rc::Rc::clone(&hover_state);
    let drop_sink = Arc::clone(&seen_drops);

    let mut composition = Composition::new(MemoryApplier::new());
    let key = location_key(file!(), line!(), column!());
    composition
        .render(key, move || {
            let hover = rememberDragAndDropHover();
            *hover_slot.borrow_mut() = Some(hover);
            let drops = rememberDragAndDropDrops();
            let drop_sink_inner = Arc::clone(&drop_sink);
            CollectEvents(drops, (), move |data| {
                drop_sink_inner.lock().expect("lock").push(data);
            });
        })
        .expect("initial");
    assert!(pump_until(&mut composition, || true));
    assert_eq!(drag_and_drop_hover(), None);

    let hover = DragHover::new(vec![DragDataKind::Files])
        .with_position(Some(DragPosition::new(100.0, 200.0)));
    publish_drag_and_drop_event(DragAndDropServiceEvent::Entered(hover.clone()));
    assert_eq!(drag_and_drop_hover(), Some(hover.clone()));
    assert!(pump_until(&mut composition, || {
        hover_state
            .borrow()
            .as_ref()
            .and_then(cranpose_core::State::value)
            .as_ref()
            == Some(&hover)
    }));

    let dropped = DroppedData {
        position: Some(DragPosition::new(120.0, 220.0)),
        items: vec![IncomingContent::from_bytes(b"img".to_vec()).with_name("pic.png")],
        text: None,
        html: None,
        uris: Vec::new(),
        operation: DragOperation::Copy,
    };
    publish_drag_and_drop_event(DragAndDropServiceEvent::Dropped(dropped.clone()));
    assert_eq!(drag_and_drop_hover(), None);
    assert!(pump_until(&mut composition, || {
        !seen_drops.lock().expect("lock").is_empty()
            && hover_state
                .borrow()
                .as_ref()
                .and_then(cranpose_core::State::value)
                .is_none()
    }));

    assert_eq!(seen_drops.lock().expect("lock").as_slice(), &[dropped]);
    clear_drag_and_drop_events();
}

#[test]
fn backend_registration_reports_capabilities_and_starts_outgoing_drag() {
    let _guard = serial();
    clear_platform_drag_and_drop();
    clear_drag_and_drop_events();

    assert!(!drag_and_drop_supported());
    assert_eq!(
        start_drag_and_drop(OutgoingDragData::default()),
        Err(DragAndDropError::EmptyData)
    );
    assert_eq!(
        start_drag_and_drop(OutgoingDragData::text("hi")),
        Err(DragAndDropError::Unsupported)
    );

    let started = Arc::new(Mutex::new(Vec::new()));
    set_platform_drag_and_drop(Arc::new(StubBackend {
        caps: DragAndDropCapabilities {
            can_receive_drop: true,
            can_start_drag: true,
            reports_hover_position: true,
        },
        started: Arc::clone(&started),
    }));

    assert!(drag_and_drop_supported());
    assert!(drag_and_drop_capabilities().can_start_drag);
    let data = OutgoingDragData::text("hello from cranpose");
    assert_eq!(start_drag_and_drop(data.clone()), Ok(()));
    assert_eq!(started.lock().expect("lock").as_slice(), &[data]);

    clear_platform_drag_and_drop();
}
