#![expect(unsafe_code, reason = "Objective-C messages to UIKit")]

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

use cranpose_foundation::text::previous_grapheme_boundary;
use cranpose_ui::{
    ContentType, ImeAction, ImeEditorState, KeyboardCapitalization, KeyboardOptions, KeyboardType,
    text_input_session::{PlatformTextInputHandler, set_platform_text_input_handler},
};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
    sel,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSArray, NSComparisonResult, NSNotification, NSNotificationCenter, NSObject, NSObjectProtocol,
    NSRange, NSString,
};
use objc2_ui_kit::{
    NSObjectUIAccessibility, NSWritingDirection, UIAccessibilityConvertFrameToScreenCoordinates,
    UIAccessibilityIdentification, UIKeyInput, UIKeyboardType, UIResponder, UIReturnKeyType,
    UITextAutocapitalizationType, UITextAutocorrectionType, UITextContentType, UITextInput,
    UITextInputDelegate, UITextInputStringTokenizer, UITextInputTokenizer, UITextInputTraits,
    UITextLayoutDirection, UITextPosition, UITextRange, UITextSelectionRect,
    UITextSpellCheckingType, UITextStorageDirection, UIView,
};

#[derive(Default)]
struct Mirror {
    text: String,
    sel: (usize, usize),
    keyboard: KeyboardOptions,
    single_line: bool,
}

impl Mirror {
    /// Whether the return key runs the field's action rather than adding a
    /// line.
    fn return_runs_action(&self) -> bool {
        self.single_line || self.keyboard.ime_action.resolve(false) != ImeAction::None
    }
}

fn mirror() -> &'static Mutex<Mirror> {
    static M: OnceLock<Mutex<Mirror>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(Mirror::default()))
}

pub(crate) fn set_mirror(state: ImeEditorState) {
    let Ok(mut m) = mirror().lock() else {
        return;
    };
    let len = state.text.len();
    let sel = (state.selection_start.min(len), state.selection_end.min(len));
    let text_changed = m.text != state.text;
    let selection_changed = m.sel != sel;
    let keyboard_changed =
        m.keyboard != state.keyboard_options || m.single_line != state.single_line;
    m.text = state.text;
    m.sel = sel;
    m.keyboard = state.keyboard_options;
    m.single_line = state.single_line;
    drop(m);
    if text_changed || selection_changed {
        tell_input_delegate(text_changed);
    }
    if keyboard_changed {
        reload_keyboard();
    }
}

/// Asks UIKit to read the input traits again, which it otherwise reads
/// only when the view becomes first responder.
fn reload_keyboard() {
    if MainThreadMarker::new().is_none() {
        return;
    }
    crate::thread_state::with(|state| {
        if let Some(view) = state.ios.key_input_view.borrow().as_ref()
            && view.isFirstResponder()
        {
            view.reloadInputViews();
        }
    });
}

/// Tells the keyboard and VoiceOver that the app changed the text or moved
/// the caret on its own, which UIKit asks of a text input for any change the
/// keyboard did not make itself. An edit the keyboard made already matches
/// the mirror and passes here in silence.
fn tell_input_delegate(text_changed: bool) {
    if MainThreadMarker::new().is_none() {
        return;
    }
    crate::thread_state::with(|state| {
        let cell = &state.ios.key_input_view;
        if let Some(view) = cell.borrow().as_ref() {
            view.notify_input_delegate(text_changed);
        }
    });
}

/// Puts the key input view in front of VoiceOver as the text field that
/// holds app focus, with the field's name, hint, frame and identifier, so a
/// reader walks and edits the text through the view's `UITextInput`. Answers
/// the view as the object to list among the accessibility elements.
pub(crate) fn describe_for_reader(
    label: &str,
    hint: Option<&str>,
    value: Option<&str>,
    frame: CGRect,
    host: &UIView,
    identifier: &str,
) -> Option<Retained<AnyObject>> {
    let mtm = MainThreadMarker::new()?;
    crate::thread_state::with(|state| {
        let cell = &state.ios.key_input_view;
        let view = cell.borrow().clone()?;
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
    })
}

pub(crate) fn reader_input_active() -> bool {
    crate::thread_state::with(|state| {
        let cell = &state.ios.key_input_view;
        cell.borrow()
            .as_ref()
            .is_some_and(|view| view.isFirstResponder())
    })
}

/// Takes the key input view out of VoiceOver's reach while no text field
/// holds app focus.
pub(crate) fn hide_from_reader() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    crate::thread_state::with(|state| {
        let cell = &state.ios.key_input_view;
        if let Some(view) = cell.borrow().as_ref() {
            let object: &NSObject = view;
            object.setIsAccessibilityElement(false, mtm);
        }
    });
}

