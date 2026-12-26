#![expect(unsafe_code, reason = "Objective-C messages to UIKit")]

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_ui::{
    ContentType, ImeEditorState, Rect,
    text_input_session::{PlatformTextInputHandler, set_platform_text_input_handler},
};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
    rc::{Allocated, Retained},
    runtime::{AnyClass, AnyObject, ProtocolObject, Sel},
    sel,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSArray, NSComparisonResult, NSNotFound, NSObject, NSObjectProtocol, NSRange, NSString,
};
use objc2_ui_kit::{
    NSObjectUIAccessibility, NSWritingDirection, UIAccessibilityConvertFrameToScreenCoordinates,
    UIAccessibilityIdentification, UIKeyInput, UIKeyboardType, UIResponder, UIReturnKeyType,
    UITextAutocapitalizationType, UITextAutocorrectionType, UITextContentType, UITextInput,
    UITextInputDelegate, UITextInputStringTokenizer, UITextInputTokenizer, UITextInputTraits,
    UITextLayoutDirection, UITextPosition, UITextRange, UITextSelectionRect,
    UITextSpellCheckingType, UITextStorageDirection, UIView,
};

use super::{
    clipboard::{pasteboard_has_strings, read_pasteboard_text, write_pasteboard_text},
    hardware_keys::HardwareKeysView,
    ime_mirror::{
        DelegateChange, ImeMirrorState, byte_for_point, caret_window_rect, mutate_mirror,
        range_window_rect, read_caret_geom, read_field_bounds, set_keyboard_hiding, shift_utf16,
        sync_mirror_state, utf16_offset, with_mirror,
    },
    input_method_uikit::{ios_capitalization, ios_keyboard_type, ios_return_key},
    scene::{install_keyboard_frame_observer, root_view},
};
pub(crate) use super::{
    ime_mirror::{
        ImeOp, keyboard_poll_active, queue_op, set_caret_geometry, set_field_bounds, set_wake,
    },
    scene::poll_keyboard_bottom_inset,
};

pub(crate) fn set_mirror(state: ImeEditorState) {
    let Some(sync) = sync_mirror_state(state) else {
        return;
    };
    if let Some(change) = sync.notify_delegate {
        tell_input_delegate(change);
    }
    if sync.reload_keyboard {
        reload_keyboard();
    }
}

fn reload_keyboard() {
    if MainThreadMarker::new().is_none() {
        return;
    }
    crate::thread_state::with(|state| {
        let view = state.ios.key_input_view.borrow().clone();
        if let Some(view) = view
            && view.isFirstResponder()
        {
            view.reloadInputViews();
        }
    });
}

fn tell_input_delegate(change: DelegateChange) {
    if MainThreadMarker::new().is_none() {
        return;
    }
    crate::thread_state::with(|state| {
        let view = state.ios.key_input_view.borrow().clone();
        if let Some(view) = view {
            view.notify_input_delegate(change);
        }
    });
}

pub(crate) fn describe_for_reader(
    label: &str,
    hint: Option<&str>,
    value: Option<&str>,
    frame: CGRect,
    host: &UIView,
    identifier: &str,
) -> Option<Retained<AnyObject>> {
    let mtm = MainThreadMarker::new()?;
    let view = crate::thread_state::with(|state| state.ios.key_input_view.borrow().clone())?;
    if !view.isFirstResponder() {
        return None;
    }
    if let Some(parent) = view.superview() {
        view.setFrame(host.convertRect_toView(frame, Some(&parent)));
    }
    let object: &NSObject = &view;
    object.setIsAccessibilityElement(true, mtm);
    object.setAccessibilityLabel(Some(&NSString::from_str(label)), mtm);
    object.setAccessibilityHint(hint.map(NSString::from_str).as_deref(), mtm);
    object.setAccessibilityValue(value.map(NSString::from_str).as_deref(), mtm);
    object.setAccessibilityFrame(
        UIAccessibilityConvertFrameToScreenCoordinates(frame, host),
        mtm,
    );
    view.setAccessibilityIdentifier(Some(&NSString::from_str(identifier)));
    Some(view.into())
}

pub(crate) fn reader_input_active() -> bool {
    crate::thread_state::with(|state| {
        state
            .ios
            .key_input_view
            .borrow()
            .as_ref()
            .is_some_and(|view| view.isFirstResponder())
    })
}

