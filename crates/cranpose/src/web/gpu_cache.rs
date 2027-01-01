//! Browser IndexedDB persistence for first-screen pipeline records and
//! offscreen shader `kept-pixels` snapshots.
//!
//! Zero external crate dependencies: uses a compact `#[wasm_bindgen(inline_js)]`
//! helper, bounds startup reads with a few short waits so blocked/stalled
//! browser profiles never delay Frame 0, and automatically prunes older build
//! keys on write.

use wasm_bindgen::{JsValue, prelude::wasm_bindgen};

#[wasm_bindgen(inline_js = r#"
const DB_NAME = "cranpose-gpu-cache";
const STORE = "blobs";
const PRIOR_PRESENT_KEY = "cranpose_gpu_cache_v1";

function hasSavedCache(presentKey) {
    try {
        if (typeof localStorage !== "undefined") {
            return localStorage.getItem(presentKey) === "1";
        }
    } catch (_) {}
    return true;
}

function markCacheSaved(presentPrefix, presentKey) {
    try {
        if (typeof localStorage !== "undefined") {
            for (let i = localStorage.length - 1; i >= 0; i--) {
                const existing = localStorage.key(i);
                if (
                    existing === PRIOR_PRESENT_KEY
                    || (typeof existing === "string"
                        && existing.startsWith(presentPrefix)
                        && existing !== presentKey)
                ) {
                    localStorage.removeItem(existing);
                }
            }
            localStorage.setItem(presentKey, "1");
        }
    } catch (_) {}
}

function openDb() {
    return new Promise((resolve) => {
        try {
            if (typeof indexedDB === "undefined" || !indexedDB) {
                resolve(null);
                return;
            }
            const req = indexedDB.open(DB_NAME, 1);
            req.onupgradeneeded = () => {
                const db = req.result;
                if (!db.objectStoreNames.contains(STORE)) {
                    db.createObjectStore(STORE);
                }
            };
            req.onsuccess = () => resolve(req.result);
            req.onerror = () => resolve(null);
            req.onblocked = () => resolve(null);
        } catch (_) {
            resolve(null);
        }
    });
}

function readKey(store, key) {
    return new Promise((resolve) => {
        try {
            const req = store.get(key);
            req.onsuccess = () => {
                const val = req.result;
                if (val instanceof Uint8Array) resolve(val);
                else if (val instanceof ArrayBuffer) resolve(new Uint8Array(val));
                else resolve(null);
            };
            req.onerror = () => resolve(null);
        } catch (_) {
            resolve(null);
        }
    });
}

export function loadGpuCache(presentKey, firstScreenKey, visitedKey, keptPixelsKey) {
    const empty = [null, null, null];
    if (!hasSavedCache(presentKey)) {
        return Promise.resolve(empty);
    }
    const work = openDb().then((db) => {
        if (!db) return empty;
        return new Promise((resolve) => {
            try {
                const tx = db.transaction(STORE, "readonly");
                const store = tx.objectStore(STORE);
                Promise.all([
                    readKey(store, firstScreenKey),
                    readKey(store, visitedKey),
                    readKey(store, keptPixelsKey),
                ]).then((triple) => {
                    db.close();
                    resolve(triple);
                });
                tx.onerror = () => {
                    db.close();
                    resolve(empty);
                };
            } catch (_) {
                try { db.close(); } catch (_) {}
                resolve(empty);
            }
        });
    });
    // Ten short waits in place of a long one: a page that is busy as it starts
    // takes the answers of the database between them.
    const timeout = new Promise((resolve) => {
        let left = 10;
        const wait = () => left-- > 0 ? setTimeout(wait, 25) : resolve(empty);
        wait();
    });
    return Promise.race([work, timeout]);
}

