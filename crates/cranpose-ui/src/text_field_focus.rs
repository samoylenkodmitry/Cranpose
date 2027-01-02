//! Focus manager for text fields.
//!
//! This module tracks which text field currently has focus, ensuring only one
//! text field is focused at a time. When a new field requests focus, the
//! previously focused field is automatically unfocused.
//!
//! O(1) key dispatch: The focused field's handler is stored for direct invocation,
//! avoiding O(N) tree scans on every keystroke.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use cranpose_foundation::text::TextRange;

use crate::{ime_caret_geometry::ImeCaretGeometry, key_event::KeyEvent};

/// Snapshot of the focused text field's editable state for platform IMEs.
///
/// All offsets are UTF-8 byte offsets into `text`. Platform layers that talk
/// to UTF-16 based IMEs (Android's `InputConnection`, web composition events)
/// convert on their side of the boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImeEditorState {
    /// Full text content of the field.
    pub text: String,
    /// Selection start (min) in bytes. Equal to `selection_end` for a caret.
    pub selection_start: usize,
    /// Selection end (max) in bytes.
    pub selection_end: usize,
    /// Active composing (preedit) region in bytes, if any.
    pub composition: Option<(usize, usize)>,
    /// Whether the field is single-line (platforms use this to pick the
    /// keyboard action, e.g. Android `IME_ACTION_DONE` vs newline).
    pub single_line: bool,
    /// The software keyboard the field asks for.
    pub keyboard_options: crate::KeyboardOptions,
}

/// Names the text and the selection that a field holds, without the text: two
/// equal stamps mean that neither changed in between.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldTextStamp {
    /// The field, as [`FocusedTextFieldHandler::target_node`] names it.
    pub field: Option<cranpose_core::NodeId>,
    /// Grows with each change of the field's text.
    pub text_revision: u64,
    /// The selected bytes of the text, or the caret.
    pub selection: TextRange,
}