pub(crate) fn hide_from_reader() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let view = crate::thread_state::with(|state| state.ios.key_input_view.borrow().clone());
    if let Some(view) = view {
        let object: &NSObject = &view;
        object.setIsAccessibilityElement(false, mtm);
    }
}

fn native_rect(rect: Rect) -> CGRect {
    CGRect::new(
        CGPoint::new(rect.x as f64, rect.y as f64),
        CGSize::new(rect.width as f64, rect.height as f64),
    )
}

fn ios_content_type(content_type: ContentType) -> &'static UITextContentType {
    use objc2_ui_kit::{
        UITextContentTypeCreditCardNumber, UITextContentTypeEmailAddress,
        UITextContentTypeFullStreetAddress, UITextContentTypeName, UITextContentTypeNewPassword,
        UITextContentTypeOneTimeCode, UITextContentTypePassword, UITextContentTypePostalCode,
        UITextContentTypeTelephoneNumber, UITextContentTypeUsername,
    };
    // SAFETY: UIKit defines these constants for the process's lifetime.
    unsafe {
        match content_type {
            ContentType::Username | ContentType::NewUsername => UITextContentTypeUsername,
            ContentType::Password => UITextContentTypePassword,
            ContentType::NewPassword => UITextContentTypeNewPassword,
            ContentType::EmailAddress => UITextContentTypeEmailAddress,
            ContentType::PhoneNumber => UITextContentTypeTelephoneNumber,
            ContentType::PersonFullName => UITextContentTypeName,
            ContentType::PostalAddress => UITextContentTypeFullStreetAddress,
            ContentType::PostalCode => UITextContentTypePostalCode,
            ContentType::CreditCardNumber => UITextContentTypeCreditCardNumber,
            ContentType::SmsOtpCode => UITextContentTypeOneTimeCode,
        }
    }
}

define_class!(
    #[unsafe(super(UITextPosition))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeTextPosition"]
    #[ivars = usize]
    struct TextPosition;

    unsafe impl NSObjectProtocol for TextPosition {}
);

impl TextPosition {
    fn make(offset: usize, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(offset);
        unsafe { msg_send![super(this), init] }
    }
    fn offset(pos: &UITextPosition) -> usize {
        pos.downcast_ref::<Self>().map_or(0, |p| *p.ivars())
    }
}

define_class!(
    #[unsafe(super(UITextRange))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeTextRange"]
    #[ivars = (usize, usize)]
    struct TextRange;

    unsafe impl NSObjectProtocol for TextRange {}

    impl TextRange {
        #[unsafe(method(isEmpty))]
        fn is_empty(&self) -> bool {
            let (s, e) = *self.ivars();
            s == e
        }
        #[unsafe(method_id(start))]
        fn start(&self) -> Retained<UITextPosition> {
            let (s, _) = *self.ivars();
            let pos: Retained<TextPosition> = TextPosition::make(s, self.mtm());
            unsafe { Retained::cast_unchecked(pos) }
        }
        #[unsafe(method_id(end))]
        fn end(&self) -> Retained<UITextPosition> {
            let (_, e) = *self.ivars();
            let pos: Retained<TextPosition> = TextPosition::make(e, self.mtm());
            unsafe { Retained::cast_unchecked(pos) }
        }
    }
);

impl TextRange {
    fn make(start: usize, end: usize, mtm: MainThreadMarker) -> Retained<Self> {
        let ordered = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let this = Self::alloc(mtm).set_ivars(ordered);
        unsafe { msg_send![super(this), init] }
    }
    fn bounds(range: &UITextRange) -> (usize, usize) {
        range.downcast_ref::<Self>().map_or((0, 0), |r| *r.ivars())
    }
}

struct SelectionRectIvars {
    rect: CGRect,
    contains_start: bool,
    contains_end: bool,
}

define_class!(
    #[unsafe(super(UITextSelectionRect))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeSelectionRect"]
    #[ivars = SelectionRectIvars]
    struct SelectionRect;

    unsafe impl NSObjectProtocol for SelectionRect {}

    impl SelectionRect {
        #[unsafe(method(rect))]
        fn rect(&self) -> CGRect {
            self.ivars().rect
        }
        #[unsafe(method(writingDirection))]
        fn writing_direction(&self) -> NSWritingDirection {
            NSWritingDirection::LeftToRight
        }
        #[unsafe(method(containsStart))]
        fn contains_start(&self) -> bool {
            self.ivars().contains_start
        }
        #[unsafe(method(containsEnd))]
        fn contains_end(&self) -> bool {
            self.ivars().contains_end
        }
        #[unsafe(method(isVertical))]
        fn is_vertical(&self) -> bool {
            false
        }
    }
);

