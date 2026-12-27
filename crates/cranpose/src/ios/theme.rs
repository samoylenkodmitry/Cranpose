#![expect(
    unsafe_code,
    reason = "UIKit delivers view trait changes on the main thread"
)]

use std::{cell::Cell, rc::Rc};

use block2::RcBlock;
use cranpose_services::SystemTheme;
use objc2::{
    ClassType, DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::AnyObject,
};
use objc2_foundation::{NSArray, NSObjectProtocol};
use objc2_ui_kit::{
    UITraitCollection, UITraitEnvironment, UITraitUserInterfaceStyle, UIUserInterfaceStyle, UIView,
};
use winit::event_loop::EventLoopProxy;

#[derive(Default)]
pub(super) struct ThemeChanges {
    pending: Rc<Cell<Option<SystemTheme>>>,
}

impl ThemeChanges {
    pub(super) fn observe(&self, view: &UIView, proxy: EventLoopProxy) {
        self.pending.set(current(view));
        let observer = Observer {
            pending: Rc::clone(&self.pending),
            proxy,
        };
        if objc2::available!(ios = 17.0) {
            let traits =
                NSArray::<AnyObject>::from_slice(&[UITraitUserInterfaceStyle::class().as_ref()]);
            let block = RcBlock::new(move |view: &UIView, _: &UITraitCollection| {
                observer.publish(view);
            });
            // UIKit owns the registration for the lifetime of the observed view.
            let _: Retained<AnyObject> =
                unsafe { msg_send![view, registerForTraitChanges: &*traits, withHandler: &*block] };
        } else {
            let allocated = TraitListener::alloc(view.mtm()).set_ivars(observer);
            let listener: Retained<TraitListener> = unsafe { msg_send![super(allocated), init] };
            listener.setUserInteractionEnabled(false);
            view.addSubview(&listener);
        }
    }

    pub(super) fn take(&self) -> Option<SystemTheme> {
        self.pending.take()
    }
}

fn current(view: &UIView) -> Option<SystemTheme> {
    // UIView and its inherited traits are accessed on the main thread.
    match unsafe { view.traitCollection().userInterfaceStyle() } {
        UIUserInterfaceStyle::Dark => Some(SystemTheme::Dark),
        UIUserInterfaceStyle::Light => Some(SystemTheme::Light),
        _ => None,
    }
}

struct Observer {
    pending: Rc<Cell<Option<SystemTheme>>>,
    proxy: EventLoopProxy,
}

impl Observer {
    fn publish(&self, view: &UIView) {
        if let Some(theme) = current(view)
            && self.pending.replace(Some(theme)).is_none()
        {
            self.proxy.wake_up();
        }
    }
}

// Earlier UIKit versions deliver changes to a view in the same hierarchy.
define_class!(
    #[unsafe(super(UIView))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeTraitListener"]
    #[ivars = Observer]
    struct TraitListener;

    unsafe impl NSObjectProtocol for TraitListener {}

    impl TraitListener {
        #[unsafe(method(traitCollectionDidChange:))]
        fn changed(&self, previous: Option<&UITraitCollection>) {
            let _: () = unsafe { msg_send![super(self), traitCollectionDidChange: previous] };
            self.ivars().publish(self);
        }
    }
);