/// Handler trait for focused text field operations.
/// Stored in focus module for O(1) key/clipboard dispatch.
pub trait FocusedTextFieldHandler {
    /// The composition node whose recorded draws show this field's caret and
    /// selection. Focus changes and caret-blink flips schedule a scoped draw
    /// repass on it — that state lives outside the draw-observation system,
    /// so nothing else can name the stale node. `None` only for handlers with
    /// no scene presence (test doubles, the platform no-op handler).
    fn node_id(&self) -> Option<cranpose_core::NodeId> {
        None
    }
    /// The node focus and semantics know the field by: the decoration box
    /// around a decorated field, else [`Self::node_id`].
    fn target_node(&self) -> Option<cranpose_core::NodeId> {
        self.node_id()
    }
    /// Whether a focus request should open the software keyboard.
    /// Pointer taps request the keyboard independently of this preference.
    fn show_keyboard_on_focus(&self) -> bool {
        true
    }
    /// Handle a key event. Returns true if consumed.
    fn handle_key(&self, event: &KeyEvent) -> bool;
    /// Insert pasted text.
    fn insert_text(&self, text: &str);
    /// Insert typed text in one edit: in place of `replaced`, or without it in
    /// place of the composition or else of the selection. The composition ends.
    /// Offsets are UTF-8 bytes; implementations clamp them to valid character
    /// boundaries.
    fn commit_text(&self, replaced: Option<TextRange>, text: &str) {
        if let Some(range) = replaced {
            self.set_selection(range.min(), range.max());
        }
        self.insert_text(text);
    }
    /// Delete text surrounding the cursor or selection.
    fn delete_surrounding(&self, before_bytes: usize, after_bytes: usize);
    /// Copy current selection. Returns None if nothing selected.
    fn copy_selection(&self) -> Option<String>;
    /// Cut current selection (copy + delete). Returns None if nothing selected.
    fn cut_selection(&self) -> Option<String>;
    /// Selects all the field's text (contextual-menu "Select all").
    fn select_all(&self) {}
    /// Deletes the current selection without copying it. Returns whether a
    /// non-empty selection was deleted.
    fn delete_selection(&self) -> bool {
        false
    }
    /// Which text and selection this field holds.
    fn text_stamp(&self) -> Option<FieldTextStamp> {
        None
    }
    /// Whether an undo step is available in this field.
    fn can_undo(&self) -> bool {
        false
    }
    /// Whether a redo step is available in this field.
    fn can_redo(&self) -> bool {
        false
    }
    /// Undoes the last edit. Returns whether an edit was undone.
    fn undo(&self) -> bool {
        false
    }
    /// Redoes the last undone edit. Returns whether an edit was redone.
    fn redo(&self) -> bool {
        false
    }
    /// Set IME composition (preedit) state.
    /// - `text`: The composition text being typed (empty string to clear,
    ///   which *deletes* the preedit text)
    /// - `cursor`: Optional cursor position within composition (start, end)
    fn set_composition(&self, text: &str, cursor: Option<(usize, usize)>);
    /// Finish the active composition, keeping the composed text as regular
    /// committed text (Android `finishComposingText` semantics). No-op when
    /// no composition is active.
    fn finish_composition(&self) {}
    /// Mark existing text as the composing region without changing it
    /// (Android `setComposingRegion` semantics, used by autocorrect to
    /// re-compose an already committed word). Offsets are UTF-8 bytes;
    /// implementations clamp them to valid character boundaries.
    fn set_composing_region(&self, start_bytes: usize, end_bytes: usize) {
        let _ = (start_bytes, end_bytes);
    }
    /// Move the selection/caret to `[start_bytes, end_bytes)` without editing
    /// text (Android `InputConnection.setSelection` semantics). Used by
    /// Gboard's spacebar-swipe cursor control, which scrubs the caret by
    /// repeatedly setting the selection. Offsets are UTF-8 bytes; implementations
    /// clamp them to valid character boundaries.
    fn set_selection(&self, start_bytes: usize, end_bytes: usize) {
        let _ = (start_bytes, end_bytes);
    }
    /// Snapshot of the current editable state for platform IMEs
    /// (`InputConnection` text queries, session seeding). `None` when the
    /// handler cannot expose its state.
    fn editor_state(&self) -> Option<ImeEditorState> {
        None
    }
    /// Runs the field's keyboard action: the platform's action key, or the
    /// action key's Enter. [`ImeAction::Default`](crate::ImeAction::Default)
    /// stands for the field's own action. Returns whether the field handled
    /// it.
    fn perform_ime_action(&self, action: crate::ImeAction) -> bool {
        let _ = action;
        false
    }
    /// Window-space caret geometry (see [`ImeCaretGeometry`]) for coordinate-based
    /// platform text input. `None` when the handler cannot expose it (e.g. the
    /// field has not been laid out yet).
    fn caret_geometry(&self) -> Option<ImeCaretGeometry> {
        None
    }
    /// The line of the caret in the coordinates of the field's node, as laid out
    /// last. With a selection, the caret is at the end of it that moved last.
    /// `None` when the handler cannot tell it.
    fn caret_rect(&self) -> Option<cranpose_ui_graphics::Rect> {
        None
    }

    /// The field's window bounds in logical pixels, for platforms that
    /// place a native editor over the field (Android autofill). `None`
    /// before the field is laid out.
    fn window_bounds(&self) -> Option<cranpose_ui_graphics::Rect> {
        None
    }
}

pub(crate) struct TextFieldFocusState {
    focused_field: RefCell<Option<Weak<RefCell<bool>>>>,
    focused_handler: RefCell<Option<Rc<dyn FocusedTextFieldHandler>>>,
    focused_modal_depth: Cell<usize>,
    edits: Cell<u64>,
}

impl TextFieldFocusState {
    pub(crate) fn new() -> Self {
        Self {
            focused_field: RefCell::new(None),
            focused_handler: RefCell::new(None),
            focused_modal_depth: Cell::new(0),
            edits: Cell::new(0),
        }
    }

    fn request_focus(
        &self,
        is_focused: Rc<RefCell<bool>>,
        handler: Rc<dyn FocusedTextFieldHandler>,
        modal_depth: usize,
    ) {
        let mut current = self.focused_field.borrow_mut();

        if let Some(ref weak) = *current
            && let Some(old_focused) = weak.upgrade()
        {
            *old_focused.borrow_mut() = false;
        }

        *is_focused.borrow_mut() = true;
        *current = Some(Rc::downgrade(&is_focused));
        *self.focused_handler.borrow_mut() = Some(handler);
        self.focused_modal_depth.set(modal_depth);
    }

