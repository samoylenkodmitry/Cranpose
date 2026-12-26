// Native Win32 popup context menu for desktop text input and read-only selection on Windows.
#![expect(unsafe_code, reason = "calls into the Win32 API")]

use cranpose_ui::Point;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    Graphics::Gdi::ClientToScreen,
    UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, HMENU, MF_ENABLED, MF_GRAYED, MF_SEPARATOR,
        MF_STRING, PostMessageW, SetForegroundWindow, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD,
        TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenuEx, WM_NULL,
    },
};
use winit::{dpi::LogicalPosition, window::Window};

use super::text_edit_menu::{TextEditMenuModel, TextMenuAction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Win32MenuEntry {
    Item {
        label: &'static str,
        action: TextMenuAction,
        enabled: bool,
    },
    Separator,
}

pub(crate) fn menu_entries(model: TextEditMenuModel) -> Vec<Win32MenuEntry> {
    let item = |label: &'static str, action: TextMenuAction| Win32MenuEntry::Item {
        label,
        action,
        enabled: model.is_enabled(action),
    };
    if !model.is_editable() {
        return vec![
            item("&Copy", TextMenuAction::Copy),
            item("Select &All", TextMenuAction::SelectAll),
        ];
    }
    vec![
        item("&Undo", TextMenuAction::Undo),
        item("&Redo", TextMenuAction::Redo),
        Win32MenuEntry::Separator,
        item("Cu&t", TextMenuAction::Cut),
        item("&Copy", TextMenuAction::Copy),
        item("&Paste", TextMenuAction::Paste),
        item("&Delete", TextMenuAction::Delete),
        Win32MenuEntry::Separator,
        item("Select &All", TextMenuAction::SelectAll),
    ]
}

struct PopupMenu(HMENU);

impl Drop for PopupMenu {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was created by `CreatePopupMenu` and owned exclusively by `PopupMenu`.
            unsafe {
                let _: i32 = DestroyMenu(self.0);
            }
        }
    }
}

fn wide_null_terminated(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn build_popup_menu(model: TextEditMenuModel) -> Option<PopupMenu> {
    // SAFETY: `CreatePopupMenu` takes no arguments and returns a new `HMENU` or null on failure.
    let handle = unsafe { CreatePopupMenu() };
    if handle.is_null() {
        return None;
    }
    let menu = PopupMenu(handle);
    for entry in menu_entries(model) {
        match entry {
            Win32MenuEntry::Separator => {
                // SAFETY: `menu.0` is a valid live `HMENU`; separator ignores label pointer.
                unsafe {
                    let _: i32 = AppendMenuW(menu.0, MF_SEPARATOR, 0, std::ptr::null());
                }
            }
            Win32MenuEntry::Item {
                label,
                action,
                enabled,
            } => {
                let flags = MF_STRING | if enabled { MF_ENABLED } else { MF_GRAYED };
                let wide = wide_null_terminated(label);
                // SAFETY: `menu.0` is a valid live `HMENU` and `wide` is null-terminated UTF-16.
                unsafe {
                    let _: i32 = AppendMenuW(menu.0, flags, action.command_id(), wide.as_ptr());
                }
            }
        }
    }
    Some(menu)
}

pub(crate) fn show_popup(
    window: &dyn Window,
    position: Point,
    model: TextEditMenuModel,
) -> Option<TextMenuAction> {
    let handle = window.window_handle().ok()?;
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return None;
    };
    let hwnd: HWND = win32.hwnd.get() as HWND;
    let physical = LogicalPosition::new(f64::from(position.x), f64::from(position.y))
        .to_physical::<i32>(window.scale_factor());
    let mut pt = POINT {
        x: physical.x,
        y: physical.y,
    };
    // SAFETY: `hwnd` is the live window winit owns and `pt` is a valid stack `POINT`.
    if unsafe { ClientToScreen(hwnd, &raw mut pt) } == 0 {
        return None;
    }
    let menu = build_popup_menu(model)?;
    let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_TOPALIGN | TPM_NONOTIFY;
    // SAFETY: `hwnd` and `menu.0` are valid live Win32 handles on the UI thread.
    let chosen = unsafe {
        let _: i32 = SetForegroundWindow(hwnd);
        let result = TrackPopupMenuEx(menu.0, flags, pt.x, pt.y, hwnd, std::ptr::null());
        let _: i32 = PostMessageW(hwnd, WM_NULL, 0, 0);
        result
    };
    usize::try_from(chosen)
        .ok()
        .and_then(TextMenuAction::from_command_id)
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BuiltWin32MenuItem {
    pub(crate) id: u32,
    pub(crate) is_separator: bool,
    pub(crate) is_grayed: bool,
}

#[cfg(test)]
pub(crate) fn inspect_built_menu(model: TextEditMenuModel) -> Vec<BuiltWin32MenuItem> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetMenuItemCount, GetMenuItemID, GetMenuState, MF_BYPOSITION,
    };

    let Some(menu) = build_popup_menu(model) else {
        return Vec::new();
    };
    // SAFETY: `menu.0` is a live `HMENU` created above.
    let count = unsafe { GetMenuItemCount(menu.0) };
    let mut out = Vec::new();
    for pos in 0..count {
        let Ok(index) = u32::try_from(pos) else {
            continue;
        };
        // SAFETY: `pos` is in `0..count` for live `menu.0`.
        let (id, state) = unsafe {
            (
                GetMenuItemID(menu.0, pos),
                GetMenuState(menu.0, index, MF_BYPOSITION),
            )
        };
        out.push(BuiltWin32MenuItem {
            id,
            is_separator: (state & MF_SEPARATOR) != 0,
            is_grayed: (state & MF_GRAYED) != 0,
        });
    }
    out
}

#[cfg(test)]
#[path = "tests/windows_text_menu_tests.rs"]
mod tests;
