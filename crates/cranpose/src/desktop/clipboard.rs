//! Desktop rich clipboard backend registration.

#[cfg(any(
    target_os = "windows",
    all(target_os = "linux", not(target_arch = "wasm32"))
))]
use std::{
    borrow::Cow,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

#[cfg(any(
    target_os = "windows",
    all(target_os = "linux", not(target_arch = "wasm32"))
))]
use cranpose_services::{
    ClipboardBackend, ClipboardCapabilities, ClipboardData, ClipboardError, ClipboardWriteData,
    IncomingContent, set_platform_clipboard_service,
};

pub(crate) fn register() {
    #[cfg(target_os = "macos")]
    super::macos_clipboard::register();

    #[cfg(any(
        target_os = "windows",
        all(target_os = "linux", not(target_arch = "wasm32"))
    ))]
    set_platform_clipboard_service(Arc::new(ArboardClipboard::default()));
}

#[cfg(any(
    target_os = "windows",
    all(target_os = "linux", not(target_arch = "wasm32"))
))]
#[derive(Default)]
struct ArboardClipboard {
    // Opened lazily on first clipboard access so startup does not spawn an X11 owner thread.
    inner: Mutex<Option<arboard::Clipboard>>,
}

#[cfg(any(
    target_os = "windows",
    all(target_os = "linux", not(target_arch = "wasm32"))
))]
impl ArboardClipboard {
    fn with_clipboard<T>(
        &self,
        op: impl FnOnce(&mut arboard::Clipboard) -> Result<T, ClipboardError>,
    ) -> Result<T, ClipboardError> {
        let open = self.lock().take();
        let mut clipboard = open
            .map_or_else(arboard::Clipboard::new, Ok)
            .map_err(|error| ClipboardError::Failed(error.to_string()))?;
        let done = op(&mut clipboard);
        // It stays open: on Linux the text goes when its last owner closes.
        *self.lock() = Some(clipboard);
        done
    }

    fn lock(&self) -> MutexGuard<'_, Option<arboard::Clipboard>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(any(
    target_os = "windows",
    all(target_os = "linux", not(target_arch = "wasm32"))
))]
impl ClipboardBackend for ArboardClipboard {
    fn capabilities(&self) -> ClipboardCapabilities {
        ClipboardCapabilities::full_sync()
    }

    fn read(&self) -> Result<ClipboardData, ClipboardError> {
        self.with_clipboard(read_arboard)
    }

    fn write(&self, data: &ClipboardWriteData) -> Result<(), ClipboardError> {
        self.with_clipboard(|clipboard| write_arboard(clipboard, data))
    }
}

#[cfg(any(
    target_os = "windows",
    all(target_os = "linux", not(target_arch = "wasm32"))
))]
fn read_arboard(clipboard: &mut arboard::Clipboard) -> Result<ClipboardData, ClipboardError> {
    let mut items: Vec<IncomingContent> = clipboard
        .get()
        .file_list()
        .unwrap_or_default()
        .into_iter()
        .filter(|path| path.is_file())
        .map(|path| IncomingContent::from_file(&path))
        .collect();

    if items.is_empty()
        && let Ok(img) = clipboard.get().image()
        && let Ok(width) = u32::try_from(img.width)
        && let Ok(height) = u32::try_from(img.height)
        && let Ok(png_bytes) = encode_rgba_png(width, height, &img.bytes)
    {
        items.push(
            IncomingContent::from_bytes(png_bytes)
                .with_name("pasted.png")
                .with_mime_type("image/png"),
        );
    }

    let html = clipboard
        .get()
        .html()
        .ok()
        .filter(|value| !value.is_empty());
    let text = clipboard
        .get()
        .text()
        .ok()
        .filter(|value| !value.is_empty());

    let data = ClipboardData {
        items,
        text,
        html,
        uris: Vec::new(),
    };
    if data.is_empty() {
        Err(ClipboardError::Empty)
    } else {
        Ok(data)
    }
}

#[cfg(any(
    target_os = "windows",
    all(target_os = "linux", not(target_arch = "wasm32"))
))]
fn write_arboard(
    clipboard: &mut arboard::Clipboard,
    data: &ClipboardWriteData,
) -> Result<(), ClipboardError> {
    if !data.files.is_empty() {
        return clipboard
            .set()
            .file_list(&data.files)
            .map_err(|error| ClipboardError::Failed(error.to_string()));
    }
    if let Some(image) = &data.image {
        let width = usize::try_from(image.width)
            .map_err(|_| ClipboardError::Failed("image width overflow".to_owned()))?;
        let height = usize::try_from(image.height)
            .map_err(|_| ClipboardError::Failed("image height overflow".to_owned()))?;
        return clipboard
            .set()
            .image(arboard::ImageData {
                width,
                height,
                bytes: Cow::Borrowed(&image.rgba),
            })
            .map_err(|error| ClipboardError::Failed(error.to_string()));
    }
    if let Some(html) = &data.html {
        return clipboard
            .set()
            .html(html.as_str(), data.text.as_deref())
            .map_err(|error| ClipboardError::Failed(error.to_string()));
    }
    if let Some(text) = &data.text {
        return clipboard
            .set()
            .text(text.as_str())
            .map_err(|error| ClipboardError::Failed(error.to_string()));
    }
    Err(ClipboardError::Empty)
}

#[cfg(any(
    target_os = "windows",
    all(target_os = "linux", not(target_arch = "wasm32"))
))]
fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, ClipboardError> {
    if width == 0 || height == 0 {
        return Err(ClipboardError::Failed("empty clipboard image".to_owned()));
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fastest);
    let mut writer = encoder
        .write_header()
        .map_err(|error| ClipboardError::Failed(error.to_string()))?;
    writer
        .write_image_data(rgba)
        .map_err(|error| ClipboardError::Failed(error.to_string()))?;
    writer
        .finish()
        .map_err(|error| ClipboardError::Failed(error.to_string()))?;
    Ok(out)
}
