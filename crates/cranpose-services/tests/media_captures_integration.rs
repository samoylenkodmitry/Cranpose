use std::sync::{Arc, Mutex};

use cranpose_services::{
    MediaCaptureEntry, MediaCaptureError, MediaCaptureKind, MediaCapturePermission, MediaCaptures,
    clear_platform_media_captures, list_media_captures, media_captures_permission,
    media_captures_permission_changes, publish_media_captures_permission, read_media_capture_chunk,
    request_media_captures_permission, set_platform_media_captures,
};

static SERIAL: Mutex<()> = Mutex::new(());

struct FakeMediaCaptures {
    permission: Mutex<MediaCapturePermission>,
    entries: Vec<MediaCaptureEntry>,
    payload: Vec<u8>,
}

impl MediaCaptures for FakeMediaCaptures {
    fn permission(&self) -> MediaCapturePermission {
        *self.permission.lock().expect("lock permission")
    }

    fn request_permission(&self) {
        *self.permission.lock().expect("lock permission") = MediaCapturePermission::Granted;
        publish_media_captures_permission();
    }

    fn open_settings(&self) {}

    fn list_since(&self, since_secs: u64) -> Result<Vec<MediaCaptureEntry>, MediaCaptureError> {
        if self.permission() != MediaCapturePermission::Granted {
            return Err(MediaCaptureError::PermissionDenied);
        }
        Ok(self
            .entries
            .iter()
            .filter(|entry| entry.modified_secs >= since_secs)
            .cloned()
            .collect())
    }

    fn read_chunk(
        &self,
        id: &str,
        _kind: MediaCaptureKind,
        offset: u64,
        max_bytes: usize,
    ) -> Result<Vec<u8>, MediaCaptureError> {
        if self.permission() != MediaCapturePermission::Granted {
            return Err(MediaCaptureError::PermissionDenied);
        }
        if !self.entries.iter().any(|entry| entry.id == id) {
            return Err(MediaCaptureError::NotFound);
        }
        let start = usize::try_from(offset).unwrap_or(self.payload.len());
        if start >= self.payload.len() {
            return Ok(Vec::new());
        }
        let end = start.saturating_add(max_bytes).min(self.payload.len());
        Ok(self.payload[start..end].to_vec())
    }
}

#[test]
fn media_captures_reports_unsupported_and_streams_chunks_when_granted() {
    let _guard = SERIAL.lock().expect("lock serial");
    clear_platform_media_captures();
    assert_eq!(
        media_captures_permission(),
        MediaCapturePermission::Unsupported
    );
    assert_eq!(list_media_captures(0), Err(MediaCaptureError::Unsupported));

    let fake = Arc::new(FakeMediaCaptures {
        permission: Mutex::new(MediaCapturePermission::NotAsked),
        entries: vec![MediaCaptureEntry {
            id: "101".into(),
            kind: MediaCaptureKind::Screenshot,
            name: "shot.png".into(),
            relative_path: "Oculus/Screenshots/".into(),
            size_bytes: 10,
            modified_secs: 1000,
        }],
        payload: b"0123456789".to_vec(),
    });
    set_platform_media_captures(fake);
    assert_eq!(
        media_captures_permission(),
        MediaCapturePermission::NotAsked
    );
    assert_eq!(
        list_media_captures(0),
        Err(MediaCaptureError::PermissionDenied)
    );

    let before = media_captures_permission_changes();
    request_media_captures_permission();
    assert!(media_captures_permission_changes() > before);
    assert_eq!(media_captures_permission(), MediaCapturePermission::Granted);

    let listed = list_media_captures(900).expect("list entries");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "shot.png");
    assert!(list_media_captures(1001).expect("list empty").is_empty());

    assert_eq!(
        read_media_capture_chunk("101", MediaCaptureKind::Screenshot, 0, 4).expect("first chunk"),
        b"0123"
    );
    assert_eq!(
        read_media_capture_chunk("101", MediaCaptureKind::Screenshot, 4, 16).expect("second chunk"),
        b"456789"
    );
    assert!(
        read_media_capture_chunk("101", MediaCaptureKind::Screenshot, 10, 16)
            .expect("eof chunk")
            .is_empty()
    );
    assert_eq!(
        read_media_capture_chunk("999", MediaCaptureKind::Screenshot, 0, 4),
        Err(MediaCaptureError::NotFound)
    );
    clear_platform_media_captures();
}
