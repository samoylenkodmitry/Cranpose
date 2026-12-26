// Native AppKit popup NSMenu for desktop text input and read-only selection on macOS.
#![expect(unsafe_code, reason = "Objective-C messages to AppKit")]

use std::cell::Cell;

use cranpose_ui::Point;
use objc2::{
    DeclaredClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::AnyObject, sel,
};
use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem, NSView};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSString, ns_string};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use super::text_edit_menu::{TextEditMenuModel, TextMenuAction};

const EMOJI_AND_SYMBOLS_TAG: isize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PopupChoice {
    Edit(TextMenuAction),
    EmojiAndSymbols,
}

impl PopupChoice {
    fn tag(self) -> isize {
        match self {
            Self::Edit(action) => isize::try_from(action.command_id()).unwrap_or(0),
            Self::EmojiAndSymbols => EMOJI_AND_SYMBOLS_TAG,
        }
    }

    fn from_tag(tag: isize) -> Option<Self> {
        if tag == EMOJI_AND_SYMBOLS_TAG {
            return Some(Self::EmojiAndSymbols);
        }
        usize::try_from(tag)
            .ok()
            .and_then(TextMenuAction::from_command_id)
            .map(Self::Edit)
    }
}

pub(crate) struct PopupTargetIvars {
    selected: Cell<Option<PopupChoice>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeTextContextMenuTarget"]
    #[ivars = PopupTargetIvars]
    pub(crate) struct PopupMenuTarget;

    unsafe impl NSObjectProtocol for PopupMenuTarget {}

    impl PopupMenuTarget {
        #[unsafe(method(cranposeContextAction:))]
        fn cranpose_context_action(&self, sender: Option<&NSMenuItem>) {
            let Some(sender) = sender else {
                return;
            };
            self.ivars()
                .selected
                .set(PopupChoice::from_tag(sender.tag()));
        }
    }
);

impl PopupMenuTarget {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(PopupTargetIvars {
            selected: Cell::new(None),
        });
        // SAFETY: `NSObject`'s designated initializer `init` initializes the newly allocated object.
        unsafe { msg_send![super(this), init] }
    }

    pub(crate) fn take_selected(&self) -> Option<PopupChoice> {
        self.ivars().selected.take()
    }
}

pub(crate) fn build_context_menu(
    mtm: MainThreadMarker,
    model: TextEditMenuModel,
    target: &PopupMenuTarget,
) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);

    if !model.is_editable() {
        for (title, action) in [
            (ns_string!("Copy"), TextMenuAction::Copy),
            (ns_string!("Select All"), TextMenuAction::SelectAll),
        ] {
            menu.addItem(&action_item(mtm, title, action, model, target));
        }
        return menu;
    }

    for (title, action) in [
        (ns_string!("Cut"), TextMenuAction::Cut),
        (ns_string!("Copy"), TextMenuAction::Copy),
        (ns_string!("Paste"), TextMenuAction::Paste),
        (ns_string!("Delete"), TextMenuAction::Delete),
        (ns_string!("Select All"), TextMenuAction::SelectAll),
    ] {
        menu.addItem(&action_item(mtm, title, action, model, target));
    }

    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&action_item(
        mtm,
        ns_string!("Undo"),
        TextMenuAction::Undo,
        model,
        target,
    ));
    menu.addItem(&action_item(
        mtm,
        ns_string!("Redo"),
        TextMenuAction::Redo,
        model,
        target,
    ));
    menu.addItem(&NSMenuItem::separatorItem(mtm));

    let transformations_menu =
        NSMenu::initWithTitle(NSMenu::alloc(mtm), ns_string!("Transformations"));
    transformations_menu.setAutoenablesItems(false);
    for (title, action) in [
        (
            ns_string!("Make Upper Case"),
            TextMenuAction::TransformUppercase,
        ),
        (
            ns_string!("Make Lower Case"),
            TextMenuAction::TransformLowercase,
        ),
        (
            ns_string!("Capitalize"),
            TextMenuAction::TransformCapitalize,
        ),
    ] {
        transformations_menu.addItem(&action_item(mtm, title, action, model, target));
    }
    let transformations_item = plain_item(mtm, ns_string!("Transformations"), None);
    transformations_item.setEnabled(model.is_enabled(TextMenuAction::TransformUppercase));
    transformations_item.setSubmenu(Some(&transformations_menu));
    menu.addItem(&transformations_item);

    let emoji = plain_item(
        mtm,
        ns_string!("Emoji & Symbols"),
        Some(sel!(cranposeContextAction:)),
    );
    emoji.setTag(PopupChoice::EmojiAndSymbols.tag());
    emoji.setEnabled(true);
    let target_obj: &AnyObject = target.as_ref();
    // SAFETY: `target` stays retained on the stack across the entire synchronous popup call.
    unsafe { emoji.setTarget(Some(target_obj)) };
    menu.addItem(&emoji);

    menu
}

pub(crate) fn show_popup(
    window: &dyn Window,
    position: Point,
    model: TextEditMenuModel,
) -> Option<TextMenuAction> {
    let mtm = MainThreadMarker::new()?;
    let RawWindowHandle::AppKit(handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    // SAFETY: winit hands out the content NSView of the open window, and the
    // desktop event loop runs on AppKit's main thread.
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };

    let target = PopupMenuTarget::new(mtm);
    let menu = build_context_menu(mtm, model, &target);

    let y = if view.isFlipped() {
        f64::from(position.y)
    } else {
        view.bounds().size.height - f64::from(position.y)
    };
    let location = NSPoint::new(f64::from(position.x), y);
    let _: bool = menu.popUpMenuPositioningItem_atLocation_inView(None, location, Some(view));

    match target.take_selected() {
        Some(PopupChoice::Edit(action)) => Some(action),
        Some(PopupChoice::EmojiAndSymbols) => {
            NSApplication::sharedApplication(mtm).orderFrontCharacterPalette(None);
            None
        }
        None => None,
    }
}

fn action_item(
    mtm: MainThreadMarker,
    title: &NSString,
    action: TextMenuAction,
    model: TextEditMenuModel,
    target: &PopupMenuTarget,
) -> Retained<NSMenuItem> {
    let menu_item = plain_item(mtm, title, Some(sel!(cranposeContextAction:)));
    menu_item.setTag(PopupChoice::Edit(action).tag());
    menu_item.setEnabled(model.is_enabled(action));
    let target_obj: &AnyObject = target.as_ref();
    // SAFETY: `target` stays retained for the lifetime of the synchronous popup call
    // and implements `cranposeContextAction:`.
    unsafe { menu_item.setTarget(Some(target_obj)) };
    menu_item
}

fn plain_item(
    mtm: MainThreadMarker,
    title: &NSString,
    action: Option<objc2::runtime::Sel>,
) -> Retained<NSMenuItem> {
    // SAFETY: `action` is either `None` or our `PopupMenuTarget`'s `cranposeContextAction:`.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            title,
            action,
            ns_string!(""),
        )
    }
}
