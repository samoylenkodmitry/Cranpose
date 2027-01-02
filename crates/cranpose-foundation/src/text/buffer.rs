use std::ops::Range;

use smallvec::SmallVec;

use super::{TextFieldValue, TextRange, next_grapheme_boundary, previous_grapheme_boundary};

/// A mutable text buffer that can be edited.
///
/// This provides methods for changing text content:
/// - [`replace`](Self::replace) - Replace a range with new text
/// - [`append`](Self::append) - Add text at the end
/// - [`insert`](Self::insert) - Insert text at cursor position
/// - [`delete`](Self::delete) - Delete a range of text
///
/// And for manipulating cursor/selection:
/// - [`place_cursor_at_end`](Self::place_cursor_at_end)
/// - [`place_cursor_before_char`](Self::place_cursor_before_char)
/// - [`move_cursor_left`](Self::move_cursor_left)
/// - [`select_all`](Self::select_all)
///
/// Keyboard editing steps over whole user-perceived characters, Unicode's
/// extended grapheme clusters: a flag, an emoji joined with zero-width
/// joiners, a letter with its combining marks. Offsets are UTF-8 bytes.
///
/// # Example
///
/// ```
/// use cranpose_foundation::text::{TextFieldBuffer, TextRange};
///
/// let mut buffer = TextFieldBuffer::new("Hello");
/// buffer.place_cursor_at_end();
/// buffer.insert(", World!");
/// assert_eq!(buffer.text(), "Hello, World!");
/// ```
#[derive(Debug, Clone)]
pub struct TextFieldBuffer {
    text: String,
    selection: TextRange,
    composition: Option<TextRange>,
    kept: Option<KeptEnds>,
}

// The bytes at the start and at the end of a text that no edit of its buffer
// reached.
#[derive(Clone, Copy, Debug)]
struct KeptEnds {
    head: usize,
    tail: usize,
}

/// The stretch of a text that a buffer's edits replaced.
pub(super) struct ChangedRun<'a> {
    pub(super) start: usize,
    pub(super) removed: &'a str,
    pub(super) inserted: &'a str,
}

impl TextFieldBuffer {
    /// Creates a new buffer with the given initial text.
    /// Cursor is placed at the end of the text.
    pub fn new(initial_text: impl Into<String>) -> Self {
        let text: String = initial_text.into();
        let len = text.len();
        Self {
            text,
            selection: TextRange::cursor(len),
            composition: None,
            kept: None,
        }
    }

    /// Creates a buffer with text and specified selection.
    pub fn with_selection(text: impl Into<String>, selection: TextRange) -> Self {
        let text: String = text.into();
        let selection = selection.coerce_in(text.len());
        Self {
            text,
            selection,
            composition: None,
            kept: None,
        }
    }

    /// Returns the current text content.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the length of the text in bytes.
    pub fn len(&self) -> usize {
        self.text.len()
    }

    /// Returns true if the buffer is empty.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Returns the current selection range.
    pub fn selection(&self) -> TextRange {
        self.selection
    }

    /// Returns the current composition (IME) range, if any.
    pub fn composition(&self) -> Option<TextRange> {
        self.composition
    }

    /// Returns true if there's a non-collapsed selection.
    pub fn has_selection(&self) -> bool {
        !self.selection.collapsed()
    }

    /// Returns true if any changes have been made.
    pub fn has_changes(&self) -> bool {
        self.kept.is_some()
    }

    /// Replaces text in the given range with new text.
    ///
    /// The selection is adjusted based on the replacement:
    /// - If replacing before selection, selection shifts
    /// - If replacing within selection, cursor moves to end of replacement
    pub fn replace(&mut self, range: TextRange, replacement: &str) {
        let min = range.min().min(self.text.len());
        let max = range.max().min(self.text.len());

        self.splice(min..max, replacement);

        let new_end = min + replacement.len();
        self.selection = TextRange::cursor(new_end);

        self.composition = None;
    }

    // Every change of the text goes through here.
    fn splice(&mut self, range: Range<usize>, replacement: &str) {
        let tail = self.text.len() - range.end;
        let kept = self.kept.get_or_insert(KeptEnds {
            head: range.start,
            tail,
        });
        kept.head = kept.head.min(range.start);
        kept.tail = kept.tail.min(tail);
        self.text.replace_range(range, replacement);
    }

