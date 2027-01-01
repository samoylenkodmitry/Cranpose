use std::ops::Range;

use cranpose_foundation::text::{
    InputTransformation, TextFieldBuffer, TextFieldLineLimits, TextFieldState, TextRange,
    floor_grapheme_boundary,
};

use crate::{
    key_event::{Key, KeyEvent, Modifiers},
    text::{AnnotatedString, ResolvedTextDirection, TextStyle, resolve_text_direction},
    text_field_lines::FieldLines,
    text_selection::LineAffinity,
    word_boundaries::{find_word_end, find_word_start},
};

const DEFAULT_PAGE_LINES: usize = 10;

/// Keyboard shortcut convention for text editing navigation and deletion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextEditingPlatform {
    /// Apple macOS conventions: `Cmd` for line/document/clipboard shortcuts,
    /// `Option` for word/paragraph jumps and word deletion, and Cocoa/Emacs
    /// `Ctrl` bindings (`Ctrl+A/E/B/F/P/N/D/H/K`).
    MacOs,
    /// Standard Windows, Linux, Android and non-macOS Web conventions: `Ctrl`
    /// for word/document/clipboard shortcuts and word deletion.
    Standard,
}

impl TextEditingPlatform {
    /// Returns the shortcut convention of the compiled target OS (`MacOs` on
    /// macOS, iOS, iPadOS and watchOS; `Standard` elsewhere).
    pub const fn current() -> Self {
        if cfg!(target_vendor = "apple") {
            Self::MacOs
        } else {
            Self::Standard
        }
    }

    /// Whether `modifiers` holds this platform's primary command shortcut key
    /// (`Cmd` on Apple platforms, `Ctrl` elsewhere) without conflicting
    /// modifiers.
    pub const fn is_command(self, modifiers: Modifiers) -> bool {
        match self {
            Self::MacOs => modifiers.meta && !modifiers.ctrl && !modifiers.alt,
            Self::Standard => modifiers.ctrl && !modifiers.meta && !modifiers.alt,
        }
    }

    const fn is_word_modifier(self, modifiers: Modifiers) -> bool {
        match self {
            Self::MacOs => modifiers.alt && !modifiers.meta && !modifiers.ctrl,
            Self::Standard => modifiers.ctrl && !modifiers.alt && !modifiers.meta,
        }
    }

    const fn is_line_modifier(self, modifiers: Modifiers) -> bool {
        matches!(self, Self::MacOs) && modifiers.meta && !modifiers.ctrl && !modifiers.alt
    }

    const fn is_document_home_end(self, modifiers: Modifiers) -> bool {
        match self {
            Self::MacOs => modifiers.meta || modifiers.ctrl,
            Self::Standard => modifiers.ctrl,
        }
    }

    const fn is_cocoa_control(self, modifiers: Modifiers) -> bool {
        matches!(self, Self::MacOs) && modifiers.ctrl && !modifiers.meta && !modifiers.alt
    }
}

pub(crate) struct KeyInput<'a> {
    pub line_limits: TextFieldLineLimits,
    pub transformation: Option<&'a InputTransformation>,
    pub style: &'a TextStyle,
    pub wrap_width: Option<f32>,
    pub viewport_height: f32,
    pub platform: TextEditingPlatform,
}