/// Reads the mirror in place. `f` must not lock it again.
fn with_mirror<R: Default>(f: impl FnOnce(&Mirror) -> R) -> R {
    mirror().lock().map_or_default(|m| f(&m))
}

type CaretGeom = cranpose_ui::text_field_focus::ImeCaretGeometry;

fn caret_geom() -> &'static Mutex<CaretGeom> {
    static G: OnceLock<Mutex<CaretGeom>> = OnceLock::new();
    G.get_or_init(|| Mutex::new(CaretGeom::default()))
}

pub(crate) fn set_caret_geometry(geometry: CaretGeom) {
    if let Ok(mut g) = caret_geom().lock() {
        *g = geometry;
    }
}

fn read_caret_geom() -> CaretGeom {
    caret_geom().lock().map_or_default(|g| g.clone())
}

fn character_for_byte(text: &str, byte: usize) -> usize {
    text.char_indices()
        .take_while(|(offset, _)| *offset < byte)
        .count()
}

fn byte_for_point(geom: &CaretGeom, text: &str, point: CGPoint) -> usize {
    let position = cranpose_ui::Point::new(point.x as f32, point.y as f32);
    geom.closest_character(position)
        .and_then(|character| text.char_indices().nth(character))
        .map_or(text.len(), |(byte, _)| byte)
}

fn native_rect(rect: cranpose_ui::Rect) -> CGRect {
    CGRect::new(
        CGPoint::new(rect.x as f64, rect.y as f64),
        CGSize::new(rect.width as f64, rect.height as f64),
    )
}

pub(crate) enum ImeOp {
    Replace(usize, usize, String),
    SetSelection(usize, usize),
    /// The return key, where it runs the field's keyboard action.
    Action,
}

fn ops() -> &'static Mutex<Vec<ImeOp>> {
    static Q: OnceLock<Mutex<Vec<ImeOp>>> = OnceLock::new();
    Q.get_or_init(|| Mutex::new(Vec::new()))
}

pub(crate) fn take_ime_ops() -> Vec<ImeOp> {
    ops().lock().map_or_default(|mut q| std::mem::take(&mut *q))
}

type WakeFn = Box<dyn Fn() + Send + Sync>;

fn wake_slot() -> &'static Mutex<Option<WakeFn>> {
    static W: OnceLock<Mutex<Option<WakeFn>>> = OnceLock::new();
    W.get_or_init(|| Mutex::new(None))
}

pub(crate) fn set_wake(wake: WakeFn) {
    if let Ok(mut w) = wake_slot().lock() {
        *w = Some(wake);
    }
}

fn queue_op(op: ImeOp) {
    if let Ok(mut q) = ops().lock() {
        q.push(op);
    }
    wake();
}

fn apply_replace(start: usize, end: usize, text: &str) {
    if let Ok(mut m) = mirror().lock() {
        let (start, end) = (start.min(m.text.len()), end.min(m.text.len()));
        if m.text.is_char_boundary(start) && m.text.is_char_boundary(end) && start <= end {
            m.text.replace_range(start..end, text);
            let caret = start + text.len();
            m.sel = (caret, caret);
        }
    }
    queue_op(ImeOp::Replace(start, end, text.to_owned()));
}

fn set_selection(start: usize, end: usize) {
    if let Ok(mut m) = mirror().lock() {
        let len = m.text.len();
        m.sel = (start.min(len), end.min(len));
    }
    queue_op(ImeOp::SetSelection(start, end));
}

fn ios_keyboard_type(keyboard_type: KeyboardType) -> UIKeyboardType {
    match keyboard_type {
        KeyboardType::Text => UIKeyboardType::Default,
        KeyboardType::Ascii | KeyboardType::Password => UIKeyboardType::ASCIICapable,
        KeyboardType::Number | KeyboardType::NumberPassword => UIKeyboardType::NumberPad,
        KeyboardType::Phone => UIKeyboardType::PhonePad,
        KeyboardType::Uri => UIKeyboardType::URL,
        KeyboardType::Email => UIKeyboardType::EmailAddress,
        KeyboardType::Decimal => UIKeyboardType::DecimalPad,
    }
}

