use std::{
    cell::{Cell, RefCell},
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::{MutableState, RuntimeCell};

use super::{
    InputTransformation, TextFieldBuffer, TextRange,
    edit_history::{EditHistory, HistoryStep, HistorySteps, TextChange},
};

/// Immutable snapshot of text field content.
///
/// This represents the text, selection, and composition state at a point in time.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TextFieldValue {
    /// The text content
    pub text: String,
    /// Current selection or cursor position
    pub selection: TextRange,
    /// IME composition range, if any
    pub composition: Option<TextRange>,
}

impl TextFieldValue {
    /// Creates a new value with the given text and cursor at end.
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let len = text.len();
        Self {
            text,
            selection: TextRange::cursor(len),
            composition: None,
        }
    }

    /// Creates a value with specified text and selection.
    pub fn with_selection(text: impl Into<String>, selection: TextRange) -> Self {
        let text = text.into();
        let selection = selection.coerce_in(text.len());
        Self {
            text,
            selection,
            composition: None,
        }
    }
}

type ChangeListener = Box<dyn Fn(&TextFieldValue)>;

/// Spare room in an edit's copy of the text, so a typed character does not
/// grow the copy and move the whole text a second time.
const EDIT_HEADROOM_BYTES: usize = 64;

pub struct TextFieldStateInner {
    is_editing: bool,
    listeners: Vec<ChangeListener>,
    history: EditHistory,
    desired_x: Cell<Option<f32>>,
}

struct EditGuard<'a> {
    inner: &'a RefCell<TextFieldStateInner>,
}

impl<'a> EditGuard<'a> {
    fn new(inner: &'a RefCell<TextFieldStateInner>) -> Result<Self, ()> {
        {
            let borrowed = inner.borrow();
            if borrowed.is_editing {
                return Err(());
            }
        }
        inner.borrow_mut().is_editing = true;
        Ok(Self { inner })
    }
}

impl Drop for EditGuard<'_> {
    fn drop(&mut self) {
        self.inner.borrow_mut().is_editing = false;
    }
}

/// Observable state holder for text field content.
///
/// This is the primary API for managing text field state. All edits go through
/// the [`edit`](Self::edit) method which provides a mutable buffer.
///
/// # Example
///
/// ```ignore
/// use cranpose_foundation::text::TextFieldState;
///
/// let state = TextFieldState::new("Hello");
///
/// // Edit the text
/// state.edit(|buffer| {
///     buffer.place_cursor_at_end();
///     buffer.insert(", World!");
/// });
///
/// assert_eq!(state.text(), "Hello, World!");
/// ```
///
/// # Thread Safety
///
/// `TextFieldState` uses `Rc<RefCell<...>>` internally and is not thread-safe.
/// It should only be used from the main thread.
#[derive(Clone, Copy)]
pub struct TextFieldState {
    /// Internal state for editing machinery.
    /// Public for cross-crate pointer-based identity comparison (Hash).
    pub inner: RuntimeCell<RefCell<TextFieldStateInner>>,

    value: MutableState<TextFieldValue>,
    text_revision: MutableState<u64>,
    history: MutableState<HistorySteps>,
}

impl std::fmt::Debug for TextFieldState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.value.read(|v| {
            f.debug_struct("TextFieldState")
                .field("text", &v.text)
                .field("selection", &v.selection)
                .finish()
        })
    }
}

impl TextFieldState {
    /// Creates a new text field state with the given initial text.
    pub fn new(initial_text: impl Into<String>) -> Self {
        Self::holding(TextFieldValue::new(initial_text))
    }

    /// Creates a state with initial text and selection.
    pub fn with_selection(initial_text: impl Into<String>, selection: TextRange) -> Self {
        Self::holding(TextFieldValue::with_selection(initial_text, selection))
    }

    fn holding(value: TextFieldValue) -> Self {
        let runtime = cranpose_core::current_runtime_handle()
            .expect("a TextFieldState requires an active runtime");
        Self {
            inner: RuntimeCell::with_runtime(
                RefCell::new(TextFieldStateInner {
                    is_editing: false,
                    listeners: Vec::new(),
                    history: EditHistory::default(),
                    desired_x: Cell::new(None),
                }),
                runtime.clone(),
            ),
            value: MutableState::with_runtime(value, runtime.clone()),
            text_revision: MutableState::with_runtime(0, runtime.clone()),
            history: MutableState::with_runtime(HistorySteps::default(), runtime),
        }
    }

