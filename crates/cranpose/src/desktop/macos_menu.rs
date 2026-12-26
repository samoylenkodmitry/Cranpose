// The application menu bar on macOS, installed once the first frame is on screen.
//
// winit builds this menu when the application finishes launching, before it
// lets the application create its window: on an Apple M5 that held the
// gauntlet's window back 14 ms (median of six launches). Installing the App
// and Edit menus after the first presented frame preserves launch latency
// while giving every app standard macOS Edit commands, Dictation, and the
// Emoji & Symbols picker.
#![expect(unsafe_code, reason = "Objective-C messages to AppKit")]

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use objc2::{
    DeclaredClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::AnyObject, sel,
};
use objc2_app_kit::{
    NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem, NSMenuItemValidation, NSPasteboard,
    NSPasteboardTypeString,
};
use objc2_foundation::{NSBundle, NSObject, NSObjectProtocol, NSProcessInfo, NSString, ns_string};
use winit::event_loop::EventLoopProxy;

use super::text_edit_menu::{TextEditMenuModel, TextMenuAction};

pub(crate) struct EditMenuTargetIvars {
    event_proxy: Option<EventLoopProxy>,
    model: Rc<Cell<Option<TextEditMenuModel>>>,
    pending: Rc<RefCell<Vec<TextMenuAction>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeEditMenuTarget"]
    #[ivars = EditMenuTargetIvars]
    pub(crate) struct EditMenuTarget;

    unsafe impl NSObjectProtocol for EditMenuTarget {}

    unsafe impl NSMenuItemValidation for EditMenuTarget {
        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, menu_item: &NSMenuItem) -> bool {
            self.is_item_valid(menu_item)
        }
    }

    impl EditMenuTarget {
        #[unsafe(method(cranposeEditAction:))]
        fn cranpose_edit_action(&self, sender: Option<&NSMenuItem>) {
            let Some(sender) = sender else {
                return;
            };
            if let Ok(id) = usize::try_from(sender.tag())
                && let Some(action) = TextMenuAction::from_command_id(id)
            {
                self.ivars().pending.borrow_mut().push(action);
                if let Some(proxy) = &self.ivars().event_proxy {
                    proxy.wake_up();
                }
            }
        }
    }
);

impl EditMenuTarget {
    pub(crate) fn new(
        mtm: MainThreadMarker,
        event_proxy: Option<EventLoopProxy>,
        model: Rc<Cell<Option<TextEditMenuModel>>>,
        pending: Rc<RefCell<Vec<TextMenuAction>>>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(EditMenuTargetIvars {
            event_proxy,
            model,
            pending,
        });
        // SAFETY: `NSObject`'s designated initializer `init` initializes the newly allocated object.
        unsafe { msg_send![super(this), init] }
    }

    fn is_item_valid(&self, menu_item: &NSMenuItem) -> bool {
        let Ok(id) = usize::try_from(menu_item.tag()) else {
            return false;
        };
        let Some(action) = TextMenuAction::from_command_id(id) else {
            return false;
        };
        let Some(model) = self.ivars().model.get() else {
            return false;
        };
        if action == TextMenuAction::Paste && model.is_editable() {
            return model.is_enabled(action) || system_pasteboard_has_text();
        }
        model.is_enabled(action)
    }
}

fn system_pasteboard_has_text() -> bool {
    let pasteboard = NSPasteboard::generalPasteboard();
    // SAFETY: `NSPasteboardTypeString` is a constant AppKit framework string symbol.
    let string_type = unsafe { NSPasteboardTypeString };
    pasteboard.stringForType(string_type).is_some()
}

pub(crate) fn build_edit_menu(mtm: MainThreadMarker, target: &EditMenuTarget) -> Retained<NSMenu> {
    let edit_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), ns_string!("Edit"));

    let redo = edit_action_item(
        mtm,
        ns_string!("Redo"),
        ns_string!("z"),
        Some(NSEventModifierFlags::Shift | NSEventModifierFlags::Command),
        TextMenuAction::Redo,
        target,
    );
    let emoji = item(
        mtm,
        ns_string!("Emoji & Symbols"),
        Some(sel!(orderFrontCharacterPalette:)),
        ns_string!(" "),
    );
    emoji.setKeyEquivalentModifierMask(
        NSEventModifierFlags::Control | NSEventModifierFlags::Command,
    );

    for entry in [
        edit_action_item(
            mtm,
            ns_string!("Undo"),
            ns_string!("z"),
            None,
            TextMenuAction::Undo,
            target,
        ),
        redo,
        NSMenuItem::separatorItem(mtm),
        edit_action_item(
            mtm,
            ns_string!("Cut"),
            ns_string!("x"),
            None,
            TextMenuAction::Cut,
            target,
        ),
        edit_action_item(
            mtm,
            ns_string!("Copy"),
            ns_string!("c"),
            None,
            TextMenuAction::Copy,
            target,
        ),
        edit_action_item(
            mtm,
            ns_string!("Paste"),
            ns_string!("v"),
            None,
            TextMenuAction::Paste,
            target,
        ),
        edit_action_item(
            mtm,
            ns_string!("Delete"),
            ns_string!(""),
            None,
            TextMenuAction::Delete,
            target,
        ),
        edit_action_item(
            mtm,
            ns_string!("Select All"),
            ns_string!("a"),
            None,
            TextMenuAction::SelectAll,
            target,
        ),
        NSMenuItem::separatorItem(mtm),
        item(
            mtm,
            ns_string!("Start Dictation\u{2026}"),
            Some(sel!(startDictation:)),
            ns_string!(""),
        ),
        emoji,
    ] {
        edit_menu.addItem(&entry);
    }

    edit_menu
}

