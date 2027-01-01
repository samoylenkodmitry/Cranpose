use std::{cell::RefCell, rc::Rc};

use cranpose_core::{CollectEvents, Composition, MemoryApplier, location_key};
use cranpose_services::{
    IncomingContent, clear_incoming_content, publish_incoming_content, rememberIncomingContent,
};

use crate::composition_support::{self, pump_until, serial};

fn item(name: &str) -> IncomingContent {
    IncomingContent::from_bytes(vec![1, 2, 3]).with_name(name)
}

fn render_collector(
    composition: &mut Composition<MemoryApplier>,
    key: cranpose_core::Key,
    seen: &Rc<RefCell<Vec<String>>>,
) {
    composition_support::render_collector(
        composition,
        key,
        rememberIncomingContent,
        IncomingContent::display_name,
        seen,
    );
}

#[test]
fn a_share_published_before_the_first_composition_is_imported() {
    let _guard = serial();
    clear_incoming_content();

    publish_incoming_content(item("early.png"));

    let mut composition = Composition::new(MemoryApplier::new());
    let key = location_key(file!(), line!(), column!());
    let seen = Rc::new(RefCell::new(Vec::new()));
    render_collector(&mut composition, key, &seen);

    assert!(
        pump_until(&mut composition, || !seen.borrow().is_empty()),
        "the share from before the first composition never reached the collector"
    );
    assert_eq!(*seen.borrow(), vec!["early.png".to_string()]);
}

#[test]
fn a_share_published_while_the_composition_lives_is_imported() {
    let _guard = serial();
    clear_incoming_content();

    let mut composition = Composition::new(MemoryApplier::new());
    let key = location_key(file!(), line!(), column!());
    let seen = Rc::new(RefCell::new(Vec::new()));
    render_collector(&mut composition, key, &seen);
    assert!(pump_until(&mut composition, || true));

    let publisher = std::thread::spawn(|| publish_incoming_content(item("warm.png")));
    publisher.join().expect("publisher thread finishes");

    assert!(
        pump_until(&mut composition, || !seen.borrow().is_empty()),
        "the share published into the live composition never reached the collector"
    );
    assert_eq!(*seen.borrow(), vec!["warm.png".to_string()]);
}

#[test]
fn a_share_published_between_two_compositions_is_imported_by_the_second() {
    let _guard = serial();
    clear_incoming_content();

    let key = location_key(file!(), line!(), column!());
    {
        let mut first = Composition::new(MemoryApplier::new());
        let seen = Rc::new(RefCell::new(Vec::new()));
        render_collector(&mut first, key, &seen);
        assert!(pump_until(&mut first, || true));
    }

    publish_incoming_content(item("between.png"));

    let mut second = Composition::new(MemoryApplier::new());
    let seen = Rc::new(RefCell::new(Vec::new()));
    render_collector(&mut second, key, &seen);

    assert!(
        pump_until(&mut second, || !seen.borrow().is_empty()),
        "the share published between two compositions never reached the second collector"
    );
    assert_eq!(*seen.borrow(), vec!["between.png".to_string()]);
}

#[test]
fn a_share_published_during_first_render_before_effects_is_imported() {
    let _guard = serial();
    clear_incoming_content();

    let mut composition = Composition::new(MemoryApplier::new());
    let key = location_key(file!(), line!(), column!());
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&seen);
    composition
        .render(key, move || {
            let shared = rememberIncomingContent();
            publish_incoming_content(item("mid-render.png"));
            let sink = Rc::clone(&sink);
            CollectEvents(shared, (), move |item: IncomingContent| {
                sink.borrow_mut().push(item.display_name());
            });
        })
        .expect("render succeeds");

    assert!(
        pump_until(&mut composition, || !seen.borrow().is_empty()),
        "the share published during the first render never reached the collector"
    );
    assert_eq!(*seen.borrow(), vec!["mid-render.png".to_string()]);
}

#[test]
fn share_inbox_distinguishes_android_text_extras_from_text_documents() {
    let _guard = serial();
    clear_incoming_content();
    let text = "Привет 👋\nhttps://example.org/notes";
    publish_incoming_content(IncomingContent::from_text(text));
    let (sender, receiver) = std::sync::mpsc::channel();
    let _subscription = cranpose_services::observe_incoming_content(move |item| {
        sender.send(item).expect("inbox observer");
    });
    let cold = receiver.try_recv().expect("first activity intent");
    assert_eq!(cold.plain_text(), Some(text));
    publish_incoming_content(
        IncomingContent::from_bytes(b"note".to_vec()).with_mime_type("Text/Plain; charset=UTF-8"),
    );
    publish_incoming_content(IncomingContent::from_text("note").with_name("readme.txt"));
    publish_incoming_content(
        IncomingContent::from_uri("content://provider/note").with_mime_type("text/plain"),
    );
    let warm = receiver.try_recv().expect("new activity intent");
    assert_eq!(warm.plain_text(), Some("note"));
    let document = receiver.try_recv().expect("named file");
    assert_eq!(document.plain_text(), None);
    let uri = receiver.try_recv().expect("provider");
    assert_eq!(uri.plain_text(), None);
    assert!(receiver.try_recv().is_err());
}

#[test]
fn a_drop_and_a_share_of_the_same_file_arrive_on_distinct_routes() {
    use cranpose_services::{
        DragAndDropServiceEvent, DroppedData, publish_drag_and_drop_event, rememberIncomingShares,
    };

    let _guard = serial();
    clear_incoming_content();
    let drop_file = |name| {
        publish_drag_and_drop_event(DragAndDropServiceEvent::Dropped(DroppedData {
            items: vec![item(name)],
            ..Default::default()
        }));
    };
    drop_file("same.png");
    publish_incoming_content(item("same.png"));
    let mut composition = Composition::new(MemoryApplier::new());
    let seen = Rc::new(RefCell::new(Vec::new()));
    composition_support::render_collector(
        &mut composition,
        location_key(file!(), line!(), column!()),
        rememberIncomingShares,
        IncomingContent::display_name,
        &seen,
    );
    assert!(pump_until(&mut composition, || !seen.borrow().is_empty()));
    publish_incoming_content(item("again.png"));
    drop_file("again.png");
    publish_incoming_content(item("last.png"));
    assert!(pump_until(&mut composition, || seen
        .borrow()
        .last()
        .is_some_and(|name| name == "last.png")));
    assert_eq!(*seen.borrow(), ["same.png", "again.png", "last.png"]);
}