impl SelectionRect {
    fn make(
        rect: CGRect,
        contains_start: bool,
        contains_end: bool,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SelectionRectIvars {
            rect,
            contains_start,
            contains_end,
        });
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeEditMenuDelegate"]
    #[ivars = Cell<CGRect>]
    struct EditMenuDelegate;

    unsafe impl NSObjectProtocol for EditMenuDelegate {}

    impl EditMenuDelegate {
        #[unsafe(method(editMenuInteraction:targetRectForConfiguration:))]
        fn target_rect_for_configuration(
            &self,
            _interaction: &AnyObject,
            _configuration: &AnyObject,
        ) -> CGRect {
            self.ivars().get()
        }
    }
);

impl EditMenuDelegate {
    fn make(target_rect: CGRect, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Cell::new(target_rect));
        unsafe { msg_send![super(this), init] }
    }
}

fn upos(pos: Retained<TextPosition>) -> Retained<UITextPosition> {
    unsafe { Retained::cast_unchecked(pos) }
}
fn urange(range: Retained<TextRange>) -> Retained<UITextRange> {
    unsafe { Retained::cast_unchecked(range) }
}

struct EditMenuState {
    interaction: Retained<AnyObject>,
    delegate: Retained<EditMenuDelegate>,
}

pub(crate) struct KeyInputIvars {
    delegate: RefCell<Option<Retained<ProtocolObject<dyn UITextInputDelegate>>>>,
    edit_menu: RefCell<Option<EditMenuState>>,
}

