use std::{
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use cranpose_services::{
    DragAndDropServiceEvent, DragOperation, InboxObserver, OutgoingDragData, OutgoingDragItem,
    clear_drag_and_drop_events, clear_platform_drag_and_drop, observe_drag_and_drop_drops,
    observe_incoming_content, uri_for_path,
};
use winit::data_transfer::{TransferType, TypeHint, TypedData};

use super::*;

#[derive(Debug)]
struct StagedUriList {
    uris: Vec<String>,
    reads_before_ready: AtomicUsize,
}

impl StagedUriList {
    fn ready_after(reads_before_ready: usize, names: &[&str]) -> Arc<dyn TypedData> {
        Arc::new(Self {
            uris: names
                .iter()
                .map(|name| uri_for_path(&PathBuf::from("/drops").join(name)))
                .collect(),
            reads_before_ready: AtomicUsize::new(reads_before_ready),
        })
    }
}

impl TypedData for StagedUriList {
    fn type_(&self) -> &dyn TransferType {
        &TypeHint::UriList
    }

    fn try_read(&self) -> Option<Box<dyn io::BufRead>> {
        None
    }

    fn try_as_uris(&self) -> io::Result<Vec<String>> {
        let still_blocked = self
            .reads_before_ready
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(1)
            })
            .is_ok();
        if still_blocked {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(self.uris.clone())
    }

    fn try_as_string(&self) -> io::Result<String> {
        Err(io::ErrorKind::InvalidData.into())
    }
}

#[derive(Debug)]
struct StaticString {
    hint: TypeHint,
    value: String,
}

impl TypedData for StaticString {
    fn type_(&self) -> &dyn TransferType {
        &self.hint
    }

    fn try_read(&self) -> Option<Box<dyn io::BufRead>> {
        None
    }

    fn try_as_uris(&self) -> io::Result<Vec<String>> {
        Err(io::ErrorKind::InvalidData.into())
    }

    fn try_as_string(&self) -> io::Result<String> {
        Ok(self.value.clone())
    }
}

#[derive(Debug)]
struct StaticImage {
    bytes: Vec<u8>,
}

impl TypedData for StaticImage {
    fn type_(&self) -> &dyn TransferType {
        &TypeHint::Image {
            extension_hint: Some("png"),
        }
    }

    fn try_read(&self) -> Option<Box<dyn io::BufRead>> {
        Some(Box::new(io::Cursor::new(self.bytes.clone())))
    }

    fn try_as_uris(&self) -> io::Result<Vec<String>> {
        Err(io::ErrorKind::InvalidData.into())
    }

    fn try_as_string(&self) -> io::Result<String> {
        Err(io::ErrorKind::InvalidData.into())
    }
}

fn empty_pending_drop() -> PendingDrop {
    PendingDrop {
        id: DataTransferId::from_raw(1),
        position: Some(DragPosition::new(42.0, 24.0)),
        operation: DragOperation::Copy,
        pending_serials: Vec::new(),
        waiting_data: Vec::new(),
        items: Vec::new(),
        text: None,
        html: None,
        uris: Vec::new(),
    }
}

#[test]
fn drain_drop_data_decodes_local_files_and_non_file_uris() {
    let mut drop = empty_pending_drop();
    drop.waiting_data.push((
        FetchKind::UriList,
        Arc::new(StagedUriList {
            uris: vec![
                "file:///drops/dnd-decoded-a%20b%231.txt".to_owned(),
                "https://example.com/photo.png".to_owned(),
            ],
            reads_before_ready: AtomicUsize::new(0),
        }),
    ));

    drain_drop_data(&mut drop);

    assert!(drop.waiting_data.is_empty());
    assert_eq!(drop.items.len(), 1);
    assert_eq!(drop.items[0].display_name(), "dnd-decoded-a b#1.txt");
    assert_eq!(drop.uris, vec!["https://example.com/photo.png"]);
}

#[test]
fn drain_drop_data_retries_would_block_until_ready() {
    let mut drop = empty_pending_drop();
    drop.waiting_data.push((
        FetchKind::UriList,
        StagedUriList::ready_after(1, &["dnd-later-a.txt", "dnd-later-b.png"]),
    ));

    drain_drop_data(&mut drop);
    assert!(drop.items.is_empty());
    assert_eq!(drop.waiting_data.len(), 1);

    drain_drop_data(&mut drop);
    let names: Vec<String> = drop
        .items
        .iter()
        .map(IncomingContent::display_name)
        .collect();
    assert_eq!(names, ["dnd-later-a.txt", "dnd-later-b.png"]);
    assert!(drop.waiting_data.is_empty());
}

