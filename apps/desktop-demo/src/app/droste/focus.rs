// Who gets the keys.

use cranpose_ui::FocusRequester;

pub(super) fn take_focus(focus: &FocusRequester) {
    if let Err(error) = focus.request_focus() {
        log::warn!("a part of the Droste wall could not take the keys: {error:?}");
    }
}
