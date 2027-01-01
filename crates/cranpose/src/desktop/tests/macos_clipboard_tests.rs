use cranpose_services::{ClipboardImage, ClipboardWriteData, IncomingSource};
use objc2_app_kit::{NSBitmapImageFileType, NSPasteboard};
use objc2_foundation::{NSData, NSString};

use super::{bitmap_rep_from_rgba, encode_bitmap_rep, read_pasteboard, write_pasteboard};

#[test]
fn macos_pasteboard_roundtrips_image_html_tiff_and_files() {
    let pasteboard = NSPasteboard::pasteboardWithUniqueName();

    // 1. RGBA8 image write -> PNG bytes read back.
    let image = ClipboardImage::new(
        2,
        2,
        vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ],
    )
    .expect("valid 2x2 RGBA");
    write_pasteboard(&pasteboard, &ClipboardWriteData::image(image.clone())).expect("write image");
    let read = read_pasteboard(&pasteboard).expect("read image");
    assert_eq!(read.items.len(), 1);
    assert_eq!(read.items[0].mime_type.as_deref(), Some("image/png"));
    match &read.items[0].source {
        IncomingSource::Bytes(bytes) => {
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        }
        other => panic!("expected PNG bytes, got {other:?}"),
    }

    // 2. TIFF-only pasteboard converts to PNG bytes via NSBitmapImageRep.
    let rep = bitmap_rep_from_rgba(&image).expect("bitmap rep");
    let tiff_bytes = encode_bitmap_rep(&rep, NSBitmapImageFileType::TIFF).expect("tiff bytes");
    pasteboard.clearContents();
    assert!(pasteboard.setData_forType(
        Some(&NSData::with_bytes(&tiff_bytes)),
        &NSString::from_str("public.tiff"),
    ));
    let read_tiff = read_pasteboard(&pasteboard).expect("read tiff as png");
    assert_eq!(read_tiff.items.len(), 1);
    assert_eq!(read_tiff.items[0].mime_type.as_deref(), Some("image/png"));
    match &read_tiff.items[0].source {
        IncomingSource::Bytes(bytes) => {
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        }
        other => panic!("expected converted PNG bytes, got {other:?}"),
    }

    // 3. HTML + plain-text fallback roundtrip.
    write_pasteboard(
        &pasteboard,
        &ClipboardWriteData::html("<b>Bold</b> text", Some("Bold text".to_owned())),
    )
    .expect("write html");
    let read_html = read_pasteboard(&pasteboard).expect("read html");
    assert!(read_html.items.is_empty());
    assert!(
        read_html
            .html
            .as_deref()
            .is_some_and(|html| html.contains("<b>Bold</b> text"))
    );
    assert_eq!(read_html.text.as_deref(), Some("Bold text"));

    // 4. Local file list roundtrip (without emitting a Finder file icon).
    let dir = crate::test_scratch_dir("macos-clipboard");
    let sample_path = dir.join("clip.mp4");
    std::fs::write(&sample_path, b"fake-mp4-data").expect("write sample file");
    write_pasteboard(&pasteboard, &ClipboardWriteData::files(vec![sample_path]))
        .expect("write file list");
    let read_files = read_pasteboard(&pasteboard).expect("read file list");
    assert_eq!(read_files.items.len(), 1);
    assert_eq!(read_files.items[0].display_name(), "clip.mp4");
    assert!(matches!(read_files.items[0].source, IncomingSource::Uri(_)));
    std::fs::remove_dir_all(&dir).expect("remove the scratch folder");
}
