#![expect(unsafe_code, reason = "Objective-C messages to UIKit")]

use std::{cell::RefCell, rc::Rc};

use cranpose_ui::clipboard_session::{PlatformClipboard, set_platform_clipboard};
use objc2_foundation::NSString;
use objc2_ui_kit::UIPasteboard;

pub(crate) fn register() {
    set_platform_clipboard(platform());
}

// The general pasteboard. A keyboard reads it only with full access.
pub(crate) fn platform() -> Rc<dyn PlatformClipboard> {
    Rc::new(IosClipboard::default())
}

#[derive(Default)]
struct IosClipboard {
    cached: RefCell<Option<(isize, Option<String>)>>,
}

impl PlatformClipboard for IosClipboard {
    fn write_text(&self, text: &str) {
        let string = NSString::from_str(text);
        let pasteboard = UIPasteboard::generalPasteboard();
        // SAFETY: writing a string to the process-wide general pasteboard.
        unsafe { pasteboard.setString(Some(&string)) };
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
        let text = if unsafe { pasteboard.hasStrings() } {
            unsafe { pasteboard.string() }.map(|string| string.to_string())
        } else {
            None
        };
        *self.cached.borrow_mut() = Some((count, text.clone()));
        text
    }
}