/// iOS has no return key for Previous, so it shows the default one.
fn ios_return_key(action: ImeAction) -> UIReturnKeyType {
    match action {
        ImeAction::Go => UIReturnKeyType::Go,
        ImeAction::Search => UIReturnKeyType::Search,
        ImeAction::Send => UIReturnKeyType::Send,
        ImeAction::Next => UIReturnKeyType::Next,
        ImeAction::Done => UIReturnKeyType::Done,
        ImeAction::Default | ImeAction::None | ImeAction::Previous => UIReturnKeyType::Default,
    }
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

fn ios_capitalization(capitalization: KeyboardCapitalization) -> UITextAutocapitalizationType {
    match capitalization {
        KeyboardCapitalization::None => UITextAutocapitalizationType::None,
        KeyboardCapitalization::Characters => UITextAutocapitalizationType::AllCharacters,
        KeyboardCapitalization::Words => UITextAutocapitalizationType::Words,
        KeyboardCapitalization::Sentences => UITextAutocapitalizationType::Sentences,
    }
}

fn shift_utf16(text: &str, from: usize, count: isize) -> usize {
    if count >= 0 {
        let mut remaining = count as usize;
        let mut byte = from;
        for ch in text[from..].chars() {
            if remaining == 0 {
                break;
            }
            let u = ch.len_utf16();
            if remaining < u {
                break;
            }
            remaining -= u;
            byte += ch.len_utf8();
        }
        byte
    } else {
        let mut remaining = (-count) as usize;
        let mut byte = from;
        for ch in text[..from].chars().rev() {
            if remaining == 0 {
                break;
            }
            let u = ch.len_utf16();
            if remaining < u {
                break;
            }
            remaining -= u;
            byte -= ch.len_utf8();
        }
        byte
    }
}

fn utf16_offset(text: &str, from: usize, to: usize) -> isize {
    if from <= to {
        text[from..to].chars().map(|c| c.len_utf16() as isize).sum()
    } else {
        -text[to..from]
            .chars()
            .map(|c| c.len_utf16() as isize)
            .sum::<isize>()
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
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let this = Self::alloc(mtm).set_ivars((start, end));
        unsafe { msg_send![super(this), init] }
    }
    fn bounds(range: &UITextRange) -> (usize, usize) {
        range.downcast_ref::<Self>().map_or((0, 0), |r| *r.ivars())
    }
}

fn upos(pos: Retained<TextPosition>) -> Retained<UITextPosition> {
    unsafe { Retained::cast_unchecked(pos) }
}
fn urange(range: Retained<TextRange>) -> Retained<UITextRange> {
    unsafe { Retained::cast_unchecked(range) }
}

pub(crate) struct KeyInputIvars {
    delegate: RefCell<Option<Retained<ProtocolObject<dyn UITextInputDelegate>>>>,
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
            let (sel, runs_action) = with_mirror(|m| (m.sel, m.return_runs_action()));
            if text == "\n" && runs_action {
                queue_op(ImeOp::Action);
            } else {
                apply_replace(sel.0, sel.1, &text);
            }
        }

        /// Deletes the selection, or the whole character before the caret.
        #[unsafe(method(deleteBackward))]
        fn delete_backward(&self) {
            let (start, end) = with_mirror(|m| {
                if m.sel.0 != m.sel.1 {
                    m.sel
                } else {
                    (previous_grapheme_boundary(&m.text, m.sel.0), m.sel.0)
                }
            });
            if start < end {
                apply_replace(start, end, "");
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
            apply_replace(s, e, &text.to_string());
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
                set_selection(s, e);
            }
        }

        #[unsafe(method_id(markedTextRange))]
        fn marked_text_range(&self) -> Option<Retained<UITextRange>> {
            None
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
        fn set_marked_text_selected_range(&self, marked: Option<&NSString>, _sel: NSRange) {
            let text = marked.map_or_default(ToString::to_string);
            let sel = with_mirror(|m| m.sel);
            apply_replace(sel.0, sel.1, &text);
        }

        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {}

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
            TextPosition::offset(position).cmp(&TextPosition::offset(other)).into()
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
            let (s, e) =
                with_mirror(|m| (character_for_byte(&m.text, s), character_for_byte(&m.text, e)));
            native_rect(geom.range_rect(s, e))
        }

        #[unsafe(method(caretRectForPosition:))]
        fn caret_rect_for_position(&self, position: &UITextPosition) -> CGRect {
            let geom = read_caret_geom();
            let byte = TextPosition::offset(position);
            native_rect(geom.caret_rect(with_mirror(|m| character_for_byte(&m.text, byte))))
        }

        #[unsafe(method_id(selectionRectsForRange:))]
        fn selection_rects_for_range(
            &self,
            _range: &UITextRange,
        ) -> Retained<NSArray<UITextSelectionRect>> {
            NSArray::new()
        }

        #[unsafe(method_id(closestPositionToPoint:))]
        fn closest_position_to_point(&self, point: CGPoint) -> Option<Retained<UITextPosition>> {
            let geom = read_caret_geom();
            let byte = with_mirror(|m| byte_for_point(&geom, &m.text, point));
            Some(upos(TextPosition::make(byte, self.mtm())))
        }

        #[unsafe(method_id(closestPositionToPoint:withinRange:))]
        fn closest_position_to_point_within(
            &self,
            point: CGPoint,
            range: &UITextRange,
        ) -> Option<Retained<UITextPosition>> {
            let (s, e) = TextRange::bounds(range);
            let geom = read_caret_geom();
            let byte = with_mirror(|m| byte_for_point(&geom, &m.text, point)).clamp(s, e);
            Some(upos(TextPosition::make(byte, self.mtm())))
        }

        #[unsafe(method_id(characterRangeAtPoint:))]
        fn character_range_at_point(&self, point: CGPoint) -> Option<Retained<UITextRange>> {
            let geom = read_caret_geom();
            let byte = with_mirror(|m| byte_for_point(&geom, &m.text, point));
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
    }
);