    /// The stretch by which the text differs from `before`, the text that
    /// this buffer held when it was made, or `None` when the two are equal.
    pub(super) fn changed_run<'a>(&'a self, before: &'a str) -> Option<ChangedRun<'a>> {
        let KeptEnds { head, tail } = self.kept?;
        let removed = before.get(head..before.len() - tail)?;
        let inserted = self.text.get(head..self.text.len() - tail)?;
        // An edit may put back a part of what it took out, as a keyboard does
        // that replaces a word by the word and one letter more.
        let equal = |(a, b): &(u8, u8)| a == b;
        let same = removed
            .bytes()
            .zip(inserted.bytes())
            .take_while(equal)
            .count();
        let same = removed.floor_char_boundary(same);
        let (removed, inserted) = (removed.get(same..)?, inserted.get(same..)?);
        let end = removed
            .bytes()
            .rev()
            .zip(inserted.bytes().rev())
            .take_while(equal)
            .count();
        let end = removed.len() - removed.ceil_char_boundary(removed.len() - end);
        let removed = removed.get(..removed.len() - end)?;
        let inserted = inserted.get(..inserted.len() - end)?;
        (!removed.is_empty() || !inserted.is_empty()).then_some(ChangedRun {
            start: head + same,
            removed,
            inserted,
        })
    }

    /// Inserts text at the current cursor position (or replaces selection).
    pub fn insert(&mut self, text: &str) {
        if self.has_selection() {
            self.replace(self.selection, text);
        } else {
            let pos = self.selection.start.min(self.text.len());
            self.splice(pos..pos, text);
            self.selection = TextRange::cursor(pos + text.len());
            self.composition = None;
        }
    }

    /// Appends text at the end of the buffer.
    pub fn append(&mut self, text: &str) {
        let end = self.text.len();
        self.splice(end..end, text);
    }

    /// Deletes text in the given range.
    pub fn delete(&mut self, range: TextRange) {
        self.replace(range, "");
    }

    /// Deletes the selection, or the character before the cursor (backspace).
    pub fn delete_before_cursor(&mut self) {
        if self.has_selection() {
            self.delete(self.selection);
        } else if self.selection.start > 0 {
            let pos = self.selection.start;
            let prev_pos = previous_grapheme_boundary(&self.text, pos);
            self.delete(TextRange::new(prev_pos, pos));
        }
    }

    /// Deletes the selection, or the character after the cursor (delete key).
    pub fn delete_after_cursor(&mut self) {
        if self.has_selection() {
            self.delete(self.selection);
        } else if self.selection.start < self.text.len() {
            let pos = self.selection.start;
            let next_pos = next_grapheme_boundary(&self.text, pos);
            self.delete(TextRange::new(pos, next_pos));
        }
    }

    /// Deletes text surrounding the cursor or selection.
    ///
    /// `before_bytes` and `after_bytes` are byte counts in UTF-8.
    /// The deletion respects character boundaries and preserves any IME composition range.
    pub fn delete_surrounding(&mut self, before_bytes: usize, after_bytes: usize) {
        if self.text.is_empty() || (before_bytes == 0 && after_bytes == 0) {
            return;
        }

        let selection = self.selection;
        let mut start = selection.min().saturating_sub(before_bytes);
        let mut end = selection
            .max()
            .saturating_add(after_bytes)
            .min(self.text.len());

        start = self.text.floor_char_boundary(start);
        end = self.text.ceil_char_boundary(end);

        if start >= end {
            return;
        }

        // At most two ranges, either side of a composition, in text order.
        let mut ranges: SmallVec<[(usize, usize); 2]> = SmallVec::new();
        if let Some(comp) = self.composition {
            let comp_start = comp.min();
            let comp_end = comp.max();

            if end <= comp_start || start >= comp_end {
                ranges.push((start, end));
            } else {
                if start < comp_start {
                    ranges.push((start, comp_start));
                }
                if end > comp_end {
                    ranges.push((comp_end, end));
                }
            }
        } else {
            ranges.push((start, end));
        }

        if ranges.is_empty() {
            return;
        }

        for &(range_start, range_end) in ranges.iter().rev() {
            self.splice(range_start..range_end, "");
        }

        let removed_before = |pos: usize| -> usize {
            let mut removed = 0usize;
            for (range_start, range_end) in &ranges {
                if pos <= *range_start {
                    break;
                }
                let clamped_end = pos.min(*range_end);
                if clamped_end > *range_start {
                    removed += clamped_end - *range_start;
                }
            }
            removed
        };

        let cursor_pos = selection.min();
        let new_cursor = cursor_pos
            .saturating_sub(removed_before(cursor_pos))
            .min(self.text.len());

        self.selection = TextRange::cursor(new_cursor);
        self.composition = self.composition.map(|comp| {
            let comp_start = comp.min().saturating_sub(removed_before(comp.min()));
            let comp_end = comp.max().saturating_sub(removed_before(comp.max()));
            TextRange::new(comp_start, comp_end).coerce_in(self.text.len())
        });
    }

