//! App-wide activity for idle policies. A listener gets no text or event data.

use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

use crate::AppContext;

type Listener = Rc<dyn Fn()>;

#[derive(Default)]
pub(crate) struct InputActivity {
    listeners: RefCell<Rc<Vec<Listener>>>,
}

/// Holds an input subscription until drop. A subscription does not retain the app.
#[must_use = "Dropping the observer stops input notifications"]
pub struct InputActivityObserver {
    app: Weak<AppContext>,
    listener: Listener,
}

impl Drop for InputActivityObserver {
    fn drop(&mut self) {
        if let Some(app) = self.app.upgrade() {
            Rc::make_mut(&mut app.input_activity.listeners.borrow_mut())
                .retain(|item| !Rc::ptr_eq(item, &self.listener));
        }
    }
}

/// Observes input on every surface of the current application, including dialogs.
///
/// The shell reports presses, drags, scrolling, zoom, keys, text editing and
/// accessibility activation. Hover, layout and animation do not count. A gesture
/// may signal more than once. Use this for inactivity, never as proof of identity.
/// Call from a composition or inside the application's context.
pub fn observe_input_activity(listener: impl Fn() + 'static) -> InputActivityObserver {
    let app = crate::render_state::require_current_app_context("observing input activity");
    let listener: Listener = Rc::new(listener);
    Rc::make_mut(&mut app.input_activity.listeners.borrow_mut()).push(Rc::clone(&listener));
    InputActivityObserver {
        app: Rc::downgrade(&app),
        listener,
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl AppContext {
    /// Reports an input sample from a host. No event data leaves the dispatcher.
    pub fn notify_input_activity(&self) {
        // Registration can change in a callback. Copy the list only on those changes.
        let listeners = self.input_activity.listeners.borrow();
        if listeners.is_empty() {
            return;
        }
        let current = Rc::clone(&listeners);
        drop(listeners);
        for listener in current.iter() {
            listener();
        }
    }
}
