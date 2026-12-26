use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use cranpose_core::{CollectEvents, Composition, MemoryApplier, location_key};
use cranpose_services::{
    ClipboardBackend, ClipboardCapabilities, ClipboardData, ClipboardError, ClipboardImage,
    ClipboardWriteData, IncomingContent, clear_platform_clipboard_service, clipboard_capabilities,
    has_clipboard_paste_observers, observe_clipboard_pastes, publish_clipboard_paste,
    read_clipboard, rememberClipboardPastes, request_clipboard_paste, rich_clipboard_supported,
    set_platform_clipboard_service, write_clipboard,
};

use crate::composition_support::{pump_until, serial};

struct StubClipboard {
    caps: ClipboardCapabilities,
    data: Mutex<ClipboardData>,
    written: Arc<Mutex<Vec<ClipboardWriteData>>>,
}

impl ClipboardBackend for StubClipboard {
    fn capabilities(&self) -> ClipboardCapabilities {
        self.caps
    }

    fn read(&self) -> Result<ClipboardData, ClipboardError> {
        let data = self.data.lock().expect("lock").clone();
        if data.is_empty() {
            Err(ClipboardError::Empty)
        } else {
            Ok(data)
        }
    }

    fn write(&self, data: &ClipboardWriteData) -> Result<(), ClipboardError> {
        self.written.lock().expect("lock").push(data.clone());
        Ok(())
    }
}

#[test]
fn unsupported_when_no_backend_installed_and_empty_writes_rejected() {
    let _guard = serial();
    clear_platform_clipboard_service();

    assert!(!rich_clipboard_supported());
    assert_eq!(clipboard_capabilities(), ClipboardCapabilities::default());
    assert_eq!(read_clipboard(), Err(ClipboardError::Unsupported));
    assert_eq!(
        write_clipboard(&ClipboardWriteData::text("hello")),
        Err(ClipboardError::Unsupported)
    );
    assert_eq!(
        write_clipboard(&ClipboardWriteData::default()),
        Err(ClipboardError::Empty)
    );
    assert_eq!(request_clipboard_paste(), Err(ClipboardError::Unsupported));
    assert_eq!(ClipboardImage::new(0, 2, vec![]), None);
    assert_eq!(ClipboardImage::new(2, 2, vec![0; 4]), None);
    assert!(ClipboardImage::new(2, 2, vec![0; 16]).is_some());
}

#[test]
fn sync_read_write_and_request_paste_roundtrip() {
    let _guard = serial();
    clear_platform_clipboard_service();

    let written = Arc::new(Mutex::new(Vec::new()));
    let payload = ClipboardData {
        items: vec![
            IncomingContent::from_bytes(vec![1, 2, 3])
                .with_name("photo.png")
                .with_mime_type("image/png"),
        ],
        text: Some("caption".to_owned()),
        html: Some("<b>caption</b>".to_owned()),
        uris: vec!["https://example.com".to_owned()],
    };
    let caps = ClipboardCapabilities {
        can_read_sync: true,
        can_read_files: true,
        can_read_images: true,
        can_read_html: true,
        can_write_rich: true,
        emits_paste_events: false,
    };
    set_platform_clipboard_service(Arc::new(StubClipboard {
        caps,
        data: Mutex::new(payload.clone()),
        written: Arc::clone(&written),
    }));

    assert!(rich_clipboard_supported());
    assert_eq!(clipboard_capabilities(), caps);
    assert_eq!(read_clipboard(), Ok(payload.clone()));

    let write_req = ClipboardWriteData::files(vec![PathBuf::from("/tmp/sample.mp4")]);
    assert_eq!(write_clipboard(&write_req), Ok(()));
    assert_eq!(written.lock().expect("lock").as_slice(), &[write_req]);

    let received = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&received);
    let _obs = observe_clipboard_pastes(move |data| {
        sink.lock().expect("lock").push(data);
    });
    assert!(has_clipboard_paste_observers());
    assert_eq!(request_clipboard_paste(), Ok(()));
    assert_eq!(received.lock().expect("lock").as_slice(), &[payload]);

    clear_platform_clipboard_service();
}

#[test]
fn paste_events_deliver_live_to_composition_without_replaying_prior_pastes() {
    let _guard = serial();
    clear_platform_clipboard_service();

    // Published before any observer exists: must not replay to later compositions.
    publish_clipboard_paste(ClipboardData::from_text("stale"));

    let seen: Arc<Mutex<Vec<ClipboardData>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let mut composition = Composition::new(MemoryApplier::new());
    let key = location_key(file!(), line!(), column!());
    composition
        .render(key, move || {
            let pastes = rememberClipboardPastes();
            let sink_inner = Arc::clone(&sink);
            CollectEvents(pastes, (), move |data| {
                sink_inner.lock().expect("lock").push(data);
            });
        })
        .expect("initial");
    assert!(pump_until(&mut composition, || true));
    assert!(seen.lock().expect("lock").is_empty());

    let live = ClipboardData::from_items(vec![
        IncomingContent::from_bytes(b"png".to_vec())
            .with_name("clip.png")
            .with_mime_type("image/png"),
    ]);
    publish_clipboard_paste(live.clone());
    assert!(pump_until(&mut composition, || {
        seen.lock().expect("lock").as_slice() == [live.clone()]
    }));
}