pub(crate) fn build_default_menu_bar(
    mtm: MainThreadMarker,
    target: &EditMenuTarget,
) -> (Retained<NSMenu>, Retained<NSMenu>) {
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

    let edit_menu = build_edit_menu(mtm, target);
    let edit_item = item(mtm, ns_string!("Edit"), None, ns_string!(""));
    edit_item.setSubmenu(Some(&edit_menu));

    let menubar = NSMenu::new(mtm);
    menubar.addItem(&app_item);
    menubar.addItem(&edit_item);
    (menubar, services)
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

fn edit_action_item(
    mtm: MainThreadMarker,
    title: &NSString,
    key: &NSString,
    modifiers: Option<NSEventModifierFlags>,
    action: TextMenuAction,
    target: &EditMenuTarget,
) -> Retained<NSMenuItem> {
    let menu_item = item(mtm, title, Some(sel!(cranposeEditAction:)), key);
    if let Some(modifiers) = modifiers {
        menu_item.setKeyEquivalentModifierMask(modifiers);
    }
    if let Ok(tag) = isize::try_from(action.command_id()) {
        menu_item.setTag(tag);
    }
    let target_obj: &AnyObject = target.as_ref();
    // SAFETY: `target` is retained by `ApplicationMenu` for the lifetime of the menu bar
    // and implements `cranposeEditAction:` and `NSMenuItemValidation`.
    unsafe { menu_item.setTarget(Some(target_obj)) };
    menu_item
}

fn item(
    mtm: MainThreadMarker,
    title: &NSString,
    action: Option<objc2::runtime::Sel>,
    key: &NSString,
) -> Retained<NSMenuItem> {
    // SAFETY: each action is a selector handled by NSApplication, the responder chain,
    // or our retained `EditMenuTarget`.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), title, action, key)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuInstallStage {
    Owed,
    Due,
    Installed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct EditMenuSyncKey {
    pub(super) active_root: cranpose_app_shell::RootId,
    pub(super) has_focused_field: bool,
    pub(super) edit_count: u64,
    pub(super) selection: Option<cranpose_ui::selection_container::ActiveSelectionState>,
}

// The application menu the launch leaves for after the primary window's
// first presented frame.
pub(super) struct ApplicationMenu {
    stage: MenuInstallStage,
    event_proxy: EventLoopProxy,
    target: Option<Retained<EditMenuTarget>>,
    model: Rc<Cell<Option<TextEditMenuModel>>>,
    pending: Rc<RefCell<Vec<TextMenuAction>>>,
    last_sync_key: Option<EditMenuSyncKey>,
}

impl ApplicationMenu {
    pub(super) fn new(event_proxy: EventLoopProxy) -> Self {
        Self {
            stage: MenuInstallStage::Owed,
            event_proxy,
            target: None,
            model: Rc::new(Cell::new(None)),
            pending: Rc::new(RefCell::new(Vec::new())),
            last_sync_key: None,
        }
    }

    pub(super) fn is_installed(&self) -> bool {
        self.stage == MenuInstallStage::Installed
    }

    pub(super) fn frame_presented(&mut self) {
        if self.stage == MenuInstallStage::Owed {
            self.stage = MenuInstallStage::Due;
        }
    }

    // A primary window that shows nothing presents no first frame: the menu
    // and the tray are due once a composition has left it `empty`.
    pub(super) fn install_when_due(&mut self, empty: bool) {
        if empty {
            self.frame_presented();
        }
        if self.stage == MenuInstallStage::Due {
            self.install_if_absent();
            self.stage = MenuInstallStage::Installed;
        }
    }

    #[cfg(feature = "desktop-menus")]
    pub(super) fn reinstall(&mut self) {
        self.install_if_absent();
        self.stage = MenuInstallStage::Installed;
        self.last_sync_key = None;
    }

    pub(super) fn needs_model_sync(&self, key: EditMenuSyncKey) -> bool {
        self.last_sync_key != Some(key)
    }

    pub(super) fn sync_edit_model(
        &mut self,
        key: EditMenuSyncKey,
        model: Option<TextEditMenuModel>,
    ) {
        self.last_sync_key = Some(key);
        self.model.set(model);
    }

    pub(super) fn take_pending_actions(&self) -> Vec<TextMenuAction> {
        std::mem::take(&mut *self.pending.borrow_mut())
    }

    fn install_if_absent(&mut self) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        if app.mainMenu().as_deref().is_some_and(menu_bar_has_items) {
            return;
        }
        let target = self.target.get_or_insert_with(|| {
            EditMenuTarget::new(
                mtm,
                Some(self.event_proxy.clone()),
                Rc::clone(&self.model),
                Rc::clone(&self.pending),
            )
        });
        let (menubar, services) = build_default_menu_bar(mtm, target);
        app.setServicesMenu(Some(&services));
        app.setMainMenu(Some(&menubar));
    }
}

#[cfg(test)]
#[path = "tests/macos_menu_tests.rs"]
mod tests;