impl KeyInputView {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(KeyInputIvars {
            delegate: RefCell::new(None),
        });
        unsafe { msg_send![super(this), init] }
    }

    fn notify_input_delegate(&self, text_changed: bool) {
        let delegate = self.ivars().delegate.borrow().clone();
        let Some(delegate) = delegate else {
            return;
        };
        let input: &ProtocolObject<dyn UITextInput> = ProtocolObject::from_ref(self);
        if text_changed {
            delegate.textWillChange(Some(input));
            delegate.textDidChange(Some(input));
        } else {
            delegate.selectionWillChange(Some(input));
            delegate.selectionDidChange(Some(input));
        }
    }
}

struct IosKeyboard {
    view: Retained<KeyInputView>,
}

impl PlatformTextInputHandler for IosKeyboard {
    fn show_keyboard(&self) {
        if let Some(mtm) = MainThreadMarker::new()
            && self.view.superview().is_none()
            && let Some(root) = super::file_picker::root_view_controller(mtm)
            && let Some(root_view) = root.view()
        {
            root_view.addSubview(&self.view);
        }
        self.view.becomeFirstResponder();
        set_keyboard_hiding(false);
    }

    fn hide_keyboard(&self) {
        set_keyboard_hiding(true);
        self.view.resignFirstResponder();
        if let Some(window) = self.view.window() {
            let _: bool = unsafe { msg_send![&*window, endEditing: true] };
        }
    }
}

pub(crate) fn register() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    install_keyboard_frame_observer(mtm);
    let view = KeyInputView::new(mtm);
    view.setUserInteractionEnabled(false);
    if let Some(root) = super::file_picker::root_view_controller(mtm)
        && let Some(root_view) = root.view()
    {
        root_view.addSubview(&view);
    }
    crate::thread_state::with(|state| *state.ios.key_input_view.borrow_mut() = Some(view.clone()));
    set_platform_text_input_handler(
        Rc::new(IosKeyboard { view }) as Rc<dyn PlatformTextInputHandler>
    );
}

const KEYBOARD_POLL_BURST: u32 = 45;
static POLL_FRAMES: AtomicU32 = AtomicU32::new(0);
static KEYBOARD_HIDING: AtomicBool = AtomicBool::new(false);
static KEYBOARD_BOTTOM_INSET_BITS: AtomicU32 = AtomicU32::new(0);
static HAS_NOTIFICATION_INSET: AtomicBool = AtomicBool::new(false);
static KEYBOARD_INSET_DIRTY: AtomicBool = AtomicBool::new(false);

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CranposeKeyboardFrameObserver"]
    #[ivars = ()]
    struct KeyboardFrameObserver;
    unsafe impl NSObjectProtocol for KeyboardFrameObserver {}
    impl KeyboardFrameObserver {
        #[unsafe(method(keyboardFrameChanged:))]
        fn frame_changed(&self, notification: &NSNotification) {
            update_inset_from_notification(self.mtm(), notification, false);
        }
        #[unsafe(method(keyboardWillHide:))]
        fn will_hide(&self, notification: &NSNotification) {
            update_inset_from_notification(self.mtm(), notification, true);
        }
    }
);

struct SendObserver(Retained<KeyboardFrameObserver>);
unsafe impl Send for SendObserver {}
unsafe impl Sync for SendObserver {}

