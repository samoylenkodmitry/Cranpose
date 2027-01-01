// The paste shortcut and the Paste action of the text menu, for apps that
// listen with `cranpose_services::rememberClipboardPastes`.

use std::rc::Rc;

use cranpose_services::{has_clipboard_paste_observers, publish_clipboard_paste, read_clipboard};
use cranpose_ui::{
    AppContext,
    clipboard_session::{PasteTurn, set_offer_paste},
};

// Offers the pastes of the app of `context` to its paste observers.
pub(crate) fn connect(context: &Rc<AppContext>) {
    context.enter(|| set_offer_paste(offer));
}

// A paste with markup beside its files is rich text whose text a field takes,
// as `web::paste` treats it.
fn offer(turn: PasteTurn) -> bool {
    if !has_clipboard_paste_observers() {
        return false;
    }
    let Ok(data) = read_clipboard() else {
        return false;
    };
    if turn == PasteTurn::BeforeField && (data.items.is_empty() || data.html.is_some()) {
        return false;
    }
    publish_clipboard_paste(data);
    true
}
