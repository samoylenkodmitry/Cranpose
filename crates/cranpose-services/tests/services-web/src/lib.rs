// A page that uses each service which a browser has by itself and sets none of
// them up. `just web-services-check` watches what reaches the browser.
#![cfg(target_arch = "wasm32")]

use cranpose_services::{
    DeviceMotionLease, MediaItem, MotionConfig, NotifyRequest, ShareContent,
    clear_platform_device_motion, clear_platform_haptics, clear_platform_media_player,
    clear_platform_notifier, clear_platform_share_sheet, default_haptics, default_notifier,
    default_share_sheet, device_motion_available, fill_random, latest_device_motion, open_media,
    request_device_motion_permission, start_device_motion,
};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(start)]
pub fn start() {
    use cranpose_services::{BlobStoreError, MediaCache, blob_store};

    console_error_panic_hook::set_once();
    assert_eq!(
        blob_store().stored_bytes("media", "clip"),
        Err(BlobStoreError::Unavailable)
    );
    let cache = MediaCache::in_memory(6);
    cache.put_bytes("clip", b"abc").expect("cache clip");
    let before = cache.stats();
    assert_eq!(cache.stored_bytes("clip"), Some(3));
    assert_eq!(cache.stats(), before);
    cache.clear();
    assert_eq!(cache.stored_bytes("clip"), None);
}

// Notifies, vibrates, shares and opens a sound. Returns what the share sheet
// and the player answer, whether the page may notify and whether it has a
// motion sensor.
#[wasm_bindgen]
pub fn use_services() -> String {
    let notifier = default_notifier();
    notifier.request_permission();
    notifier.notify(NotifyRequest::new("id", "Title", "Body"));
    let notifies = notifier.allowed();
    default_haptics().vibrate(20, 255);
    let shared =
        default_share_sheet().share(ShareContent::file("a.txt", "text/plain", b"text".to_vec()));
    let opened = open_media(MediaItem::new("data:audio/wav;base64,"));
    let motion = device_motion_available();
    format!("share {shared:?}, media {opened:?}, notifies {notifies}, motion {motion}")
}

// The same number of random bytes twice.
#[wasm_bindgen]
pub fn random_bytes() -> Result<Vec<u8>, String> {
    let mut bytes = vec![0; 64];
    for part in bytes.as_chunks_mut::<32>().0 {
        fill_random(part).map_err(|err| err.to_string())?;
    }
    Ok(bytes)
}

// Takes each service away.
#[wasm_bindgen]
pub fn clear_services() {
    clear_platform_notifier();
    clear_platform_haptics();
    clear_platform_share_sheet();
    clear_platform_media_player();
    clear_platform_device_motion();
}

// The motion sensor, which runs while this lives. A browser may ask the
// person first.
#[wasm_bindgen]
pub struct Motion {
    _lease: DeviceMotionLease,
}

#[wasm_bindgen]
impl Motion {
    #[wasm_bindgen(constructor)]
    #[expect(
        clippy::new_without_default,
        reason = "the page's script constructs it, and no Rust code does"
    )]
    pub fn new() -> Self {
        request_device_motion_permission();
        Self {
            _lease: start_device_motion(MotionConfig::default()),
        }
    }

    // Whether the sensor has reported a turn.
    pub fn reports(&self) -> bool {
        latest_device_motion().is_some()
    }
}