    fn clear_focus(&self) {
        let mut current = self.focused_field.borrow_mut();

        if let Some(ref weak) = *current
            && let Some(focused) = weak.upgrade()
        {
            *focused.borrow_mut() = false;
        }

        *current = None;
        *self.focused_handler.borrow_mut() = None;
        self.focused_modal_depth.set(0);
    }

    fn focused_at_depth(&self, depth: usize) -> bool {
        self.has_focused_field() && self.focused_modal_depth.get() == depth
    }

    pub(crate) fn has_focused_field(&self) -> bool {
        if self.focused_field_is_live() {
            return true;
        }
        self.clear_stale_focus();
        false
    }

    fn focused_field_is_live(&self) -> bool {
        self.focused_field
            .borrow()
            .as_ref()
            .is_some_and(|weak| weak.upgrade().is_some())
    }

    fn clear_stale_focus(&self) {
        let stale_node = self
            .focused_handler
            .borrow()
            .as_ref()
            .and_then(|handler| handler.node_id());
        let had_entry = self.focused_field.borrow_mut().take().is_some();
        if !had_entry {
            return;
        }
        self.focused_handler.borrow_mut().take();
        if let Some(node_id) = stale_node {
            crate::schedule_draw_repass(node_id);
        }
        crate::cursor_animation::stop_cursor_blink();
        crate::text_menu_session::dismiss_text_menu();
    }

    fn focused_handler(&self) -> Option<Rc<dyn FocusedTextFieldHandler>> {
        if !self.has_focused_field() {
            return None;
        }
        self.focused_handler.borrow().as_ref().cloned()
    }

    fn editing_handler(&self) -> Option<Rc<dyn FocusedTextFieldHandler>> {
        let handler = self.focused_handler();
        if handler.is_some() {
            self.note_edit();
        }
        handler
    }

    fn note_edit(&self) {
        self.edits.set(self.edits.get().wrapping_add(1));
    }

    fn dispatch_key_event(&self, event: &KeyEvent) -> bool {
        let handled = self
            .focused_handler()
            .is_some_and(|handler| handler.handle_key(event));
        if handled {
            self.note_edit();
        }
        handled
    }

    fn dispatch_paste(&self, text: &str) -> bool {
        if let Some(handler) = self.editing_handler() {
            handler.insert_text(text);
            true
        } else {
            false
        }
    }

    fn dispatch_commit(&self, replaced: Option<TextRange>, text: &str) -> bool {
        let handler = self.editing_handler();
        if let Some(handler) = &handler {
            handler.commit_text(replaced, text);
        }
        handler.is_some()
    }

    fn dispatch_delete_surrounding(&self, before_bytes: usize, after_bytes: usize) -> bool {
        if let Some(handler) = self.editing_handler() {
            handler.delete_surrounding(before_bytes, after_bytes);
            true
        } else {
            false
        }
    }

    fn dispatch_copy(&self) -> Option<String> {
        self.focused_handler()
            .and_then(|handler| handler.copy_selection())
    }

    fn dispatch_cut(&self) -> Option<String> {
        self.editing_handler()
            .and_then(|handler| handler.cut_selection())
    }

    fn dispatch_select_all(&self) -> bool {
        if let Some(handler) = self.editing_handler() {
            handler.select_all();
            true
        } else {
            false
        }
    }

    fn dispatch_delete_selection(&self) -> bool {
        self.editing_handler()
            .is_some_and(|handler| handler.delete_selection())
    }

    fn dispatch_undo(&self) -> bool {
        self.editing_handler().is_some_and(|handler| handler.undo())
    }

    fn dispatch_redo(&self) -> bool {
        self.editing_handler().is_some_and(|handler| handler.redo())
    }

    fn focused_can_undo(&self) -> bool {
        self.focused_handler()
            .is_some_and(|handler| handler.can_undo())
    }

    fn focused_can_redo(&self) -> bool {
        self.focused_handler()
            .is_some_and(|handler| handler.can_redo())
    }

