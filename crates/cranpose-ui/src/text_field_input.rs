use std::ops::Range;

use cranpose_foundation::text::{
    InputTransformation, TextFieldBuffer, TextFieldLineLimits, TextFieldState, TextRange,
    floor_grapheme_boundary,
};

use crate::{
    key_event::{Key, KeyEvent},
    text::{AnnotatedString, ResolvedTextDirection, TextStyle, resolve_text_direction},
    text_field_lines::FieldLines,
    text_selection::LineAffinity,
    word_boundaries::{find_word_end, find_word_start},
};

/// What a field's key handling reads besides its state: how it filters
/// edits, and how its text is laid out.
pub(crate) struct KeyInput<'a> {
    pub line_limits: TextFieldLineLimits,
    pub transformation: Option<&'a InputTransformation>,
    pub style: &'a TextStyle,
    pub wrap_width: Option<f32>,
}

impl KeyInput<'_> {
    // The lines the caret moves by: the ones layout breaks `text` into, the
    // upper one at a wrap, where the drawn caret is.
    fn lines_of(&self, text: &str) -> FieldLines {
        FieldLines::of(&AnnotatedString::from(text), self.style, self.wrap_width)
    }

    // The text of the line the caret is drawn on.
    fn caret_line(&self, buffer: &TextFieldBuffer) -> Range<usize> {
        let lines = self.lines_of(buffer.text());
        lines.line_range(lines.line_at(buffer.selection().end, LineAffinity::Upstream))
    }
}

pub(crate) fn handle_key_event_impl(
    state: &TextFieldState,
    event: &KeyEvent,
    input: &KeyInput<'_>,
) -> bool {
    let transformation = input.transformation;
    match event.key() {
        Key::Enter | Key::NumPadEnter => {
            if input.line_limits.is_single_line() {
                false
            } else {
                state.edit_as_user(transformation, |buffer| buffer.insert("\n"));
                state.set_desired_x(None);
                true
            }
        }

        _ if !event.text().is_empty() && !event.modifiers().command_or_ctrl() => {
            state.edit_as_user(transformation, |buffer| buffer.insert(event.text()));
            state.set_desired_x(None);
            true
        }

        Key::Backspace => {
            state.edit_as_user(transformation, TextFieldBuffer::delete_before_cursor);
            state.set_desired_x(None);
            true
        }

        Key::Delete => {
            state.edit_as_user(transformation, TextFieldBuffer::delete_after_cursor);
            state.set_desired_x(None);
            true
        }

        Key::DirectionLeft | Key::DirectionRight => {
            state.set_desired_x(None);
            let direction = input.style.paragraph_style.text_direction;
            state.edit(|buffer| {
                // Left goes back in a left-to-right paragraph and forward in a
                // right-to-left one, as Compose's `moveCursorLeft` does.
                let rtl = paragraph_is_rtl(buffer.text(), buffer.selection().end, direction);
                let back = (event.key() == Key::DirectionLeft) != rtl;
                let by_word = event.modifiers().command_or_ctrl() && !event.modifiers().shift;
                match (back, by_word, event.modifiers().shift) {
                    (true, true, _) => {
                        let target = find_word_start(buffer.text(), buffer.selection().start);
                        buffer.place_cursor_before_char(target);
                    }
                    (false, true, _) => {
                        let target = find_word_end(buffer.text(), buffer.selection().end);
                        buffer.place_cursor_before_char(target);
                    }
                    (true, false, true) => buffer.extend_selection_left(),
                    (false, false, true) => buffer.extend_selection_right(),
                    (true, false, false) => buffer.move_cursor_left(),
                    (false, false, false) => buffer.move_cursor_right(),
                }
            });
            true
        }

        Key::DirectionUp => {
            move_line(state, event.modifiers().shift, LineStep::Up, input);
            true
        }

        Key::DirectionDown => {
            move_line(state, event.modifiers().shift, LineStep::Down, input);
            true
        }

        Key::MoveHome | Key::MoveEnd => {
            state.set_desired_x(None);
            let to_start = event.key() == Key::MoveHome;
            if event.modifiers().command_or_ctrl() {
                state.edit(if to_start {
                    TextFieldBuffer::place_cursor_at_start
                } else {
                    TextFieldBuffer::place_cursor_at_end
                });
            } else {
                state.edit(|buffer| {
                    let line = input.caret_line(buffer);
                    buffer.place_cursor_before_char(if to_start { line.start } else { line.end });
                });
            }
            true
        }

        Key::A if event.modifiers().command_or_ctrl() => {
            state.edit(TextFieldBuffer::select_all);
            true
        }

        Key::Z if event.modifiers().command_or_ctrl() && !event.modifiers().shift => {
            state.undo();
            true
        }

        Key::Z if event.modifiers().command_or_ctrl() && event.modifiers().shift => {
            state.redo();
            true
        }
        Key::Y if event.modifiers().command_or_ctrl() => {
            state.redo();
            true
        }

        _ => false,
    }
}

/// Whether the paragraph around `offset` reads right to left.
fn paragraph_is_rtl(text: &str, offset: usize, direction: crate::text::TextDirection) -> bool {
    let offset = text.floor_char_boundary(offset);
    let start = text[..offset].rfind('\n').map_or(0, |i| i + 1);
    let end = text[offset..].find('\n').map_or(text.len(), |i| offset + i);
    resolve_text_direction(&text[start..end], Some(direction)) == ResolvedTextDirection::Rtl
}

#[derive(Clone, Copy)]
enum LineStep {
    Up,
    Down,
}

/// Moves the cursor to the laid-out line above or below, keeping the x it
/// had before the first of a run of vertical moves, as Compose's
/// `moveCursorUpByLine` does. Past the first or last line it goes to the
/// start or end of the text.
fn move_line(state: &TextFieldState, extend_selection: bool, step: LineStep, input: &KeyInput<'_>) {
    state.edit(|buffer| {
        let lines = input.lines_of(buffer.text());
        let selection = buffer.selection();
        let cursor = selection.end.min(buffer.len());
        let x = state.desired_x().unwrap_or_else(|| {
            let x = lines.caret(cursor, LineAffinity::Upstream).x;
            state.set_desired_x(Some(x));
            x
        });
        let line = lines.line_at(cursor, LineAffinity::Upstream);
        let target_line = match step {
            LineStep::Up => line.checked_sub(1),
            LineStep::Down => (line + 1 < lines.line_count()).then_some(line + 1),
        };
        let target = target_line.map_or_else(
            || {
                state.set_desired_x(None);
                match step {
                    LineStep::Up => 0,
                    LineStep::Down => buffer.len(),
                }
            },
            |line| floor_grapheme_boundary(buffer.text(), lines.offset_at(line, x)),
        );
        if extend_selection {
            buffer.select(TextRange::new(selection.start, target));
        } else {
            buffer.place_cursor_before_char(target);
        }
    });
}