define_class!(
    #[unsafe(super(UIView))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeKeyInputView"]
    #[ivars = KeyInputIvars]
    pub(crate) struct KeyInputView;

    unsafe impl NSObjectProtocol for KeyInputView {}

    unsafe impl UITextInputTraits for KeyInputView {
        #[unsafe(method(keyboardType))]
        fn keyboard_type(&self) -> UIKeyboardType {
            ios_keyboard_type(with_mirror(|m| m.keyboard).keyboard_type)
        }

        #[unsafe(method(returnKeyType))]
        fn return_key_type(&self) -> UIReturnKeyType {
            ios_return_key(with_mirror(|m| m.keyboard.ime_action.resolve(m.single_line)))
        }

        #[unsafe(method(autocapitalizationType))]
        fn autocapitalization_type(&self) -> UITextAutocapitalizationType {
            ios_capitalization(with_mirror(|m| m.keyboard).capitalization)
        }

        #[unsafe(method(autocorrectionType))]
        fn autocorrection_type(&self) -> UITextAutocorrectionType {
            if with_mirror(|m| m.keyboard.corrects()) {
                UITextAutocorrectionType::Yes
            } else {
                UITextAutocorrectionType::No
            }
        }

        #[unsafe(method(spellCheckingType))]
        fn spell_checking_type(&self) -> UITextSpellCheckingType {
            if with_mirror(|m| m.keyboard.corrects()) {
                UITextSpellCheckingType::Yes
            } else {
                UITextSpellCheckingType::No
            }
        }

        #[unsafe(method(isSecureTextEntry))]
        fn is_secure_text_entry(&self) -> bool {
            with_mirror(|m| m.keyboard.keyboard_type.is_password())
        }

        #[unsafe(method_id(textContentType))]
        fn text_content_type(&self) -> Option<Retained<UITextContentType>> {
            with_mirror(|m| m.keyboard.content_type)
                .map(ios_content_type)
                .map(Retained::from)
        }
    }

    unsafe impl UIKeyInput for KeyInputView {
        #[unsafe(method(hasText))]
        fn has_text(&self) -> bool {
            with_mirror(|m| !m.text.is_empty())
        }

        #[unsafe(method(insertText:))]
        fn insert_text(&self, text: &NSString) {
            let text = text.to_string();
            if let Some(op) = mutate_mirror(|m| m.insert_text(&text)).flatten() {
                queue_op(op);
            }
        }

        #[unsafe(method(deleteBackward))]
        fn delete_backward(&self) {
            if let Some(op) = mutate_mirror(ImeMirrorState::delete_backward).flatten() {
                queue_op(op);
            }
        }
    }

    unsafe impl UITextInput for KeyInputView {
        #[unsafe(method_id(textInRange:))]
        fn text_in_range(&self, range: &UITextRange) -> Option<Retained<NSString>> {
            let (s, e) = TextRange::bounds(range);
            with_mirror(|m| {
                let (s, e) = (s.min(m.text.len()), e.min(m.text.len()));
                let text = m.text.get(s..e).filter(|_| s <= e).unwrap_or("");
                Some(NSString::from_str(text))
            })
        }

        #[unsafe(method(replaceRange:withText:))]
        fn replace_range_with_text(&self, range: &UITextRange, text: &NSString) {
            let (s, e) = TextRange::bounds(range);
            let text = text.to_string();
            if let Some(op) = mutate_mirror(|m| m.apply_replace(s, e, &text)).flatten() {
                queue_op(op);
            }
        }

        #[unsafe(method_id(selectedTextRange))]
        fn selected_text_range(&self) -> Option<Retained<UITextRange>> {
            let sel = with_mirror(|m| m.sel);
            Some(urange(TextRange::make(sel.0, sel.1, self.mtm())))
        }

        #[unsafe(method(setSelectedTextRange:))]
        fn set_selected_text_range(&self, range: Option<&UITextRange>) {
            if let Some(range) = range {
                let (s, e) = TextRange::bounds(range);
                if let Some(op) = mutate_mirror(|m| m.set_selection(s, e)) {
                    queue_op(op);
                }
            }
        }

        #[unsafe(method_id(markedTextRange))]
        fn marked_text_range(&self) -> Option<Retained<UITextRange>> {
            with_mirror(|m| m.marked).map(|(s, e)| urange(TextRange::make(s, e, self.mtm())))
        }

        #[unsafe(method_id(markedTextStyle))]
        fn marked_text_style(
            &self,
        ) -> Option<Retained<objc2_foundation::NSDictionary<NSString, AnyObject>>> {
            None
        }

        #[unsafe(method(setMarkedTextStyle:))]
        fn set_marked_text_style(
            &self,
            _style: Option<&objc2_foundation::NSDictionary<NSString, AnyObject>>,
        ) {
        }

        #[unsafe(method(setMarkedText:selectedRange:))]
        fn set_marked_text_selected_range(&self, marked: Option<&NSString>, sel: NSRange) {
            let text = marked.map_or_default(ToString::to_string);
            let sentinel = NSNotFound as usize;
            if let Some(op) = mutate_mirror(|m| {
                m.set_marked_text(&text, sel.location, sel.length, sentinel)
            })
            .flatten()
            {
                queue_op(op);
            }
        }

        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {
            if let Some(op) = mutate_mirror(ImeMirrorState::unmark_text).flatten() {
                queue_op(op);
            }
        }

        #[unsafe(method_id(beginningOfDocument))]
        fn beginning_of_document(&self) -> Retained<UITextPosition> {
            upos(TextPosition::make(0, self.mtm()))
        }

        #[unsafe(method_id(endOfDocument))]
        fn end_of_document(&self) -> Retained<UITextPosition> {
            upos(TextPosition::make(with_mirror(|m| m.text.len()), self.mtm()))
        }

        #[unsafe(method_id(textRangeFromPosition:toPosition:))]
        fn text_range_from_to(
            &self,
            from: &UITextPosition,
            to: &UITextPosition,
        ) -> Option<Retained<UITextRange>> {
            Some(urange(TextRange::make(
                TextPosition::offset(from),
                TextPosition::offset(to),
                self.mtm(),
            )))
        }

        #[unsafe(method_id(positionFromPosition:offset:))]
        fn position_from_offset(
            &self,
            position: &UITextPosition,
            offset: isize,
        ) -> Option<Retained<UITextPosition>> {
            let from = TextPosition::offset(position);
            let byte = with_mirror(|m| shift_utf16(&m.text, from.min(m.text.len()), offset));
            Some(upos(TextPosition::make(byte, self.mtm())))
        }

        #[unsafe(method_id(positionFromPosition:inDirection:offset:))]
        fn position_from_in_direction_offset(
            &self,
            position: &UITextPosition,
            direction: UITextLayoutDirection,
            offset: isize,
        ) -> Option<Retained<UITextPosition>> {
            let signed = match direction {
                UITextLayoutDirection::Left | UITextLayoutDirection::Up => -offset,
                _ => offset,
            };
            let from = TextPosition::offset(position);
            let byte = with_mirror(|m| shift_utf16(&m.text, from.min(m.text.len()), signed));
            Some(upos(TextPosition::make(byte, self.mtm())))
        }

        #[unsafe(method(comparePosition:toPosition:))]
        fn compare_position(
            &self,
            position: &UITextPosition,
            other: &UITextPosition,
        ) -> NSComparisonResult {
            TextPosition::offset(position)
                .cmp(&TextPosition::offset(other))
                .into()
        }

        #[unsafe(method(offsetFromPosition:toPosition:))]
        fn offset_from_to(&self, from: &UITextPosition, to: &UITextPosition) -> isize {
            let (from, to) = (TextPosition::offset(from), TextPosition::offset(to));
            with_mirror(|m| utf16_offset(&m.text, from.min(m.text.len()), to.min(m.text.len())))
        }

        #[unsafe(method_id(tokenizer))]
        fn tokenizer(&self) -> Retained<ProtocolObject<dyn UITextInputTokenizer>> {
            let responder: &UIResponder = self;
            let tok = unsafe {
                UITextInputStringTokenizer::initWithTextInput(
                    UITextInputStringTokenizer::alloc(self.mtm()),
                    responder,
                )
            };
            ProtocolObject::from_retained(tok)
        }

        #[unsafe(method_id(positionWithinRange:farthestInDirection:))]
        fn position_within_range(
            &self,
            range: &UITextRange,
            direction: UITextLayoutDirection,
        ) -> Option<Retained<UITextPosition>> {
            let (s, e) = TextRange::bounds(range);
            let byte = match direction {
                UITextLayoutDirection::Left | UITextLayoutDirection::Up => s,
                _ => e,
            };
            Some(upos(TextPosition::make(byte, self.mtm())))
        }

        #[unsafe(method_id(characterRangeByExtendingPosition:inDirection:))]
        fn character_range_by_extending(
            &self,
            position: &UITextPosition,
            direction: UITextLayoutDirection,
        ) -> Option<Retained<UITextRange>> {
            let from = TextPosition::offset(position);
            let (s, e) = with_mirror(|m| {
                let p = from.min(m.text.len());
                match direction {
                    UITextLayoutDirection::Left | UITextLayoutDirection::Up => {
                        (shift_utf16(&m.text, p, -1), p)
                    }
                    _ => (p, shift_utf16(&m.text, p, 1)),
                }
            });
            Some(urange(TextRange::make(s, e, self.mtm())))
        }

        #[unsafe(method(baseWritingDirectionForPosition:inDirection:))]
        fn base_writing_direction(
            &self,
            _position: &UITextPosition,
            _direction: UITextStorageDirection,
        ) -> NSWritingDirection {
            NSWritingDirection::LeftToRight
        }

        #[unsafe(method(setBaseWritingDirection:forRange:))]
        fn set_base_writing_direction(&self, _dir: NSWritingDirection, _range: &UITextRange) {}

        #[unsafe(method(firstRectForRange:))]
        fn first_rect_for_range(&self, range: &UITextRange) -> CGRect {
            let (s, e) = TextRange::bounds(range);
            let geom = read_caret_geom();
            let bounds = read_field_bounds();
            with_mirror(|m| range_window_rect(geom.as_ref(), bounds, &m.text, s, e))
                .map_or(CGRect::ZERO, |r| self.view_rect_from_window(native_rect(r)))
        }

        #[unsafe(method(caretRectForPosition:))]
        fn caret_rect_for_position(&self, position: &UITextPosition) -> CGRect {
            let geom = read_caret_geom();
            let bounds = read_field_bounds();
            let byte = TextPosition::offset(position);
            with_mirror(|m| caret_window_rect(geom.as_ref(), bounds, &m.text, byte))
                .map_or(CGRect::ZERO, |r| self.view_rect_from_window(native_rect(r)))
        }

        #[unsafe(method_id(selectionRectsForRange:))]
        fn selection_rects_for_range(
            &self,
            range: &UITextRange,
        ) -> Retained<NSArray<UITextSelectionRect>> {
            self.selection_rects_impl(range)
        }

        #[unsafe(method_id(closestPositionToPoint:))]
        fn closest_position_to_point(&self, point: CGPoint) -> Option<Retained<UITextPosition>> {
            let byte = self.byte_at_view_point(point).unwrap_or_else(|| with_mirror(|m| m.text.len()));
            Some(upos(TextPosition::make(byte, self.mtm())))
        }

        #[unsafe(method_id(closestPositionToPoint:withinRange:))]
        fn closest_position_to_point_within(
            &self,
            point: CGPoint,
            range: &UITextRange,
        ) -> Option<Retained<UITextPosition>> {
            let (s, e) = TextRange::bounds(range);
            let byte = self.byte_at_view_point(point).unwrap_or(s).clamp(s, e);
            Some(upos(TextPosition::make(byte, self.mtm())))
        }

        #[unsafe(method_id(characterRangeAtPoint:))]
        fn character_range_at_point(&self, point: CGPoint) -> Option<Retained<UITextRange>> {
            let byte = self.byte_at_view_point(point).unwrap_or_else(|| with_mirror(|m| m.text.len()));
            Some(urange(TextRange::make(byte, byte, self.mtm())))
        }

        #[unsafe(method_id(inputDelegate))]
        fn input_delegate(&self) -> Option<Retained<ProtocolObject<dyn UITextInputDelegate>>> {
            self.ivars().delegate.borrow().clone()
        }

        #[unsafe(method(setInputDelegate:))]
        fn set_input_delegate(&self, delegate: Option<&ProtocolObject<dyn UITextInputDelegate>>) {
            *self.ivars().delegate.borrow_mut() = delegate.map(Message::retain);
        }
    }

    impl KeyInputView {
        #[unsafe(method(canBecomeFirstResponder))]
        fn can_become_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(canPerformAction:withSender:))]
        fn can_perform_action(&self, action: Sel, sender: Option<&AnyObject>) -> bool {
            if let Some(allowed) = self.handles_edit_action(action) {
                allowed
            } else {
                // SAFETY: forwarding unhandled responder actions up the UIView chain.
                let handled: bool =
                    unsafe { msg_send![super(self), canPerformAction: action, withSender: sender] };
                handled
            }
        }

        #[unsafe(method(cut:))]
        fn action_cut(&self, _sender: Option<&AnyObject>) {
            let cut = mutate_mirror(|m| {
                let text = m.selected_slice_for_copy()?.to_owned();
                let (s, e) = m.ordered_sel();
                Some((text, m.apply_replace(s, e, "")?))
            })
            .flatten();
            if let Some((text, op)) = cut {
                write_pasteboard_text(&text);
                queue_op(op);
            }
        }

        #[unsafe(method(copy:))]
        fn action_copy(&self, _sender: Option<&AnyObject>) {
            if let Some(text) = with_mirror(|m| m.selected_slice_for_copy().map(str::to_owned)) {
                write_pasteboard_text(&text);
            }
        }

        #[unsafe(method(paste:))]
        fn action_paste(&self, _sender: Option<&AnyObject>) {
            if let Some(text) = read_pasteboard_text()
                && let Some(op) = mutate_mirror(|m| {
                    let (s, e) = m.marked.unwrap_or(m.sel);
                    m.apply_replace(s, e, &text)
                })
                .flatten()
            {
                queue_op(op);
            }
        }

        #[unsafe(method(selectAll:))]
        fn action_select_all(&self, _sender: Option<&AnyObject>) {
            if let Some((finish, select)) = mutate_mirror(|m| {
                let finish = m.unmark_text();
                let len = m.text.len();
                (finish, m.set_selection(0, len))
            }) {
                if let Some(op) = finish {
                    queue_op(op);
                }
                queue_op(select);
            }
        }

        #[unsafe(method(delete:))]
        fn action_delete(&self, _sender: Option<&AnyObject>) {
            if let Some(op) = mutate_mirror(|m| {
                let (s, e) = m.ordered_sel();
                (s < e).then(|| m.apply_replace(s, e, "")).flatten()
            })
            .flatten()
            {
                queue_op(op);
            }
        }
    }
);