    fn dispatch_ime_preedit(&self, text: &str, cursor: Option<(usize, usize)>) -> bool {
        if let Some(handler) = self.editing_handler() {
            handler.set_composition(text, cursor);
            true
        } else {
            false
        }
    }

    fn dispatch_ime_finish_composing(&self) -> bool {
        if let Some(handler) = self.editing_handler() {
            handler.finish_composition();
            true
        } else {
            false
        }
    }

    fn dispatch_ime_set_composing_region(&self, start_bytes: usize, end_bytes: usize) -> bool {
        if let Some(handler) = self.editing_handler() {
            handler.set_composing_region(start_bytes, end_bytes);
            true
        } else {
            false
        }
    }

    fn dispatch_ime_set_selection(&self, start_bytes: usize, end_bytes: usize) -> bool {
        if let Some(handler) = self.editing_handler() {
            handler.set_selection(start_bytes, end_bytes);
            true
        } else {
            false
        }
    }

    fn dispatch_ime_action(&self, action: crate::ImeAction) -> bool {
        let handled = self
            .focused_handler()
            .is_some_and(|handler| handler.perform_ime_action(action));
        if handled {
            self.note_edit();
        }
        handled
    }

    fn focused_editor_state(&self) -> Option<ImeEditorState> {
        self.focused_handler()
            .and_then(|handler| handler.editor_state())
    }

    fn focused_caret_geometry(&self) -> Option<ImeCaretGeometry> {
        self.focused_handler()
            .and_then(|handler| handler.caret_geometry())
    }

    pub(crate) fn focused_caret_rect(&self) -> Option<cranpose_ui_graphics::Rect> {
        self.focused_handler()
            .and_then(|handler| handler.caret_rect())
    }

    fn focused_window_bounds(&self) -> Option<cranpose_ui_graphics::Rect> {
        self.focused_handler()
            .and_then(|handler| handler.window_bounds())
    }
}

/// Requests focus for a text field composed at [`crate::modal::local_modal_depth`]
/// `modal_depth`.
///
/// Refused (a no-op) when `modal_depth` is shallower than the modal depth
/// that is open right now — a field behind an open dialog must not be
/// able to steal focus from it. A field inside the innermost dialog (or
/// outside any dialog, while none is open) has `modal_depth` equal to the
/// current modal depth and is granted focus normally.
///
/// If another text field was previously focused, it will be unfocused first.
/// The provided `is_focused` handle should be the field's focus state.
/// The handler is stored for O(1) key dispatch.
pub fn request_focus(
    is_focused: Rc<RefCell<bool>>,
    handler: Rc<dyn FocusedTextFieldHandler>,
    modal_depth: usize,
) {
    if modal_depth < crate::modal::current_modal_depth() {
        return;
    }

    crate::selection_container::clear_active_selection();
    crate::selection_press::hold_field_selection();
    let previous_field = focused_field_node();
    let gaining_field = handler.node_id();
    let show_keyboard = handler.show_keyboard_on_focus();

    crate::render_state::with_text_field_focus(|state| {
        state.request_focus(is_focused, handler, modal_depth);
    });

    for node_id in [previous_field, gaining_field].into_iter().flatten() {
        crate::schedule_draw_repass(node_id);
    }

    crate::cursor_animation::start_cursor_blink();
    crate::caret_reveal::ask_caret_reveal();
    if previous_field != gaining_field {
        crate::text_menu_session::dismiss_text_menu();
    }

    if show_keyboard {
        crate::text_input_session::notify_text_input_focus_gained();
    }

    crate::request_render_invalidation();
}

pub(crate) fn clear_focus_for_closed_modal(depth: usize) {
    let owns_focus =
        crate::render_state::with_text_field_focus(|state| state.focused_at_depth(depth));
    if owns_focus {
        clear_focus();
    }
}

/// Opens the software keyboard for the focused text field, as a D-pad's
/// center does on a TV. Answers whether a field holds focus.
pub fn show_keyboard() -> bool {
    if !has_focused_field() {
        return false;
    }
    crate::text_input_session::notify_text_input_focus_gained();
    true
}

