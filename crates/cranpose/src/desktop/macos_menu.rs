//! The application menu on macOS, installed once the first frame is on screen.
//!
//! winit builds this menu when the application finishes launching, before it
//! lets the application create its window: on an Apple M5 that held the
//! gauntlet's window back 14 ms (median of six launches). The menu is the one
//! winit builds -- About, Services, Hide, Hide Others, Show All and Quit -- so
//! the application behaves as before once its first frame is presented.
#![expect(unsafe_code, reason = "Objective-C messages to AppKit")]

use objc2::{MainThreadMarker, MainThreadOnly, rc::Retained, sel};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
use objc2_foundation::{NSBundle, NSProcessInfo, NSString, ns_string};

// Installs the application menu, unless the application already has a menu bar
// with items.
pub(crate) fn install_application_menu() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    if app.mainMenu().as_deref().is_some_and(menu_bar_has_items) {
        return;
    }
    let process_name = NSBundle::mainBundle()
        .name()
        .unwrap_or_else(|| NSProcessInfo::processInfo().processName());
    let services = NSMenu::new(mtm);
    let services_item = item(mtm, ns_string!("Services"), None, ns_string!(""));
    services_item.setSubmenu(Some(&services));
    let hide_others = item(
        mtm,
        ns_string!("Hide Others"),
        Some(sel!(hideOtherApplications:)),
        ns_string!("h"),
    );
    hide_others
        .setKeyEquivalentModifierMask(NSEventModifierFlags::Option | NSEventModifierFlags::Command);
    let app_menu = NSMenu::new(mtm);
    for entry in [
        item(
            mtm,
            &ns_string!("About ").stringByAppendingString(&process_name),
            Some(sel!(orderFrontStandardAboutPanel:)),
            ns_string!(""),
        ),
        NSMenuItem::separatorItem(mtm),
        services_item,
        item(
            mtm,
            &ns_string!("Hide ").stringByAppendingString(&process_name),
            Some(sel!(hide:)),
            ns_string!("h"),
        ),
        hide_others,
        item(
            mtm,
            ns_string!("Show All"),
            Some(sel!(unhideAllApplications:)),
            ns_string!(""),
        ),
        NSMenuItem::separatorItem(mtm),
        item(
            mtm,
            &ns_string!("Quit ").stringByAppendingString(&process_name),
            Some(sel!(terminate:)),
            ns_string!("q"),
        ),
    ] {
        app_menu.addItem(&entry);
    }
    let app_item = NSMenuItem::new(mtm);
    app_item.setSubmenu(Some(&app_menu));
    let menubar = NSMenu::new(mtm);
    menubar.addItem(&app_item);
    app.setServicesMenu(Some(&services));
    app.setMainMenu(Some(&menubar));
}

// AppKit creates a placeholder main menu for bundled `.app` executables with
// one top-level item whose submenu has zero items. Only a menu bar whose
// submenus hold items counts as an application-supplied menu.
fn menu_bar_has_items(menu: &NSMenu) -> bool {
    menu.itemArray().iter().any(|entry| {
        entry
            .submenu()
            .is_some_and(|submenu| submenu.numberOfItems() > 0)
    })
}

fn item(
    mtm: MainThreadMarker,
    title: &NSString,
    action: Option<objc2::runtime::Sel>,
    key: &NSString,
) -> Retained<NSMenuItem> {
    // SAFETY: each action is a selector NSApplication responds to.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), title, action, key)
    }
}

/// The application menu the launch leaves for after the primary window's
/// first presented frame.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ApplicationMenu {
    /// The first frame is not presented yet.
    Owed,
    /// The first frame is presented. The menu waits for `about_to_wait`,
    /// which winit calls after AppKit has committed the pass's window changes
    /// to the window server: built in the pass that showed the window, it
    /// held the window off the screen for 12 ms more on an Apple M5.
    Due,
    Installed,
}

impl ApplicationMenu {
    pub(super) fn frame_presented(&mut self) {
        if *self == Self::Owed {
            *self = Self::Due;
        }
    }

    // A primary window that shows nothing presents no first frame: the menu
    // and the tray are due once a composition has left it `empty`.
    pub(super) fn install_when_due(&mut self, empty: bool) {
        if empty {
            self.frame_presented();
        }
        if *self == Self::Due {
            install_application_menu();
            *self = Self::Installed;
        }
    }
}