    fn inner(&self) -> Rc<RefCell<TextFieldStateInner>> {
        self.inner.get()
    }

    /// Identifies this state. Clones of the state report the same id.
    pub fn id(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.inner.hash(&mut hasher);
        hasher.finish()
    }

    /// Where up and down arrows keep the caret: its x within its line, in
    /// layout pixels, from before the first of a run of vertical moves. It
    /// serves the keyboard, and no change of it reaches a reader.
    pub fn desired_x(&self) -> Option<f32> {
        self.inner().borrow().desired_x.get()
    }

    /// Sets or clears the x that vertical moves keep; any other edit or
    /// caret move clears it.
    pub fn set_desired_x(&self, x: Option<f32>) {
        self.inner().borrow().desired_x.set(x);
    }

    /// Counts the changes to the text: it differs after each one, so a
    /// reader that keeps something built from the text knows when to build
    /// it again without comparing the text. A composable, a measure or a draw
    /// that reads it runs again after a change to the text.
    pub fn text_revision(&self) -> u64 {
        self.text_revision.get()
    }

    // Runs once `value` holds the new text and the history its new steps.
    fn note_text_change(&self) {
        self.text_revision
            .set(self.text_revision.get_non_reactive().wrapping_add(1));
        self.note_history_change();
    }

    fn note_history_change(&self) {
        let steps = self.inner().borrow().history.steps();
        if self.history.get_non_reactive() != steps {
            self.history.set(steps);
        }
    }

    /// Reads the text in place through `f`, which must not edit this state.
    /// Creates a composition dependency when read during composition.
    pub fn with_text<R>(&self, f: impl FnOnce(&str) -> R) -> R {
        self.value.read(|value| f(&value.text))
    }

    /// Returns the current text content.
    /// Creates composition dependency when read during composition.
    pub fn text(&self) -> String {
        self.value.read(|v| v.text.clone())
    }

    /// Returns the current selection range.
    pub fn selection(&self) -> TextRange {
        self.value.read(|v| v.selection)
    }

    /// Returns the current composition (IME) range, if any.
    pub fn composition(&self) -> Option<TextRange> {
        self.value.read(|v| v.composition)
    }

    /// Copies the selected text without modifying the clipboard.
    /// Returns the selected text, or None if no selection.
    pub fn copy_selection(&self) -> Option<String> {
        self.value.read(|v| {
            let selection = v.selection;
            if selection.collapsed() {
                return None;
            }
            let start = selection.min();
            let end = selection.max();
            Some(v.text[start..end].to_string())
        })
    }

    /// Returns the current value snapshot.
    /// Creates composition dependency when read during composition.
    pub fn value(&self) -> TextFieldValue {
        self.value.read(Clone::clone)
    }

    /// Adds a listener that is called when the value changes.
    ///
    /// Returns the listener index for removal.
    pub fn add_listener(&self, listener: impl Fn(&TextFieldValue) + 'static) -> usize {
        let inner_state = self.inner();
        let mut inner = inner_state.borrow_mut();
        let index = inner.listeners.len();
        inner.listeners.push(Box::new(listener));
        index
    }

    /// Sets the selection directly without going through undo stack.
    /// Use this for transient selection changes like during drag selection.
    pub fn set_selection(&self, selection: TextRange) {
        let new_value = self.value.read(|v| {
            let len = v.text.len();
            TextFieldValue {
                text: v.text.clone(),
                selection: selection.coerce_in(len),
                composition: v.composition,
            }
        });
        self.value.set(new_value);
    }

    /// Returns true if undo is available. A composable or a draw that reads it runs again
    /// when that changes.
    pub fn can_undo(&self) -> bool {
        self.history.get().undo
    }

    /// Returns true if redo is available. Observed as [`Self::can_undo`].
    pub fn can_redo(&self) -> bool {
        self.history.get().redo
    }

    /// Undoes the last edit.
    /// Returns true if undo was performed.
    pub fn undo(&self) -> bool {
        self.step_history(HistoryStep::Undo)
    }

    /// Redoes the last undone edit.
    /// Returns true if redo was performed.
    pub fn redo(&self) -> bool {
        self.step_history(HistoryStep::Redo)
    }