/// Clears focus from the currently focused text field.
pub fn clear_focus() {
    let previous = focused_field_node();
    let previous_target = focused_field_target();
    if let Some(node_id) = previous {
        crate::schedule_draw_repass(node_id);
    }
    crate::render_state::with_text_field_focus(TextFieldFocusState::clear_focus);
    if previous_target.is_some() && crate::focus_dispatch::active_focus_target() == previous_target
    {
        crate::focus_dispatch::clear_active_focus();
    }

    crate::cursor_animation::stop_cursor_blink();
    crate::text_menu_session::dismiss_text_menu();

    crate::text_input_session::notify_text_input_focus_lost();

    crate::request_render_invalidation();
}

/// Returns the composition node of the currently focused text field, if a
/// field is focused and its handler knows its node.
pub fn focused_field_node() -> Option<cranpose_core::NodeId> {
    crate::render_state::with_text_field_focus(|state| {
        state
            .focused_handler()
            .and_then(|handler| handler.node_id())
    })
}

/// Returns the node focus and semantics know the focused text field by (see
/// [`FocusedTextFieldHandler::target_node`]), if a field is focused.
pub fn focused_field_target() -> Option<cranpose_core::NodeId> {
    crate::render_state::with_text_field_focus(|state| {
        state
            .focused_handler()
            .and_then(|handler| handler.target_node())
    })
}

/// Returns true if any text field currently has focus.
/// Checks weak ref liveness and clears stale focus state.
pub fn has_focused_field() -> bool {
    crate::render_state::require_current_app_context("text field focus access").has_focused_field()
}

/// Dispatches a key event to the focused text field. Returns true if consumed.
/// O(1) operation using stored handler.
pub fn dispatch_key_event(event: &KeyEvent) -> bool {
    crate::render_state::with_text_field_focus(|state| state.dispatch_key_event(event))
}

/// Inserts text into the focused text field (paste operation).
/// O(1) operation using stored handler.
pub fn dispatch_paste(text: &str) -> bool {
    crate::render_state::with_text_field_focus(|state| state.dispatch_paste(text))
}

/// Deletes text surrounding the cursor or selection.
/// O(1) operation using stored handler.
pub fn dispatch_delete_surrounding(before_bytes: usize, after_bytes: usize) -> bool {
    crate::render_state::with_text_field_focus(|state| {
        state.dispatch_delete_surrounding(before_bytes, after_bytes)
    })
}

/// Copies selection from focused text field.
/// O(1) operation using stored handler.
pub fn dispatch_copy() -> Option<String> {
    crate::render_state::with_text_field_focus(TextFieldFocusState::dispatch_copy)
}

/// Cuts selection from focused text field (copy + delete).
/// O(1) operation using stored handler.
pub fn dispatch_cut() -> Option<String> {
    crate::render_state::with_text_field_focus(TextFieldFocusState::dispatch_cut)
}

/// Selects all the text in the focused text field (contextual-menu "Select
/// all"). Returns true if a text field was focused.
pub fn dispatch_select_all() -> bool {
    crate::render_state::with_text_field_focus(TextFieldFocusState::dispatch_select_all)
}

/// Deletes the selected text in the focused text field without copying it.
/// Returns true if a non-collapsed selection was deleted.
pub fn dispatch_delete_selection() -> bool {
    crate::render_state::with_text_field_focus(TextFieldFocusState::dispatch_delete_selection)
}

/// Undoes the last edit in the focused text field.
/// Returns true if an edit was undone.
pub fn dispatch_undo() -> bool {
    crate::render_state::with_text_field_focus(TextFieldFocusState::dispatch_undo)
}

/// Redoes the last undone edit in the focused text field.
/// Returns true if an edit was redone.
pub fn dispatch_redo() -> bool {
    crate::render_state::with_text_field_focus(TextFieldFocusState::dispatch_redo)
}

/// Which text and selection the focused field holds, or `None` when no field
/// is focused.
pub fn focused_text_stamp() -> Option<FieldTextStamp> {
    crate::render_state::with_text_field_focus(|state| {
        state
            .focused_handler()
            .and_then(|handler| handler.text_stamp())
    })
}

/// Whether the focused text field currently has an undo step available.
pub fn focused_can_undo() -> bool {
    crate::render_state::with_text_field_focus(TextFieldFocusState::focused_can_undo)
}

