#![expect(unsafe_code, reason = "Objective-C messages to UIKit")]

use std::{cell::RefCell, path::PathBuf, rc::Rc, sync::Arc};

use cranpose_services::{
    ClipboardBackend, ClipboardCapabilities, ClipboardData, ClipboardError, ClipboardWriteData,
    IncomingContent, set_platform_clipboard_service,
};
use cranpose_ui::clipboard_session::{PlatformClipboard, set_platform_clipboard};
use objc2_foundation::{NSData, NSString};
use objc2_ui_kit::UIPasteboard;

const IOS_MEDIA_UTIS: &[(&str, &str, &str)] = &[
    ("public.png", "image/png", "pasted.png"),
    ("com.compuserve.gif", "image/gif", "pasted.gif"),
    ("public.jpeg", "image/jpeg", "pasted.jpg"),
    ("org.webmproject.webp", "image/webp", "pasted.webp"),
    ("public.heic", "image/heic", "pasted.heic"),
    ("public.mpeg-4", "video/mp4", "pasted.mp4"),
    ("com.apple.quicktime-movie", "video/quicktime", "pasted.mov"),
    ("com.adobe.pdf", "application/pdf", "pasted.pdf"),
];

pub(crate) fn register() {
    set_platform_clipboard(platform());
    set_platform_clipboard_service(Arc::new(IosRichClipboard));
}

// The general pasteboard. A keyboard reads it only with full access.
pub(crate) fn platform() -> Rc<dyn PlatformClipboard> {
    Rc::new(IosClipboard::default())
}

#[derive(Default)]
struct IosClipboard {
    cached: RefCell<Option<(isize, Option<String>)>>,
}

pub(super) fn pasteboard_has_strings() -> bool {
    let pasteboard = UIPasteboard::generalPasteboard();
    // SAFETY: querying whether the process-wide general pasteboard contains strings.
    unsafe { pasteboard.hasStrings() }
}

pub(super) fn write_pasteboard_text(text: &str) {
    let string = NSString::from_str(text);
    let pasteboard = UIPasteboard::generalPasteboard();
    // SAFETY: writing a string to the process-wide general pasteboard.
    unsafe { pasteboard.setString(Some(&string)) };
}

pub(super) fn read_pasteboard_text() -> Option<String> {
    let pasteboard = UIPasteboard::generalPasteboard();
    // SAFETY: querying hasStrings and string on the general pasteboard.
    if unsafe { !pasteboard.hasStrings() } {
        return None;
    }
    unsafe { pasteboard.string() }.map(|string| string.to_string())
}

impl PlatformClipboard for IosClipboard {
    fn write_text(&self, text: &str) {
        write_pasteboard_text(text);
        let pasteboard = UIPasteboard::generalPasteboard();
        // SAFETY: reading the monotonic pasteboard change counter.
        let count = unsafe { pasteboard.changeCount() };
        *self.cached.borrow_mut() = Some((count, Some(text.to_string())));
    }

    fn read_text(&self) -> Option<String> {
        let pasteboard = UIPasteboard::generalPasteboard();
        // SAFETY: querying changeCount and hasStrings avoids fetching remote
        // Universal Clipboard payloads when nothing changed or no text exists.
        let count = unsafe { pasteboard.changeCount() };
        if let Some((cached_count, cached_text)) = self.cached.borrow().as_ref()
            && *cached_count == count
        {
            return cached_text.clone();
        }
        let text = read_pasteboard_text();
        *self.cached.borrow_mut() = Some((count, text.clone()));
        text
    }
}

struct IosRichClipboard;

impl ClipboardBackend for IosRichClipboard {
    fn capabilities(&self) -> ClipboardCapabilities {
        ClipboardCapabilities::full_sync()
    }