impl KeyInput<'_> {
    fn lines_of(&self, text: &str) -> FieldLines {
        FieldLines::of(&AnnotatedString::from(text), self.style, self.wrap_width)
    }

    fn caret_line(&self, buffer: &TextFieldBuffer) -> Range<usize> {
        let lines = self.lines_of(buffer.text());
        lines.line_range(lines.line_at(buffer.selection().end, LineAffinity::Upstream))
    }

    fn page_lines(&self, lines: &FieldLines) -> usize {
        if self.viewport_height <= 0.0 || lines.line_count() == 0 {
            return DEFAULT_PAGE_LINES;
        }
        let span = lines.span(0);
        let line_height = (span.end - span.start).max(1.0);
        let mut count: u16 = 1;
        while f32::from(count + 1) * line_height <= self.viewport_height && count < 256 {
            count += 1;
        }
        usize::from(count)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SelectionMove {
    Move,
    Extend,
}

impl SelectionMove {
    const fn from_shift(shift: bool) -> Self {
        if shift { Self::Extend } else { Self::Move }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LineStep {
    Up,
    Down,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HorizontalDirection {
    Backward,
    Forward,
}

pub(crate) fn is_context_menu_key(event: &KeyEvent) -> bool {
    let modifiers = event.modifiers();
    event.key() == Key::Menu
        || (event.key() == Key::F10
            && modifiers.shift
            && !modifiers.ctrl
            && !modifiers.meta
            && !modifiers.alt)
}

pub(crate) fn handle_key_event_impl(
    state: &TextFieldState,
    event: &KeyEvent,
    input: &KeyInput<'_>,
) -> bool {
    let modifiers = event.modifiers();
    let mode = SelectionMove::from_shift(modifiers.shift);
    let platform = input.platform;

    if platform.is_cocoa_control(modifiers) && handle_cocoa_control(state, event.key(), mode, input)
    {
        return true;
    }

    match event.key() {
        Key::Enter | Key::NumPadEnter => handle_enter(state, input),
        Key::Backspace => handle_backspace(state, modifiers, input),
        Key::Delete => handle_delete(state, modifiers, input),
        Key::DirectionLeft | Key::DirectionRight => {
            handle_horizontal(state, event.key(), modifiers, mode, input)
        }
        Key::DirectionUp => handle_vertical(state, LineStep::Up, modifiers, mode, input),
        Key::DirectionDown => handle_vertical(state, LineStep::Down, modifiers, mode, input),
        Key::PageUp => handle_page(state, LineStep::Up, mode, input),
        Key::PageDown => handle_page(state, LineStep::Down, mode, input),
        Key::MoveHome => {
            handle_home_end(state, HorizontalDirection::Backward, modifiers, mode, input)
        }
        Key::MoveEnd => {
            handle_home_end(state, HorizontalDirection::Forward, modifiers, mode, input)
        }
        Key::A if platform.is_command(modifiers) && !modifiers.shift => {
            state.edit(TextFieldBuffer::select_all);
            true
        }
        Key::Z if platform.is_command(modifiers) && !modifiers.shift => {
            state.undo();
            true
        }
        Key::Z if platform.is_command(modifiers) && modifiers.shift => {
            state.redo();
            true
        }
        Key::Y if platform.is_command(modifiers) && !modifiers.shift => {
            state.redo();
            true
        }
        _ if is_printable_text_event(event) => {
            state.edit_as_user(input.transformation, |buffer| buffer.insert(event.text()));
            state.set_desired_x(None);
            true
        }
        _ => false,
    }
}

fn is_printable_text_event(event: &KeyEvent) -> bool {
    let modifiers = event.modifiers();
    let text = event.text();
    !text.is_empty()
        && !modifiers.meta
        && (!modifiers.ctrl || modifiers.alt)
        && text
            .chars()
            .any(|ch| !ch.is_control() || ch == '\t' || ch == '\n')
}

fn handle_enter(state: &TextFieldState, input: &KeyInput<'_>) -> bool {
    if input.line_limits.is_single_line() {
        false
    } else {
        state.edit_as_user(input.transformation, |buffer| buffer.insert("\n"));
        state.set_desired_x(None);
        true
    }
}

fn handle_backspace(state: &TextFieldState, modifiers: Modifiers, input: &KeyInput<'_>) -> bool {
    let platform = input.platform;
    state.edit_as_user(input.transformation, |buffer| {
        if buffer.has_selection() {
            buffer.delete(buffer.selection());
        } else if platform.is_line_modifier(modifiers) {
            let line = input.caret_line(buffer);
            let pos = buffer.selection().start;
            if pos > line.start {
                buffer.delete(TextRange::new(line.start, pos));
            }
        } else if platform.is_word_modifier(modifiers) {
            let pos = buffer.selection().start;
            let start = find_word_start(buffer.text(), pos);
            if start < pos {
                buffer.delete(TextRange::new(start, pos));
            }
        } else {
            buffer.delete_before_cursor();
        }
    });
    state.set_desired_x(None);
    true
}

fn handle_delete(state: &TextFieldState, modifiers: Modifiers, input: &KeyInput<'_>) -> bool {
    let platform = input.platform;
    state.edit_as_user(input.transformation, |buffer| {
        if buffer.has_selection() {
            buffer.delete(buffer.selection());
        } else if platform.is_line_modifier(modifiers) {
            let line = input.caret_line(buffer);
            let pos = buffer.selection().start;
            if pos < line.end {
                buffer.delete(TextRange::new(pos, line.end));
            }
        } else if platform.is_word_modifier(modifiers) {
            let pos = buffer.selection().start;
            let end = find_word_end(buffer.text(), pos);
            if end > pos {
                buffer.delete(TextRange::new(pos, end));
            }
        } else {
            buffer.delete_after_cursor();
        }
    });
    state.set_desired_x(None);
    true
}

fn handle_horizontal(
    state: &TextFieldState,
    key: Key,
    modifiers: Modifiers,
    mode: SelectionMove,
    input: &KeyInput<'_>,
) -> bool {
    state.set_desired_x(None);
    let direction_style = input.style.paragraph_style.text_direction;
    let platform = input.platform;
    state.edit(|buffer| {
        let rtl = paragraph_is_rtl(buffer.text(), buffer.selection().end, direction_style);
        let dir = if (key == Key::DirectionLeft) != rtl {
            HorizontalDirection::Backward
        } else {
            HorizontalDirection::Forward
        };
        if platform.is_line_modifier(modifiers) {
            let line = input.caret_line(buffer);
            let target = match dir {
                HorizontalDirection::Backward => line.start,
                HorizontalDirection::Forward => line.end,
            };
            move_to(buffer, target, mode);
        } else if platform.is_word_modifier(modifiers) {
            move_word(buffer, dir, mode);
        } else {
            move_char(buffer, dir, mode);
        }
    });
    true
}

fn handle_vertical(
    state: &TextFieldState,
    step: LineStep,
    modifiers: Modifiers,
    mode: SelectionMove,
    input: &KeyInput<'_>,
) -> bool {
    let platform = input.platform;
    if platform.is_line_modifier(modifiers) {
        state.set_desired_x(None);
        state.edit(|buffer| {
            let target = match step {
                LineStep::Up => 0,
                LineStep::Down => buffer.len(),
            };
            move_to(buffer, target, mode);
        });
        return true;
    }
    if matches!(platform, TextEditingPlatform::MacOs) && platform.is_word_modifier(modifiers) {
        state.set_desired_x(None);
        state.edit(|buffer| {
            let target = paragraph_target(buffer, step, mode);
            move_to(buffer, target, mode);
        });
        return true;
    }
    move_lines(state, mode, step, 1, input);
    true
}

fn handle_page(
    state: &TextFieldState,
    step: LineStep,
    mode: SelectionMove,
    input: &KeyInput<'_>,
) -> bool {
    if input.line_limits.is_single_line() {
        return false;
    }
    let page = state.with_text(|text| {
        let lines = input.lines_of(text);
        input.page_lines(&lines)
    });
    move_lines(state, mode, step, page, input);
    true
}

fn handle_home_end(
    state: &TextFieldState,
    dir: HorizontalDirection,
    modifiers: Modifiers,
    mode: SelectionMove,
    input: &KeyInput<'_>,
) -> bool {
    state.set_desired_x(None);
    let document = input.platform.is_document_home_end(modifiers);
    state.edit(|buffer| {
        let target = if document {
            match dir {
                HorizontalDirection::Backward => 0,
                HorizontalDirection::Forward => buffer.len(),
            }
        } else {
            let line = input.caret_line(buffer);
            match dir {
                HorizontalDirection::Backward => line.start,
                HorizontalDirection::Forward => line.end,
            }
        };
        move_to(buffer, target, mode);
    });
    true
}

fn handle_cocoa_control(
    state: &TextFieldState,
    key: Key,
    mode: SelectionMove,
    input: &KeyInput<'_>,
) -> bool {
    match key {
        Key::A => {
            state.set_desired_x(None);
            state.edit(|buffer| {
                let line = input.caret_line(buffer);
                move_to(buffer, line.start, mode);
            });
            true
        }
        Key::E => {
            state.set_desired_x(None);
            state.edit(|buffer| {
                let line = input.caret_line(buffer);
                move_to(buffer, line.end, mode);
            });
            true
        }
        Key::B => {
            state.set_desired_x(None);
            state.edit(|buffer| move_char(buffer, HorizontalDirection::Backward, mode));
            true
        }
        Key::F => {
            state.set_desired_x(None);
            state.edit(|buffer| move_char(buffer, HorizontalDirection::Forward, mode));
            true
        }
        Key::P => {
            move_lines(state, mode, LineStep::Up, 1, input);
            true
        }
        Key::N => {
            move_lines(state, mode, LineStep::Down, 1, input);
            true
        }
        Key::D if mode == SelectionMove::Move => {
            state.edit_as_user(input.transformation, TextFieldBuffer::delete_after_cursor);
            state.set_desired_x(None);
            true
        }
        Key::H if mode == SelectionMove::Move => {
            state.edit_as_user(input.transformation, TextFieldBuffer::delete_before_cursor);
            state.set_desired_x(None);
            true
        }
        Key::K if mode == SelectionMove::Move => {
            kill_to_line_end(state, input);
            true
        }
        _ => false,
    }
}

fn kill_to_line_end(state: &TextFieldState, input: &KeyInput<'_>) {
    state.edit_as_user(input.transformation, |buffer| {
        if buffer.has_selection() {
            buffer.delete(buffer.selection());
            return;
        }
        let pos = buffer.selection().start;
        let line = input.caret_line(buffer);
        if pos < line.end {
            buffer.delete(TextRange::new(pos, line.end));
        } else if buffer
            .text()
            .get(pos..)
            .is_some_and(|rest| rest.starts_with('\n'))
        {
            buffer.delete(TextRange::new(pos, pos + 1));
        }
    });
    state.set_desired_x(None);
}

fn move_to(buffer: &mut TextFieldBuffer, target: usize, mode: SelectionMove) {
    match mode {
        SelectionMove::Extend => buffer.select(TextRange::new(buffer.selection().start, target)),
        SelectionMove::Move => buffer.place_cursor_before_char(target),
    }
}

fn move_char(buffer: &mut TextFieldBuffer, dir: HorizontalDirection, mode: SelectionMove) {
    match (dir, mode) {
        (HorizontalDirection::Backward, SelectionMove::Extend) => buffer.extend_selection_left(),
        (HorizontalDirection::Forward, SelectionMove::Extend) => buffer.extend_selection_right(),
        (HorizontalDirection::Backward, SelectionMove::Move) => buffer.move_cursor_left(),
        (HorizontalDirection::Forward, SelectionMove::Move) => buffer.move_cursor_right(),
    }
}

fn move_word(buffer: &mut TextFieldBuffer, dir: HorizontalDirection, mode: SelectionMove) {
    let selection = buffer.selection();
    let origin = match (dir, mode) {
        (_, SelectionMove::Extend) => selection.end,
        (HorizontalDirection::Backward, SelectionMove::Move) => selection.min(),
        (HorizontalDirection::Forward, SelectionMove::Move) => selection.max(),
    };
    let target = match dir {
        HorizontalDirection::Backward => find_word_start(buffer.text(), origin),
        HorizontalDirection::Forward => find_word_end(buffer.text(), origin),
    };
    move_to(buffer, target, mode);
}

fn paragraph_target(buffer: &TextFieldBuffer, step: LineStep, mode: SelectionMove) -> usize {
    let text = buffer.text();
    let selection = buffer.selection();
    let cursor = match (step, mode) {
        (_, SelectionMove::Extend) => selection.end,
        (LineStep::Up, SelectionMove::Move) => selection.min(),
        (LineStep::Down, SelectionMove::Move) => selection.max(),
    }
    .min(text.len());
    let cursor = text.floor_char_boundary(cursor);
    match step {
        LineStep::Up => {
            if cursor == 0 {
                return 0;
            }
            let search_end = if text
                .get(..cursor)
                .is_some_and(|before| before.ends_with('\n'))
            {
                cursor - 1
            } else {
                cursor
            };
            text.get(..search_end)
                .and_then(|before| before.rfind('\n'))
                .map_or(0, |index| index + 1)
        }
        LineStep::Down => {
            if cursor >= text.len() {
                return text.len();
            }
            let search_start = if text
                .get(cursor..)
                .is_some_and(|after| after.starts_with('\n'))
            {
                cursor + 1
            } else {
                cursor
            };
            text.get(search_start..)
                .and_then(|after| after.find('\n'))
                .map_or(text.len(), |offset| search_start + offset)
        }
    }
}

fn paragraph_is_rtl(text: &str, offset: usize, direction: crate::text::TextDirection) -> bool {
    let offset = text.floor_char_boundary(offset);
    let start = text
        .get(..offset)
        .and_then(|before| before.rfind('\n'))
        .map_or(0, |i| i + 1);
    let end = text
        .get(offset..)
        .and_then(|after| after.find('\n'))
        .map_or(text.len(), |i| offset + i);
    let slice = text.get(start..end).unwrap_or("");
    resolve_text_direction(slice, Some(direction)) == ResolvedTextDirection::Rtl
}

fn move_lines(
    state: &TextFieldState,
    mode: SelectionMove,
    step: LineStep,
    count: usize,
    input: &KeyInput<'_>,
) {
    let count = count.max(1);
    state.edit(|buffer| {
        let lines = input.lines_of(buffer.text());
        let selection = buffer.selection();
        let cursor = match (step, mode) {
            (_, SelectionMove::Extend) => selection.end,
            (LineStep::Up, SelectionMove::Move) => selection.min(),
            (LineStep::Down, SelectionMove::Move) => selection.max(),
        }
        .min(buffer.len());
        let x = state.desired_x().unwrap_or_else(|| {
            let x = lines.caret(cursor, LineAffinity::Upstream).x;
            state.set_desired_x(Some(x));
            x
        });
        let line = lines.line_at(cursor, LineAffinity::Upstream);
        let target_line = match step {
            LineStep::Up => (line > 0).then(|| line.saturating_sub(count)),
            LineStep::Down => {
                let last = lines.line_count().saturating_sub(1);
                (line < last).then(|| line.saturating_add(count).min(last))
            }
        };
        let target = target_line.map_or_else(
            || {
                state.set_desired_x(None);
                match step {
                    LineStep::Up => 0,
                    LineStep::Down => buffer.len(),
                }
            },
            |target_line| floor_grapheme_boundary(buffer.text(), lines.offset_at(target_line, x)),
        );
        move_to(buffer, target, mode);
    });
}
