// A pad that fills a window, takes its focus and logs the keys that the window
// gets.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{remember, DisposableEffect, DisposableEffectResult};
use cranpose_ui::{composable, Box, BoxSpec, FocusRequester, KeyEventType, Modifier};

pub(crate) type KeyLog = Rc<RefCell<Vec<String>>>;

#[composable(no_skip)]
pub(crate) fn KeyPad(
    name: &'static str,
    log: KeyLog,
    modifier: Modifier,
    content: impl Fn() + 'static,
) {
    let focus = remember(FocusRequester::new).with(Clone::clone);
    let asked = focus.clone();
    DisposableEffect((), move |_| {
        asked.request_focus().expect("the pad takes the focus");
        DisposableEffectResult::default()
    });
    Box(
        modifier
            .fill_max_size()
            .on_key_event(move |event| {
                if event.type_() == KeyEventType::KeyDown {
                    log.borrow_mut().push(format!("{name}: {:?}", event.key()));
                }
                true
            })
            .focus_requester(&focus)
            .focusable(),
        BoxSpec::default(),
        content,
    );
}