    fn read(&self) -> Result<ClipboardData, ClipboardError> {
        let pasteboard = UIPasteboard::generalPasteboard();
        let (mut items, uris) = read_ios_urls(&pasteboard);
        if items.is_empty()
            && let Some(media) = read_ios_media(&pasteboard)
        {
            items.push(media);
        }
        let html = pasteboard
            .dataForPasteboardType(&NSString::from_str("public.html"))
            .and_then(|data| String::from_utf8(data.to_vec()).ok())
            .filter(|value| !value.is_empty());

        // SAFETY: `hasStrings` and `string` query the process-wide general pasteboard.
        let text = if unsafe { pasteboard.hasStrings() } {
            unsafe { pasteboard.string() }
                .map(|string| string.to_string())
                .filter(|value| !value.is_empty())
        } else {
            None
        };

        let payload = ClipboardData {
            items,
            text,
            html,
            uris,
        };
        if payload.is_empty() {
            Err(ClipboardError::Empty)
        } else {
            Ok(payload)
        }
    }

    fn write(&self, data: &ClipboardWriteData) -> Result<(), ClipboardError> {
        let pasteboard = UIPasteboard::generalPasteboard();
        if let Some(html) = &data.html {
            let html_data = NSData::with_bytes(html.as_bytes());
            pasteboard.setData_forPasteboardType(&html_data, &NSString::from_str("public.html"));
            if let Some(alt) = &data.text
                && !alt.is_empty()
            {
                let text_data = NSData::with_bytes(alt.as_bytes());
                pasteboard.setData_forPasteboardType(
                    &text_data,
                    &NSString::from_str("public.utf8-plain-text"),
                );
            }
            return Ok(());
        }
        if let Some(text) = &data.text {
            let string = NSString::from_str(text);
            // SAFETY: writing a string to the process-wide general pasteboard.
            unsafe { pasteboard.setString(Some(&string)) };
            return Ok(());
        }
        Err(ClipboardError::Unsupported)
    }
}

fn read_ios_urls(pasteboard: &UIPasteboard) -> (Vec<IncomingContent>, Vec<String>) {
    let mut items = Vec::new();
    let mut uris = Vec::new();
    // SAFETY: `hasURLs` and `URLs` query the process-wide general pasteboard.
    if unsafe { pasteboard.hasURLs() }
        && let Some(urls) = unsafe { pasteboard.URLs() }
    {
        for url in urls {
            if url.isFileURL()
                && let Some(path) = url.path()
            {
                let local = PathBuf::from(path.to_string());
                if local.is_file() {
                    items.push(IncomingContent::from_file(&local));
                    continue;
                }
            }
            if let Some(abs) = url.absoluteString() {
                let s = abs.to_string();
                if !s.is_empty() && !s.starts_with("file://") {
                    uris.push(s);
                }
            }
        }
    }
    (items, uris)
}

fn read_ios_media(pasteboard: &UIPasteboard) -> Option<IncomingContent> {
    if let Some(media) = read_ios_binary_media(pasteboard) {
        return Some(media);
    }
    // SAFETY: `hasImages` and `image` query the process-wide general pasteboard.
    if unsafe { pasteboard.hasImages() }
        && let Some(image) = unsafe { pasteboard.image() }
        && let Some(png_data) = image.png_representation()
    {
        let bytes = png_data.to_vec();
        if !bytes.is_empty() {
            return Some(
                IncomingContent::from_bytes(bytes)
                    .with_name("pasted.png")
                    .with_mime_type("image/png"),
            );
        }
    }
    None
}

fn read_ios_binary_media(pasteboard: &UIPasteboard) -> Option<IncomingContent> {
    for &(uti, mime, name) in IOS_MEDIA_UTIS {
        if let Some(data) = pasteboard.dataForPasteboardType(&NSString::from_str(uti)) {
            let bytes = data.to_vec();
            if !bytes.is_empty() {
                return Some(
                    IncomingContent::from_bytes(bytes)
                        .with_name(name)
                        .with_mime_type(mime),
                );
            }
        }
    }
    None
}