#[test]
fn drain_drop_data_collects_text_html_and_image_bytes() {
    let mut drop = empty_pending_drop();
    drop.waiting_data.push((
        FetchKind::PlainText,
        Arc::new(StaticString {
            hint: TypeHint::Plaintext,
            value: "hello telegram".to_owned(),
        }),
    ));
    drop.waiting_data.push((
        FetchKind::Html,
        Arc::new(StaticString {
            hint: TypeHint::Html,
            value: "<b>hello</b>".to_owned(),
        }),
    ));
    drop.waiting_data.push((
        FetchKind::Image,
        Arc::new(StaticImage {
            bytes: vec![0x89, 0x50, 0x4E, 0x47],
        }),
    ));

    drain_drop_data(&mut drop);

    assert!(drop.waiting_data.is_empty());
    assert_eq!(drop.text.as_deref(), Some("hello telegram"));
    assert_eq!(drop.html.as_deref(), Some("<b>hello</b>"));
    assert_eq!(drop.items.len(), 1);
    assert_eq!(drop.items[0].display_name(), "dropped.png");
    assert_eq!(drop.items[0].mime_type.as_deref(), Some("image/png"));
}

#[test]
fn build_send_data_handles_empty_and_multi_format_payloads() {
    assert!(build_send_data(OutgoingDragData::default()).is_none());

    let data = OutgoingDragData::text("hello")
        .with_item(OutgoingDragItem::Html("<p>hello</p>".to_owned()))
        .with_item(OutgoingDragItem::Uri("https://cranpose.dev".to_owned()))
        .with_item(OutgoingDragItem::Bytes {
            mime_type: "image/png".to_owned(),
            name: Some("pic.png".to_owned()),
            bytes: vec![1, 2, 3, 4],
        });
    assert!(build_send_data(data).is_some());
}

#[test]
fn action_mapping_roundtrips_supported_operations() {
    assert_eq!(from_winit_action(DndAction::Copy), DragOperation::Copy);
    assert_eq!(from_winit_action(DndAction::Move), DragOperation::Move);
    assert_eq!(from_winit_action(DndAction::Link), DragOperation::Link);
    assert_eq!(
        to_winit_actions(&[DragOperation::Move, DragOperation::Link]),
        vec![DndAction::Move, DndAction::Link]
    );
    assert_eq!(to_winit_actions(&[]), vec![DndAction::Copy]);
}

#[test]
fn dropped_files_publish_to_both_drag_service_and_incoming_inbox() {
    clear_drag_and_drop_events();
    clear_platform_drag_and_drop();

    let inbox_names = Arc::new(Mutex::new(Vec::new()));
    let inbox_sink = Arc::clone(&inbox_names);
    let _inbox_observer: InboxObserver = observe_incoming_content(move |item| {
        let name = item.display_name();
        if name.starts_with("dnd-dual-")
            && let Ok(mut guard) = inbox_sink.lock()
        {
            guard.push(name);
        }
    });

    let service_drops = Arc::new(Mutex::new(Vec::new()));
    let service_sink = Arc::clone(&service_drops);
    let _service_observer = observe_drag_and_drop_drops(move |dropped| {
        if let Ok(mut guard) = service_sink.lock() {
            guard.push(dropped);
        }
    });

    let item = IncomingContent::from_file(&PathBuf::from("/drops/dnd-dual-doc.pdf"));
    publish_incoming_content(item.clone());
    publish_drag_and_drop_event(DragAndDropServiceEvent::Dropped(DroppedData {
        position: Some(DragPosition::new(10.0, 20.0)),
        items: vec![item],
        text: None,
        html: None,
        uris: Vec::new(),
        operation: DragOperation::Copy,
    }));

    assert_eq!(inbox_names.lock().unwrap().as_slice(), ["dnd-dual-doc.pdf"]);
    let received = service_drops.lock().unwrap();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].items.len(), 1);
    assert_eq!(received[0].items[0].display_name(), "dnd-dual-doc.pdf");
    clear_drag_and_drop_events();
}
