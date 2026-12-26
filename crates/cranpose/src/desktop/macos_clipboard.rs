#![expect(
    unsafe_code,
    reason = "Objective-C NSPasteboard and AppKit image conversion"
)]

use std::{ffi::c_uchar, path::PathBuf, sync::Arc};

use cranpose_services::{
    ClipboardBackend, ClipboardCapabilities, ClipboardData, ClipboardError, ClipboardImage,
    ClipboardWriteData, IncomingContent, set_platform_clipboard_service,
};
use objc2::{
    AllocAnyThread, ClassType,
    rc::{Retained, autoreleasepool},
    runtime::{AnyObject, ProtocolObject},
};
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSBitmapImageRepPropertyKey, NSDeviceRGBColorSpace,
    NSPasteboard, NSPasteboardTypeHTML, NSPasteboardTypePDF, NSPasteboardTypePNG,
    NSPasteboardTypeString, NSPasteboardTypeTIFF, NSPasteboardTypeURL,
    NSPasteboardURLReadingFileURLsOnlyKey,
};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSNumber, NSString, NSURL};

const NATIVE_MEDIA_UTIS: &[(&str, &str, &str)] = &[
    ("public.png", "image/png", "pasted.png"),
    ("com.compuserve.gif", "image/gif", "pasted.gif"),
    ("public.jpeg", "image/jpeg", "pasted.jpg"),
    ("org.webmproject.webp", "image/webp", "pasted.webp"),
    ("public.heic", "image/heic", "pasted.heic"),
    ("public.mpeg-4", "video/mp4", "pasted.mp4"),
    ("com.apple.quicktime-movie", "video/quicktime", "pasted.mov"),
];

pub(crate) fn register() {
    set_platform_clipboard_service(Arc::new(MacosClipboard));
}

struct MacosClipboard;

impl ClipboardBackend for MacosClipboard {
    fn capabilities(&self) -> ClipboardCapabilities {
        ClipboardCapabilities::full_sync()
    }

    fn read(&self) -> Result<ClipboardData, ClipboardError> {
        autoreleasepool(|_| read_pasteboard(&NSPasteboard::generalPasteboard()))
    }

    fn write(&self, data: &ClipboardWriteData) -> Result<(), ClipboardError> {
        autoreleasepool(|_| write_pasteboard(&NSPasteboard::generalPasteboard(), data))
    }
}

