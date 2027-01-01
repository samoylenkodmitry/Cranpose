#![expect(unsafe_code, reason = "Objective-C messages to UIKit")]

//! Hands the elements of the app's screen to UIKit.

use std::{cell::RefCell, rc::Rc};

use block2::RcBlock;
use objc2::{MainThreadMarker, rc::Retained, runtime::AnyObject};
use objc2_foundation::{NSArray, NSObject};
use objc2_ui_kit::{NSObjectUIAccessibility, NSObjectUIAccessibilityContainer, UIView};

type Elements = Retained<NSArray<AnyObject>>;

// The view that holds the elements for VoiceOver, for the other readers and
// for UI tests.
pub(super) struct ElementHost {
    view: Retained<UIView>,
    // What a reader gets when it asks. Before iOS 17 UIKit asks nobody: the
    // view holds the elements itself.
    answer: Option<Rc<RefCell<Elements>>>,
}

impl ElementHost {
    // `on_read` runs at each read, on UIKit's main thread.
    pub(super) fn new(
        view: Retained<UIView>,
        on_read: impl Fn() + 'static,
        mtm: MainThreadMarker,
    ) -> Self {
        view.setAccessibilityIgnoresInvertColors(true);
        let host: &NSObject = view.as_ref();
        host.setIsAccessibilityElement(false, mtm);
        let answer = objc2::available!(ios = 17.0).then(|| {
            let answer = Rc::new(RefCell::new(NSArray::new()));
            let read = Rc::clone(&answer);
            let block: RcBlock<dyn Fn() -> *mut NSArray> = RcBlock::new(move || {
                on_read();
                let elements: Elements = read.borrow().clone();
                Retained::autorelease_ptr(elements)
            });
            let block = RcBlock::as_ptr(&block);
            // SAFETY: the block lives through both calls, and each copies it.
            unsafe {
                host.setAccessibilityElementsBlock(block, mtm);
                host.setAutomationElementsBlock(block, mtm);
            }
            answer
        });
        Self { view, answer }
    }

    pub(super) fn view(&self) -> &Retained<UIView> {
        &self.view
    }

    // Whether UIKit says when something reads the elements.
    pub(super) fn reports_reads(&self) -> bool {
        self.answer.is_some()
    }

    pub(super) fn hold(&self, elements: Elements, mtm: MainThreadMarker) {
        let Some(answer) = &self.answer else {
            let host: &NSObject = self.view.as_ref();
            // SAFETY: each member is a retained element or view, which both
            // properties take.
            unsafe {
                host.setAccessibilityElements(Some(&elements), mtm);
                host.setAutomationElements(Some(&elements), mtm);
            }
            return;
        };
        let replaced = answer.replace(elements);
        drop(replaced);
    }
}