export function saveGpuCacheBlob(presentPrefix, presentKey, prefix, key, bytes) {
    openDb().then((db) => {
        if (!db) return;
        try {
            const tx = db.transaction(STORE, "readwrite");
            const store = tx.objectStore(STORE);
            store.put(new Uint8Array(bytes), key);
            const keysReq = store.getAllKeys();
            keysReq.onsuccess = () => {
                const keys = keysReq.result || [];
                for (let i = 0; i < keys.length; i++) {
                    const existing = keys[i];
                    if (typeof existing === "string" && existing.startsWith(prefix) && existing !== key) {
                        store.delete(existing);
                    }
                }
            };
            tx.oncomplete = () => {
                markCacheSaved(presentPrefix, presentKey);
                db.close();
            };
            tx.onerror = () => db.close();
            tx.onabort = () => db.close();
        } catch (_) {
            try { db.close(); } catch (_) {}
        }
    });
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = loadGpuCache)]
    fn load_gpu_cache(
        present_key: &str,
        first_screen_key: &str,
        visited_key: &str,
        kept_pixels_key: &str,
    ) -> js_sys::Promise;

    #[wasm_bindgen(js_name = saveGpuCacheBlob)]
    fn save_gpu_cache_blob(
        present_prefix: &str,
        present_key: &str,
        prefix: &str,
        key: &str,
        bytes: &[u8],
    );
}

pub(super) struct CachedBlobs {
    pub(super) first_screen: Option<Vec<u8>>,
    pub(super) visited: Option<Vec<u8>>,
    pub(super) kept_pixels: Option<Vec<u8>>,
}

pub(super) struct PendingGpuCache {
    backend: wgpu::Backend,
    promise: js_sys::Promise,
}

impl PendingGpuCache {
    pub(super) fn backend(&self) -> wgpu::Backend {
        self.backend
    }

    pub(super) async fn finish(self) -> CachedBlobs {
        let triple = wasm_bindgen_futures::JsFuture::from(self.promise)
            .await
            .unwrap_or(JsValue::NULL);
        let arr = js_sys::Array::from(&triple);
        CachedBlobs {
            first_screen: js_bytes(arr.get(0)),
            visited: js_bytes(arr.get(1)),
            kept_pixels: js_bytes(arr.get(2)),
        }
    }
}

fn backend_tag(backend: wgpu::Backend) -> &'static str {
    if backend == wgpu::Backend::BrowserWebGpu {
        "webgpu"
    } else {
        "gl"
    }
}

fn scope_path() -> String {
    web_sys::window()
        .and_then(|w| w.location().pathname().ok())
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| "/".to_owned())
}

fn present_key_parts(backend: wgpu::Backend) -> (String, String) {
    let prefix = format!(
        "cranpose_gpu_cache_v2:{}:{}:",
        scope_path(),
        backend_tag(backend)
    );
    let build = cranpose_render_wgpu::kept_pixels_build_key();
    let key = format!("{prefix}{build:016x}");
    (prefix, key)
}

fn key_parts(kind: &str, backend: wgpu::Backend) -> (String, String) {
    let prefix = format!("{kind}:{}:{}:", scope_path(), backend_tag(backend));
    let build = cranpose_render_wgpu::kept_pixels_build_key();
    let key = format!("{prefix}{build:016x}");
    (prefix, key)
}

fn js_bytes(value: JsValue) -> Option<Vec<u8>> {
    if value.is_null() || value.is_undefined() {
        return None;
    }
    let bytes = js_sys::Uint8Array::new(&value).to_vec();
    (!bytes.is_empty()).then_some(bytes)
}

// Starts the single IndexedDB read early so it overlaps with adapter and device setup.
pub(super) fn begin_load(backend: wgpu::Backend) -> PendingGpuCache {
    let (_, present_key) = present_key_parts(backend);
    let (_, first_key) = key_parts("first-screen", backend);
    let (_, visited_key) = key_parts("visited", backend);
    let (_, pixels_key) = key_parts("kept-pixels", backend);
    PendingGpuCache {
        backend,
        promise: load_gpu_cache(&present_key, &first_key, &visited_key, &pixels_key),
    }
}

pub(super) fn save_first_screen(backend: wgpu::Backend, bytes: &[u8]) {
    save_kind("first-screen", backend, bytes);
}

pub(super) fn save_visited(backend: wgpu::Backend, bytes: &[u8]) {
    save_kind("visited", backend, bytes);
}

pub(super) fn save_kept_pixels(backend: wgpu::Backend, bytes: &[u8]) {
    save_kind("kept-pixels", backend, bytes);
}

fn save_kind(kind: &str, backend: wgpu::Backend, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let (present_prefix, present_key) = present_key_parts(backend);
    let (prefix, key) = key_parts(kind, backend);
    save_gpu_cache_blob(&present_prefix, &present_key, &prefix, &key, bytes);
}