fn install_keyboard_frame_observer(mtm: MainThreadMarker) {
    static OBSERVER: OnceLock<SendObserver> = OnceLock::new();
    if OBSERVER.get().is_some() {
        return;
    }
    let observer = OBSERVER.get_or_init(|| {
        let this = KeyboardFrameObserver::alloc(mtm).set_ivars(());
        SendObserver(unsafe { msg_send![super(this), init] })
    });
    let center = NSNotificationCenter::defaultCenter();
    for (name, sel) in [
        (
            "UIKeyboardWillShowNotification",
            sel!(keyboardFrameChanged:),
        ),
        (
            "UIKeyboardWillChangeFrameNotification",
            sel!(keyboardFrameChanged:),
        ),
        (
            "UIKeyboardDidChangeFrameNotification",
            sel!(keyboardFrameChanged:),
        ),
        ("UIKeyboardWillHideNotification", sel!(keyboardWillHide:)),
    ] {
        let ns_name = NSString::from_str(name);
        unsafe { center.addObserver_selector_name_object(&observer.0, sel, Some(&ns_name), None) };
    }
}

fn update_inset_from_notification(mtm: MainThreadMarker, note: &NSNotification, hiding: bool) {
    let overlap = if hiding {
        0.0
    } else {
        notification_keyboard_overlap(mtm, note).unwrap_or(0.0)
    };
    if overlap > 0.5 {
        KEYBOARD_HIDING.store(false, Ordering::Release);
    }
    KEYBOARD_BOTTOM_INSET_BITS.store(overlap.to_bits(), Ordering::Release);
    HAS_NOTIFICATION_INSET.store(true, Ordering::Release);
    KEYBOARD_INSET_DIRTY.store(true, Ordering::Release);
    wake();
}

fn notification_keyboard_overlap(mtm: MainThreadMarker, note: &NSNotification) -> Option<f32> {
    let info = note.userInfo()?;
    let value = info.objectForKey(&NSString::from_str("UIKeyboardFrameEndUserInfoKey"))?;
    let end_rect: CGRect = unsafe { msg_send![&*value, CGRectValue] };
    let root_view = super::file_picker::root_view_controller(mtm)?.view()?;
    let view_rect = if let Some(window) = root_view.window() {
        let win_rect = window.convertRect_fromWindow(end_rect, None);
        root_view.convertRect_fromView(win_rect, None)
    } else {
        end_rect
    };
    let view_h = root_view.bounds().size.height;
    let inset = if view_rect.size.height <= 0.5 || view_rect.origin.y >= view_h - 0.5 {
        0.0
    } else {
        (view_h - view_rect.origin.y).clamp(0.0, view_h) as f32
    };
    Some(inset)
}

fn set_keyboard_hiding(hiding: bool) {
    KEYBOARD_HIDING.store(hiding, Ordering::Release);
    if hiding {
        KEYBOARD_BOTTOM_INSET_BITS.store(0.0_f32.to_bits(), Ordering::Release);
    }
    POLL_FRAMES.store(KEYBOARD_POLL_BURST, Ordering::Relaxed);
    KEYBOARD_INSET_DIRTY.store(true, Ordering::Release);
    wake();
}

fn wake() {
    if let Ok(w) = wake_slot().lock()
        && let Some(wake) = w.as_ref()
    {
        wake();
    }
}

pub(crate) fn keyboard_poll_active() -> bool {
    let dirty = KEYBOARD_INSET_DIRTY.swap(false, Ordering::AcqRel);
    let remaining = POLL_FRAMES.load(Ordering::Relaxed);
    if remaining > 0 {
        POLL_FRAMES.store(remaining - 1, Ordering::Relaxed);
        return true;
    }
    dirty
}

pub(crate) fn poll_keyboard_bottom_inset() -> Option<f32> {
    if KEYBOARD_HIDING.load(Ordering::Acquire) {
        return Some(0.0);
    }
    if HAS_NOTIFICATION_INSET.load(Ordering::Acquire) {
        return Some(f32::from_bits(
            KEYBOARD_BOTTOM_INSET_BITS.load(Ordering::Acquire),
        ));
    }
    let mtm = MainThreadMarker::new()?;
    let root_view = super::file_picker::root_view_controller(mtm)?.view()?;
    let frame = root_view.keyboardLayoutGuide().layoutFrame();
    if frame.size.height <= 0.5 {
        return Some(0.0);
    }
    let view_height = root_view.bounds().size.height;
    Some((view_height - frame.origin.y).clamp(0.0, view_height) as f32)
}