    /// Replaces the buffer's text, selection and composition with `value`'s:
    /// how an input transformation rejects an edit.
    pub fn reset_to(&mut self, value: &TextFieldValue) {
        self.splice(0..self.text.len(), &value.text);
        self.selection = value.selection;
        self.composition = value.composition;
    }

    /// Clears all text.
    pub fn clear(&mut self) {
        self.splice(0..self.text.len(), "");
        self.selection = TextRange::zero();
        self.composition = None;
    }

    /// Places the cursor at the end of the text.
    pub fn place_cursor_at_end(&mut self) {
        self.selection = TextRange::cursor(self.text.len());
    }

    /// Places the cursor at the start of the text.
    pub fn place_cursor_at_start(&mut self) {
        self.selection = TextRange::zero();
    }

    /// Places the cursor before the character at the given index.
    pub fn place_cursor_before_char(&mut self, index: usize) {
        let pos = index.min(self.text.len());
        self.selection = TextRange::cursor(pos);
    }

    /// Collapses a selection to its start, or moves the cursor one character
    /// to the left (the left arrow key).
    pub fn move_cursor_left(&mut self) {
        let target = if self.has_selection() {
            self.selection.min()
        } else {
            previous_grapheme_boundary(&self.text, self.selection.start)
        };
        self.selection = TextRange::cursor(target);
    }

    /// Collapses a selection to its end, or moves the cursor one character to
    /// the right (the right arrow key).
    pub fn move_cursor_right(&mut self) {
        let target = if self.has_selection() {
            self.selection.max()
        } else {
            next_grapheme_boundary(&self.text, self.selection.end)
        };
        self.selection = TextRange::cursor(target);
    }

    /// Selects all text.
    pub fn select_all(&mut self) {
        self.selection = TextRange::all(self.text.len());
    }

    /// Extends the selection one character to the left.
    ///
    /// `start` is the anchor and `end` is the moving cursor, which is what
    /// makes this and [`Self::extend_selection_right`] inverses of each other:
    /// shift-left followed by shift-right returns to where it began. Moving
    /// whichever end happens to be smaller instead would leave the two growing
    /// from opposite ends, and shift-right after shift-left would grow the
    /// selection rather than shrink it.
    ///
    /// A reverse range (`start > end`) is how an anchor to the right of the
    /// cursor is represented; see [`TextRange`].
    pub fn extend_selection_left(&mut self) {
        if self.selection.end > 0 {
            let cursor = previous_grapheme_boundary(&self.text, self.selection.end);
            self.selection = TextRange::new(self.selection.start, cursor);
        }
    }

    /// Extends the selection one character to the right.
    ///
    /// The anchor stays where it is and the cursor moves; see
    /// [`Self::extend_selection_left`].
    pub fn extend_selection_right(&mut self) {
        if self.selection.end < self.text.len() {
            let cursor = next_grapheme_boundary(&self.text, self.selection.end);
            self.selection = TextRange::new(self.selection.start, cursor);
        }
    }

    /// Selects the given range.
    pub fn select(&mut self, range: TextRange) {
        self.selection = range.coerce_in(self.text.len());
    }

    /// Sets the composition (IME) range.
    pub fn set_composition(&mut self, range: Option<TextRange>) {
        self.composition = range.map(|r| r.coerce_in(self.text.len()));
    }

    pub(crate) fn into_value(self) -> TextFieldValue {
        TextFieldValue {
            text: self.text,
            selection: self.selection,
            composition: self.composition,
        }
    }

    /// Returns the selected text for copy operations.
    /// Returns None if no selection.
    pub fn copy_selection(&self) -> Option<String> {
        if !self.has_selection() {
            return None;
        }

        let sel_start = self.selection.min();
        let sel_end = self.selection.max();
        Some(self.text[sel_start..sel_end].to_string())
    }

    /// Cuts the selected text (returns it and deletes from buffer).
    /// Returns the cut text, or None if no selection.
    pub fn cut_selection(&mut self) -> Option<String> {
        let copied = self.copy_selection();
        if copied.is_some() {
            self.delete(self.selection);
        }
        copied
    }
}

impl Default for TextFieldBuffer {
    fn default() -> Self {
        Self::new("")
    }
}

#[cfg(test)]
#[path = "tests/buffer_tests.rs"]
mod tests;