/// Whether the focused text field currently has a redo step available.
pub fn focused_can_redo() -> bool {
    crate::render_state::with_text_field_focus(TextFieldFocusState::focused_can_redo)
}

/// Dispatches IME preedit (composition) state to the focused text field.
/// O(1) operation using stored handler.
/// Returns true if a text field was focused and received the event.
pub fn dispatch_ime_preedit(text: &str, cursor: Option<(usize, usize)>) -> bool {
    crate::render_state::with_text_field_focus(|state| state.dispatch_ime_preedit(text, cursor))
}

/// Inserts text that an input method typed into the focused text field, in
/// place of its composition or else of its selection.
/// Returns true if a text field was focused and received the text.
pub fn dispatch_ime_commit(text: &str) -> bool {
    crate::render_state::with_text_field_focus(|state| state.dispatch_commit(None, text))
}

/// Puts text that an input method typed in place of the bytes
/// `start_bytes..end_bytes` of the focused text field's text.
/// Returns true if a text field was focused and received the text.
pub fn dispatch_ime_replace(start_bytes: usize, end_bytes: usize, text: &str) -> bool {
    let replaced = TextRange::new(start_bytes, end_bytes);
    crate::render_state::with_text_field_focus(|state| state.dispatch_commit(Some(replaced), text))
}

/// Finishes the active composition in the focused text field, keeping the
/// composed text (Android `finishComposingText` semantics).
/// Returns true if a text field was focused and received the event.
pub fn dispatch_ime_finish_composing() -> bool {
    crate::render_state::with_text_field_focus(TextFieldFocusState::dispatch_ime_finish_composing)
}

/// Marks existing text in the focused field as the composing region without
/// changing it (Android `setComposingRegion` semantics).
/// Returns true if a text field was focused and received the event.
pub fn dispatch_ime_set_composing_region(start_bytes: usize, end_bytes: usize) -> bool {
    crate::render_state::with_text_field_focus(|state| {
        state.dispatch_ime_set_composing_region(start_bytes, end_bytes)
    })
}

/// Moves the focused field's selection/caret to `[start_bytes, end_bytes)`
/// without editing text (Android `setSelection` semantics; the path Gboard's
/// spacebar-swipe uses to scrub the cursor).
/// Returns true if a text field was focused and received the event.
pub fn dispatch_ime_set_selection(start_bytes: usize, end_bytes: usize) -> bool {
    crate::render_state::with_text_field_focus(|state| {
        state.dispatch_ime_set_selection(start_bytes, end_bytes)
    })
}

/// Runs the focused field's keyboard action, as the platform's action key
/// asks. [`ImeAction::Default`](crate::ImeAction::Default) stands for the
/// field's own action. Returns whether a focused field handled it.
pub fn dispatch_ime_action(action: crate::ImeAction) -> bool {
    crate::render_state::with_text_field_focus(|state| state.dispatch_ime_action(action))
}

/// How many edits the focused text fields of the current app context took
/// from platform input: typed, pasted, cut or composed text, deletions and
/// caret or selection moves. A platform accessibility bridge compares two
/// counts to tell whether a person typed between them.
pub fn edit_count() -> u64 {
    crate::render_state::with_text_field_focus(|state| state.edits.get())
}

/// Returns a snapshot of the focused text field's editable state for
/// platform IMEs, or `None` when no field is focused (or the handler does
/// not expose its state).
pub fn focused_editor_state() -> Option<ImeEditorState> {
    crate::render_state::with_text_field_focus(TextFieldFocusState::focused_editor_state)
}

/// Window-space caret geometry of the focused field (see [`ImeCaretGeometry`]),
/// or `None` when no field is focused or it exposes no geometry.
pub fn focused_caret_geometry() -> Option<ImeCaretGeometry> {
    crate::render_state::with_text_field_focus(TextFieldFocusState::focused_caret_geometry)
}

/// Window bounds of the focused field in logical pixels, or `None` when no
/// field is focused or it has not been laid out.
pub fn focused_field_bounds() -> Option<cranpose_ui_graphics::Rect> {
    crate::render_state::with_text_field_focus(TextFieldFocusState::focused_window_bounds)
}

#[cfg(test)]
#[path = "tests/text_field_focus_tests.rs"]
mod tests;