impl KeyInputView {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(KeyInputIvars {
            delegate: RefCell::new(None),
            edit_menu: RefCell::new(None),
        });
        unsafe { msg_send![super(this), init] }
    }

    fn byte_at_view_point(&self, view_point: CGPoint) -> Option<usize> {
        let window_point = self.window_point_from_view(view_point);
        let geom = read_caret_geom()?;
        Some(with_mirror(|m| {
            byte_for_point(
                &geom,
                &m.text,
                (window_point.x as f32, window_point.y as f32),
            )
        }))
    }

    fn selection_rects_impl(&self, range: &UITextRange) -> Retained<NSArray<UITextSelectionRect>> {
        let (s, e) = TextRange::bounds(range);
        if s >= e {
            return NSArray::new();
        }
        let geom = read_caret_geom();
        let bounds = read_field_bounds();
        let Some(window_rect) =
            with_mirror(|m| range_window_rect(geom.as_ref(), bounds, &m.text, s, e))
        else {
            return NSArray::new();
        };
        let rect = self.view_rect_from_window(native_rect(window_rect));
        let sel_rect = SelectionRect::make(rect, true, true, self.mtm());
        let base: Retained<UITextSelectionRect> = unsafe { Retained::cast_unchecked(sel_rect) };
        NSArray::from_retained_slice(&[base])
    }

    fn handles_edit_action(&self, action: Sel) -> Option<bool> {
        if action == sel!(cut:) || action == sel!(copy:) {
            Some(with_mirror(ImeMirrorState::can_cut_or_copy))
        } else if action == sel!(paste:) {
            Some(pasteboard_has_strings())
        } else if action == sel!(selectAll:) {
            Some(with_mirror(ImeMirrorState::can_select_all))
        } else if action == sel!(delete:) {
            Some(with_mirror(ImeMirrorState::can_delete))
        } else {
            None
        }
    }

    fn view_rect_from_window(&self, window_rect: CGRect) -> CGRect {
        match root_view(self) {
            Some(root) => root.convertRect_toView(window_rect, Some(self)),
            None if self.window().is_some() => self.convertRect_fromView(window_rect, None),
            None => window_rect,
        }
    }

    fn view_point_from_window(&self, window_point: CGPoint) -> CGPoint {
        match root_view(self) {
            Some(root) => root.convertPoint_toView(window_point, Some(self)),
            None if self.window().is_some() => self.convertPoint_fromView(window_point, None),
            None => window_point,
        }
    }

    fn window_point_from_view(&self, view_point: CGPoint) -> CGPoint {
        match root_view(self) {
            Some(root) => self.convertPoint_toView(view_point, Some(&root)),
            None if self.window().is_some() => self.convertPoint_toView(view_point, None),
            None => view_point,
        }
    }

    fn notify_input_delegate(&self, change: DelegateChange) {
        let delegate = self.ivars().delegate.borrow().clone();
        let Some(delegate) = delegate else {
            return;
        };
        let input: &ProtocolObject<dyn UITextInput> = ProtocolObject::from_ref(self);
        match change {
            DelegateChange::Text => {
                delegate.textWillChange(Some(input));
                delegate.textDidChange(Some(input));
            }
            DelegateChange::Selection => {
                delegate.selectionWillChange(Some(input));
                delegate.selectionDidChange(Some(input));
            }
        }
    }

    fn ensure_edit_menu_interaction(
        &self,
        interaction_cls: &AnyClass,
        target_rect: CGRect,
    ) -> Option<Retained<AnyObject>> {
        let existing = self.ivars().edit_menu.borrow().as_ref().map(|state| {
            state.delegate.ivars().set(target_rect);
            state.interaction.clone()
        });
        if let Some(interaction) = existing {
            return Some(interaction);
        }
        let delegate = EditMenuDelegate::make(target_rect, self.mtm());
        // SAFETY: `UIEditMenuInteraction` responds to `+alloc` and `-initWithDelegate:`.
        let allocated: Allocated<AnyObject> = unsafe { msg_send![interaction_cls, alloc] };
        let interaction: Option<Retained<AnyObject>> =
            unsafe { msg_send![allocated, initWithDelegate: &*delegate] };
        let interaction = interaction?;
        // SAFETY: `UIView` owns added `UIInteraction` instances.
        let _: () = unsafe { msg_send![self, addInteraction: &*interaction] };
        *self.ivars().edit_menu.borrow_mut() = Some(EditMenuState {
            interaction: interaction.clone(),
            delegate,
        });
        Some(interaction)
    }

    fn edit_menu_target_rect(&self, local_point: CGPoint) -> CGRect {
        let geom = read_caret_geom();
        let bounds = read_field_bounds();
        let window_rect = with_mirror(|m| {
            let (s, e) = m.ordered_sel();
            if s < e {
                range_window_rect(geom.as_ref(), bounds, &m.text, s, e)
            } else {
                caret_window_rect(geom.as_ref(), bounds, &m.text, s)
            }
        });
        window_rect.map_or_else(
            || CGRect::new(local_point, CGSize::new(1.0, 1.0)),
            |rect| self.view_rect_from_window(native_rect(rect)),
        )
    }

    #[expect(
        dead_code,
        reason = "available on KeyInputView for native UIEditMenuInteraction presentation"
    )]
    pub(crate) fn present_edit_menu(&self, anchor_point: CGPoint) {
        if self.window().is_none() {
            return;
        }
        if !self.isFirstResponder() {
            self.becomeFirstResponder();
        }
        let local_point = self.view_point_from_window(anchor_point);
        let target_rect = self.edit_menu_target_rect(local_point);
        if let Some(interaction_cls) = AnyClass::get(c"UIEditMenuInteraction")
            && let Some(config_cls) = AnyClass::get(c"UIEditMenuConfiguration")
            && let Some(interaction) =
                self.ensure_edit_menu_interaction(interaction_cls, target_rect)
        {
            // SAFETY: `UIEditMenuConfiguration +configurationWithIdentifier:sourcePoint:` creates the menu config.
            let config: Option<Retained<AnyObject>> = unsafe {
                msg_send![
                    config_cls,
                    configurationWithIdentifier: Option::<&AnyObject>::None,
                    sourcePoint: local_point
                ]
            };
            if let Some(config) = config {
                // SAFETY: presenting the iOS 16+ edit menu on the interaction attached to `self`.
                let _: () =
                    unsafe { msg_send![&*interaction, presentEditMenuWithConfiguration: &*config] };
                return;
            }
        }
        if let Some(menu_cls) = AnyClass::get(c"UIMenuController") {
            // SAFETY: fallback to UIMenuController when UIEditMenuInteraction is unavailable.
            let menu: Retained<AnyObject> = unsafe { msg_send![menu_cls, sharedMenuController] };
            let _: () = unsafe { msg_send![&*menu, showMenuFromView: self, rect: target_rect] };
        }
    }

    pub(crate) fn dismiss_edit_menu(&self) {
        let interaction = self
            .ivars()
            .edit_menu
            .borrow()
            .as_ref()
            .map(|state| state.interaction.clone());
        if let Some(interaction) = interaction {
            // SAFETY: dismissing the active UIEditMenuInteraction menu.
            let _: () = unsafe { msg_send![&*interaction, dismissMenu] };
            return;
        }
        if let Some(menu_cls) = AnyClass::get(c"UIMenuController") {
            // SAFETY: dismissing UIMenuController on older iOS versions.
            let menu: Retained<AnyObject> = unsafe { msg_send![menu_cls, sharedMenuController] };
            let _: () = unsafe { msg_send![&*menu, hideMenuFromView: self] };
        }
    }
}

struct IosKeyboard {
    view: Retained<KeyInputView>,
    keys: Retained<HardwareKeysView>,
}

impl PlatformTextInputHandler for IosKeyboard {
    fn show_keyboard(&self) {
        self.view.becomeFirstResponder();
        set_keyboard_hiding(false);
    }

    fn hide_keyboard(&self) {
        set_keyboard_hiding(true);
        self.view.dismiss_edit_menu();
        self.view.resignFirstResponder();
        if let Some(window) = self.view.window() {
            let _: bool = unsafe { msg_send![&*window, endEditing: true] };
        }
        self.keys.becomeFirstResponder();
    }
}

pub(crate) fn register() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    install_keyboard_frame_observer(mtm);
    let view = KeyInputView::new(mtm);
    view.setUserInteractionEnabled(false);
    let keys = HardwareKeysView::holding(&view, mtm);
    crate::thread_state::with(|state| *state.ios.key_input_view.borrow_mut() = Some(view.clone()));
    set_platform_text_input_handler(
        Rc::new(IosKeyboard { view, keys }) as Rc<dyn PlatformTextInputHandler>
    );
}