    fn step_history(&self, step: HistoryStep) -> bool {
        let inner = self.inner();
        let Some(change) = inner.borrow_mut().history.take(step) else {
            return false;
        };
        let Some(value) = self.value.read(|current| change.stepped(step, current)) else {
            // A snapshot that was dropped took back edits that the history holds.
            inner.borrow_mut().history.clear();
            self.note_history_change();
            return false;
        };
        inner.borrow_mut().history.went(step, change);
        self.value.set(value);
        self.note_text_change();
        true
    }

    /// Edits the text field content.
    ///
    /// The provided closure receives a mutable buffer that can be used to
    /// modify the text and selection. After the closure returns, the changes
    /// are committed and listeners are notified.
    ///
    /// # Undo groups
    ///
    /// One undo takes back one group of edits, as in Compose. An edit joins
    /// the group before it within 5 seconds of the group's first edit when
    /// both insert text one after the other, or both delete in the same
    /// direction. A new line, a replacement and a deleted selection stand
    /// alone.
    ///
    /// Returns `false` if another edit is already in progress.
    pub fn edit<F>(&self, f: F) -> bool
    where
        F: FnOnce(&mut TextFieldBuffer),
    {
        self.edit_as_user(None, f)
    }

    /// Edits as a person's input does: `f`, then `transformation` when `f`
    /// changed the text. Text field input edits through here, and app code
    /// through [`edit`](Self::edit).
    pub fn edit_as_user<F>(&self, transformation: Option<&InputTransformation>, f: F) -> bool
    where
        F: FnOnce(&mut TextFieldBuffer),
    {
        let inner = self.inner();
        let Ok(guard) = EditGuard::new(&inner) else {
            return false;
        };

        let mut buffer = self.edit_buffer();
        f(&mut buffer);
        self.commit(guard, buffer, transformation);
        true
    }

    fn edit_buffer(&self) -> TextFieldBuffer {
        self.value.read(|current| {
            let mut text = String::with_capacity(current.text.len() + EDIT_HEADROOM_BYTES);
            text.push_str(&current.text);
            let mut buffer = TextFieldBuffer::with_selection(text, current.selection);
            buffer.set_composition(current.composition);
            buffer
        })
    }

    // What follows the caller's part of an edit. Every caller of `edit` would
    // hold a copy of it there.
    fn commit(
        &self,
        guard: EditGuard<'_>,
        mut buffer: TextFieldBuffer,
        transformation: Option<&InputTransformation>,
    ) {
        let inner = guard.inner;
        if let Some(transformation) = transformation {
            self.value.read(|current| {
                if buffer.changed_run(&current.text).is_some() {
                    transformation.transform(current, &mut buffer);
                }
            });
        }

        let (change, same_selection, same_composition) = self.value.read(|current| {
            (
                TextChange::between(current, &buffer),
                buffer.selection() == current.selection,
                buffer.composition() == current.composition,
            )
        });
        let text_changed = change.is_some();
        if let Some(change) = change {
            inner.borrow_mut().history.record(change);
        } else if !same_composition {
            inner.borrow_mut().history.end_composition();
        } else if same_selection {
            return;
        }

        self.value.set(buffer.into_value());
        if text_changed {
            self.note_text_change();
        }

        drop(guard);

        let listener_count = inner.borrow().listeners.len();
        if listener_count > 0 {
            let value = self.value.get_non_reactive();
            for i in 0..listener_count {
                let inner = inner.borrow();
                if i < inner.listeners.len() {
                    (inner.listeners[i])(&value);
                }
            }
        }
    }

    /// Ends the undo group of the edits so far: one undo takes back the next
    /// edit alone.
    pub fn flush_undo_group(&self) {
        self.inner().borrow_mut().history.end_group();
    }

    /// Sets the text and places cursor at end.
    pub fn set_text(&self, text: impl Into<String>) -> bool {
        let text = text.into();
        self.edit(|buffer| {
            buffer.clear();
            buffer.insert(&text);
        })
    }
}

impl Default for TextFieldState {
    fn default() -> Self {
        Self::new("")
    }
}

impl PartialEq for TextFieldState {
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}

#[cfg(test)]
#[path = "tests/state_tests.rs"]
mod tests;