fn read_pasteboard(pasteboard: &NSPasteboard) -> Result<ClipboardData, ClipboardError> {
    let files = read_file_urls(pasteboard);
    // SAFETY: AppKit pasteboard type constants are immutable process-wide statics.
    let html_type = unsafe { NSPasteboardTypeHTML };
    // SAFETY: AppKit pasteboard type constants are immutable process-wide statics.
    let string_type = unsafe { NSPasteboardTypeString };
    // SAFETY: AppKit pasteboard type constants are immutable process-wide statics.
    let url_type = unsafe { NSPasteboardTypeURL };

    let html = read_string_for_type(pasteboard, html_type);
    let text = read_string_for_type(pasteboard, string_type);
    let uris = read_non_file_urls(pasteboard, url_type);

    let items = if !files.is_empty() {
        files
            .iter()
            .map(|path| IncomingContent::from_file(path))
            .collect()
    } else {
        read_media_items(pasteboard, text.as_deref(), html.as_deref())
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

fn read_file_urls(pasteboard: &NSPasteboard) -> Vec<PathBuf> {
    let classes = NSArray::from_slice(&[NSURL::class()]);
    // SAFETY: `NSPasteboardURLReadingFileURLsOnlyKey` is an immutable AppKit constant.
    let key = unsafe { NSPasteboardURLReadingFileURLsOnlyKey };
    let flag = NSNumber::new_bool(true);
    let options = NSDictionary::from_slices(&[key], &[flag.as_ref()]);
    // SAFETY: `classes` holds `NSURL::class()` and `options` maps the documented file-URL key to a boolean `NSNumber`.
    let Some(objects) =
        (unsafe { pasteboard.readObjectsForClasses_options(&classes, Some(&options)) })
    else {
        return Vec::new();
    };
    objects
        .iter()
        .filter_map(|obj| obj.downcast::<NSURL>().ok())
        .filter_map(|url| url.path().map(|path| PathBuf::from(path.to_string())))
        .filter(|path| path.is_file())
        .collect()
}

fn read_string_for_type(pasteboard: &NSPasteboard, kind: &NSString) -> Option<String> {
    if let Some(items) = pasteboard.pasteboardItems() {
        for item in items {
            if let Some(value) = item.stringForType(kind) {
                let s = value.to_string();
                if !s.is_empty() {
                    return Some(s);
                }
            }
        }
    }
    pasteboard
        .stringForType(kind)
        .map(|value| value.to_string())
        .filter(|value| !value.is_empty())
}

fn read_non_file_urls(pasteboard: &NSPasteboard, url_type: &NSString) -> Vec<String> {
    let mut urls = Vec::new();
    if let Some(items) = pasteboard.pasteboardItems() {
        for item in items {
            if let Some(raw) = item.stringForType(url_type) {
                let uri = raw.to_string();
                let trimmed = uri.trim();
                if !trimmed.is_empty()
                    && !trimmed.starts_with("file://")
                    && !urls.iter().any(|existing| existing == trimmed)
                {
                    urls.push(trimmed.to_owned());
                }
            }
        }
    }
    urls
}

fn read_media_items(
    pasteboard: &NSPasteboard,
    text: Option<&str>,
    html: Option<&str>,
) -> Vec<IncomingContent> {
    if let Some(items) = pasteboard.pasteboardItems() {
        let mut collected = Vec::new();
        for item in items {
            if let Some(media) = extract_native_media(|key| item.dataForType(key)) {
                collected.push(media);
            }
        }
        if !collected.is_empty() {
            return collected;
        }
    }
    if let Some(media) = extract_native_media(|key| pasteboard.dataForType(key)) {
        return vec![media];
    }
    if should_read_tiff_fallback(text, html)
        && let Some(png_item) = read_tiff_as_png(pasteboard)
    {
        return vec![png_item];
    }
    if text.is_none() && html.is_none() {
        // SAFETY: `NSPasteboardTypePDF` is an immutable AppKit constant.
        let pdf_type = unsafe { NSPasteboardTypePDF };
        if let Some(pdf_data) = pasteboard.dataForType(pdf_type) {
            let bytes = pdf_data.to_vec();
            if !bytes.is_empty() {
                return vec![
                    IncomingContent::from_bytes(bytes)
                        .with_name("pasted.pdf")
                        .with_mime_type("application/pdf"),
                ];
            }
        }
    }
    Vec::new()
}

fn extract_native_media(
    lookup: impl Fn(&NSString) -> Option<Retained<NSData>>,
) -> Option<IncomingContent> {
    for &(uti, mime, name) in NATIVE_MEDIA_UTIS {
        let key = NSString::from_str(uti);
        if let Some(data) = lookup(&key) {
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

fn should_read_tiff_fallback(text: Option<&str>, html: Option<&str>) -> bool {
    if html.is_none() {
        return true;
    }
    match text.map(str::trim) {
        None | Some("") => true,
        Some(value) => value.starts_with("http://") || value.starts_with("https://"),
    }
}

fn read_tiff_as_png(pasteboard: &NSPasteboard) -> Option<IncomingContent> {
    // SAFETY: `NSPasteboardTypeTIFF` is an immutable AppKit constant.
    let tiff_type = unsafe { NSPasteboardTypeTIFF };
    let tiff_data = pasteboard.dataForType(tiff_type)?;
    let png_bytes = convert_tiff_data_to_png(&tiff_data)?;
    Some(
        IncomingContent::from_bytes(png_bytes)
            .with_name("pasted.png")
            .with_mime_type("image/png"),
    )
}

fn convert_tiff_data_to_png(tiff_data: &NSData) -> Option<Vec<u8>> {
    let rep = NSBitmapImageRep::imageRepWithData(tiff_data)?;
    encode_bitmap_rep(&rep, NSBitmapImageFileType::PNG)
}

fn encode_bitmap_rep(rep: &NSBitmapImageRep, file_type: NSBitmapImageFileType) -> Option<Vec<u8>> {
    let props = NSDictionary::<NSBitmapImageRepPropertyKey, AnyObject>::new();
    // SAFETY: `props` is an empty dictionary of the expected key/value type for `representationUsingType:properties:`.
    let encoded = unsafe { rep.representationUsingType_properties(file_type, &props) }?;
    let bytes = encoded.to_vec();
    (!bytes.is_empty()).then_some(bytes)
}

fn bitmap_rep_from_rgba(
    image: &ClipboardImage,
) -> Result<Retained<NSBitmapImageRep>, ClipboardError> {
    let width = isize::try_from(image.width)
        .map_err(|_| ClipboardError::Failed("image width overflow".to_owned()))?;
    let height = isize::try_from(image.height)
        .map_err(|_| ClipboardError::Failed("image height overflow".to_owned()))?;
    let row = width
        .checked_mul(4)
        .ok_or_else(|| ClipboardError::Failed("image stride overflow".to_owned()))?;
    let expected = usize::try_from(row)
        .ok()
        .and_then(|stride| stride.checked_mul(usize::try_from(height).ok()?))
        .ok_or_else(|| ClipboardError::Failed("image size overflow".to_owned()))?;
    if image.rgba.len() != expected {
        return Err(ClipboardError::Failed(
            "image RGBA buffer length mismatch".to_owned(),
        ));
    }
    // SAFETY: `NSDeviceRGBColorSpace` is an immutable AppKit constant.
    let color_space = unsafe { NSDeviceRGBColorSpace };
    // SAFETY: null plane pointer allocates AppKit-owned storage matching `width x height x 4` bytes.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut::<*mut c_uchar>(),
            width,
            height,
            8,
            4,
            true,
            false,
            color_space,
            row,
            32,
        )
    }
    .ok_or_else(|| ClipboardError::Failed("failed to allocate NSBitmapImageRep".to_owned()))?;
    // SAFETY: `bitmapData()` points to the newly allocated `expected`-byte buffer exclusively owned by `rep`.
    let storage = unsafe { std::slice::from_raw_parts_mut(rep.bitmapData(), expected) };
    storage.copy_from_slice(&image.rgba);
    Ok(rep)
}

fn write_pasteboard(
    pasteboard: &NSPasteboard,
    data: &ClipboardWriteData,
) -> Result<(), ClipboardError> {
    pasteboard.clearContents();
    if !data.files.is_empty() {
        return write_files(pasteboard, &data.files);
    }
    if let Some(image) = &data.image {
        return write_image(pasteboard, image);
    }
    if let Some(html) = &data.html {
        return write_html(pasteboard, html, data.text.as_deref());
    }
    if let Some(text) = &data.text {
        // SAFETY: `NSPasteboardTypeString` is an immutable AppKit constant.
        let string_type = unsafe { NSPasteboardTypeString };
        let value = NSString::from_str(text);
        if pasteboard.setString_forType(&value, string_type) {
            return Ok(());
        }
        return Err(ClipboardError::Failed(
            "NSPasteboard setString failed".to_owned(),
        ));
    }
    Err(ClipboardError::Empty)
}

fn write_files(pasteboard: &NSPasteboard, files: &[PathBuf]) -> Result<(), ClipboardError> {
    let urls: Vec<Retained<ProtocolObject<dyn objc2_app_kit::NSPasteboardWriting>>> = files
        .iter()
        .filter_map(|path| path.canonicalize().ok())
        .filter_map(|abs| abs.to_str().map(ToOwned::to_owned))
        .map(|abs| {
            let url = NSURL::fileURLWithPath(&NSString::from_str(&abs));
            ProtocolObject::from_retained(url)
        })
        .collect();
    if urls.is_empty() {
        return Err(ClipboardError::Failed(
            "no valid local files to write to clipboard".to_owned(),
        ));
    }
    let array = NSArray::from_retained_slice(&urls);
    if pasteboard.writeObjects(&array) {
        Ok(())
    } else {
        Err(ClipboardError::Failed(
            "NSPasteboard writeObjects failed".to_owned(),
        ))
    }
}

fn write_image(pasteboard: &NSPasteboard, image: &ClipboardImage) -> Result<(), ClipboardError> {
    let rep = bitmap_rep_from_rgba(image)?;
    let png = encode_bitmap_rep(&rep, NSBitmapImageFileType::PNG)
        .ok_or_else(|| ClipboardError::Failed("PNG encoding failed".to_owned()))?;
    let tiff = encode_bitmap_rep(&rep, NSBitmapImageFileType::TIFF);
    // SAFETY: `NSPasteboardTypePNG` is an immutable AppKit constant.
    let png_type = unsafe { NSPasteboardTypePNG };
    let mut ok = pasteboard.setData_forType(Some(&NSData::with_bytes(&png)), png_type);
    if let Some(tiff_bytes) = tiff {
        // SAFETY: `NSPasteboardTypeTIFF` is an immutable AppKit constant.
        let tiff_type = unsafe { NSPasteboardTypeTIFF };
        ok &= pasteboard.setData_forType(Some(&NSData::with_bytes(&tiff_bytes)), tiff_type);
    }
    if ok {
        Ok(())
    } else {
        Err(ClipboardError::Failed(
            "NSPasteboard image write failed".to_owned(),
        ))
    }
}

fn write_html(
    pasteboard: &NSPasteboard,
    html: &str,
    fallback_text: Option<&str>,
) -> Result<(), ClipboardError> {
    let wrapped = format!(
        r#"<html><head><meta http-equiv="content-type" content="text/html; charset=utf-8"></head><body>{html}</body></html>"#
    );
    // SAFETY: `NSPasteboardTypeHTML` is an immutable AppKit constant.
    let html_type = unsafe { NSPasteboardTypeHTML };
    let mut ok = pasteboard.setString_forType(&NSString::from_str(&wrapped), html_type);
    if let Some(alt) = fallback_text
        && !alt.is_empty()
    {
        // SAFETY: `NSPasteboardTypeString` is an immutable AppKit constant.
        let string_type = unsafe { NSPasteboardTypeString };
        ok &= pasteboard.setString_forType(&NSString::from_str(alt), string_type);
    }
    if ok {
        Ok(())
    } else {
        Err(ClipboardError::Failed(
            "NSPasteboard HTML write failed".to_owned(),
        ))
    }
}

#[cfg(test)]
#[path = "tests/macos_clipboard_tests.rs"]
mod tests;
